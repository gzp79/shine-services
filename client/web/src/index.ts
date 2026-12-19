import init from '#wasm';
import wasmUrl from '#wasm-bin';
import { WebGPURenderer } from 'three/webgpu';
import type { StreamHub } from '../../stream-client';
import type { AssetCatalogBuilder } from './engine/assets/catalog';
import { RendererUnavailableError, hasRenderBackend } from './engine/compositor/render-backend';
import { SceneRuntime } from './engine/scene-runtime';
import { loadScene, scenes } from './scene-registry';

export type {
    ConnectionState,
    DisconnectInfo,
    StreamHub,
    StreamListener,
    StreamSubscription
} from '../../stream-client';

export interface SceneHandle {
    dispose(): void;
    setInputEnabled(enabled: boolean): void;
}

// Reports a fatal fault after the bundle releases the scene. Synchronous startup faults also reject
// createScene after invoking this callback; live async and frame faults only use the callback.
export type SceneErrorHandler = (error: Error) => void;

export interface SceneConfig {
    catalogBuilder: AssetCatalogBuilder;
    onError?: SceneErrorHandler;
    streamHub?: StreamHub;
}

/** Scenes available in this bundle, for consumers to build navigation. */
export function listScenes(): { id: string; title: string }[] {
    return scenes.map(({ id, title }) => ({ id, title }));
}

async function createSharedRenderer(): Promise<WebGPURenderer> {
    if (!(await hasRenderBackend())) throw new RendererUnavailableError();
    const renderer = new WebGPURenderer({ antialias: true, forceWebGL: false, powerPreference: 'high-performance' });
    try {
        await renderer.init();
        await init({ module_or_path: wasmUrl });
    } catch (error) {
        renderer.dispose();
        throw error;
    }
    return renderer;
}

function toError(value: unknown): Error {
    return value instanceof Error ? value : new Error(String(value));
}

export async function createScene(container: HTMLElement, id: string, config: SceneConfig): Promise<SceneHandle> {
    const renderer = await createSharedRenderer();
    const runtime = new SceneRuntime(renderer, config.onError);
    try {
        const create = await loadScene(id);
        container.appendChild(renderer.domElement);
        runtime.run((runtime) =>
            create({
                container,
                renderer,
                runtime,
                catalogBuilder: config.catalogBuilder,
                streamHub: config.streamHub
            })
        );
    } catch (error) {
        // A load fault has not been reported yet; a construction fault already was, and this is then a no-op.
        const fatal = toError(error);
        runtime.reportFatal(fatal);
        throw fatal;
    }
    return handle(runtime);
}

export async function createRoutedScene(container: HTMLElement, config: SceneConfig): Promise<SceneHandle> {
    const renderer = await createSharedRenderer();
    const runtime = new SceneRuntime(renderer, config.onError);

    let navigation = 0;
    let disposed = false;
    async function navigate(): Promise<void> {
        if (disposed) return;
        // The newest navigation wins: a scene that finishes loading after another navigation started is dropped.
        const current = ++navigation;
        const create = await loadScene(window.location.hash.replace('#', ''));
        if (disposed || current !== navigation) return;
        runtime.run((runtime) =>
            create({
                container,
                renderer,
                runtime,
                catalogBuilder: config.catalogBuilder,
                streamHub: config.streamHub
            })
        );
    }

    const onHashChange = (): void => {
        navigate().catch((error: unknown) => runtime.reportFatal(toError(error)));
    };
    window.addEventListener('hashchange', onHashChange);

    try {
        container.appendChild(renderer.domElement);
        await navigate();
    } catch (error) {
        disposed = true;
        window.removeEventListener('hashchange', onHashChange);
        const fatal = toError(error);
        runtime.reportFatal(fatal);
        throw fatal;
    }

    return {
        dispose: () => {
            if (disposed) return;
            disposed = true;
            window.removeEventListener('hashchange', onHashChange);
            runtime.dispose();
        },
        setInputEnabled: (enabled) => runtime.setInputEnabled(enabled)
    };
}

function handle(runtime: SceneRuntime): SceneHandle {
    return {
        dispose: () => runtime.dispose(),
        setInputEnabled: (enabled) => runtime.setInputEnabled(enabled)
    };
}
