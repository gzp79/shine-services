// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from 'vitest';
import { createRoutedScene } from './index';

const { loadScene, run, disposeRuntime, loadResolvers, handles } = vi.hoisted(() => ({
    loadScene: vi.fn<(id: string) => Promise<(context: unknown) => unknown>>(),
    run: vi.fn(),
    disposeRuntime: vi.fn(),
    loadResolvers: new Map<string, (factory: (context: unknown) => unknown) => void>(),
    handles: [] as { dispose(): void }[]
}));

vi.mock('#wasm', () => ({ default: vi.fn() }));
vi.mock('#wasm-bin', () => ({ default: '/test.wasm' }));
vi.mock('three/webgpu', () => ({
    WebGPURenderer: class {
        domElement = document.createElement('canvas');
        init = vi.fn();
        dispose = vi.fn();
    }
}));
vi.mock('./engine/compositor/render-backend', () => ({
    RendererUnavailableError: class extends Error {},
    hasRenderBackend: vi.fn(async () => true)
}));
vi.mock('./engine/scene-runtime', () => ({
    SceneRuntime: class {
        run = run;
        dispose = disposeRuntime;
        setInputEnabled = vi.fn();
        reportFatal = vi.fn();
    }
}));
vi.mock('./scene-registry', () => ({
    loadScene,
    scenes: [{ id: 'scene', title: 'Scene' }]
}));

afterEach(() => {
    for (const handle of handles) handle.dispose();
    handles.length = 0;
    window.history.replaceState(null, '', '/');
    vi.clearAllMocks();
    loadResolvers.clear();
});

function deferredLoad(id: string): Promise<(context: unknown) => unknown> {
    return new Promise((resolve) => loadResolvers.set(id, resolve));
}

describe('createRoutedScene', () => {
    it('uses the latest hash when it changes during the initial lazy load', async () => {
        loadScene.mockImplementation((id) => deferredLoad(id));
        window.history.replaceState(null, '', '/#first');
        const container = document.createElement('div');
        const startup = createRoutedScene(container, { catalogBuilder: {} as never });
        await vi.waitFor(() => expect(loadScene).toHaveBeenCalledWith('first'));

        window.history.replaceState(null, '', '/#second');
        window.dispatchEvent(new HashChangeEvent('hashchange'));
        await vi.waitFor(() => expect(loadScene).toHaveBeenCalledWith('second'));

        loadResolvers.get('second')!(() => ({}));
        loadResolvers.get('first')!(() => ({}));
        const handle = await startup;
        handles.push(handle);
        await vi.waitFor(() => expect(run).toHaveBeenCalledTimes(1));
        handle.dispose();
        expect(run).toHaveBeenCalledTimes(1);
    });

    it('does not load another scene after disposal', async () => {
        loadScene.mockResolvedValue(() => ({}));
        const container = document.createElement('div');
        const handle = await createRoutedScene(container, { catalogBuilder: {} as never });
        handles.push(handle);
        expect(loadScene).toHaveBeenCalledTimes(1);

        handle.dispose();
        window.history.replaceState(null, '', '/#after-dispose');
        window.dispatchEvent(new HashChangeEvent('hashchange'));
        await Promise.resolve();

        expect(loadScene).toHaveBeenCalledTimes(1);
        expect(disposeRuntime).toHaveBeenCalledTimes(1);
    });
});
