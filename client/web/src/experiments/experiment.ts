import * as THREE from 'three';
import { OrbitControls } from 'three/addons/controls/OrbitControls.js';
import { WebGPURenderer } from 'three/webgpu';
import { AssetStore } from '../engine/assets/asset-store';
import { DebugPanel } from '../engine/compositor/debug-panel';
import { RenderContext } from '../engine/compositor/render-context';
import type { RenderLayer } from '../engine/compositor/render-layer';
import { disposeObject3D } from '../engine/resources/ownership';
import type { Scene, SceneContext } from '../engine/scene';

export type ExperimentOption = {
    title: string;
    addOrbitCamera?: boolean;
};

export abstract class Experiment implements Scene {
    readonly options: ExperimentOption;
    readonly renderContext: RenderContext;
    readonly scene: THREE.Scene;
    readonly camera: THREE.PerspectiveCamera;
    readonly controls?: OrbitControls;
    private _debugPanel?: DebugPanel;
    protected readonly assets: AssetStore;
    protected readonly extraLayers: RenderLayer[] = [];

    get renderer(): WebGPURenderer {
        return this.renderContext.renderer;
    }

    protected get debugPanel() {
        if (!this._debugPanel) {
            this._debugPanel = new DebugPanel(this.context.container, this.options.title);
        }
        return this._debugPanel;
    }

    private readonly _resizeObserver: ResizeObserver;

    constructor(
        protected readonly context: SceneContext,
        options: ExperimentOption
    ) {
        const { container, renderer, catalogBuilder } = context;

        this.options = options;
        this.assets = new AssetStore(catalogBuilder);
        this.renderContext = new RenderContext(container, renderer, { showMetrics: true });

        const scene = new THREE.Scene();
        this.scene = scene;
        scene.background = new THREE.Color(0x1a1a2e);
        const ambient = new THREE.AmbientLight(0xffffff, 0.6);
        scene.add(ambient);
        const directional = new THREE.DirectionalLight(0xffffff, 0.8);
        directional.position.set(10, -5, 20);
        scene.add(directional);

        const { width, height } = this.renderContext;
        this.camera = new THREE.PerspectiveCamera(50, width / height, 0.1, 100);
        this.camera.up.set(0, 0, 1);
        this.camera.position.set(0, -2.5, 4);
        this.camera.lookAt(0, 0, 0);

        if (this.options.addOrbitCamera) {
            this.controls = new OrbitControls(this.camera, renderer.domElement);
            this.controls.target.set(0, 0, 0);
            this.controls.enableDamping = true;
            this.controls.dampingFactor = 0.1;
            this.controls.update();
        }

        // Update camera aspect on resize — RenderContext already handles renderer resize
        const resizeObserver = new ResizeObserver(() => {
            this.camera.aspect = this.renderContext.aspect;
            this.camera.updateProjectionMatrix();
        });
        resizeObserver.observe(container);
        this._resizeObserver = resizeObserver;
    }

    protected onUpdate(_deltaTime: number): void {}

    setInputEnabled(enabled: boolean): void {
        if (this.controls) this.controls.enabled = enabled;
    }

    frame(dt: number): void {
        this.onUpdate(dt);
        this.controls?.update();
        this.renderContext.render([{ scene: this.scene, camera: this.camera }, ...this.extraLayers], dt);
    }

    dispose(): void {
        this._resizeObserver.disconnect();
        this.debugPanel?.dispose();
        this.controls?.dispose();
        this.renderContext.dispose();
        disposeObject3D(this.scene);
        this.scene.clear();
        this.assets.dispose();
    }
}
