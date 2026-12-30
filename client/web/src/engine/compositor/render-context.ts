import { WebGPURenderer } from 'three/webgpu';
import { PerformanceMetrics } from './performance-metrics';
import type { RenderLayer } from './render-layer';

export type RenderContextOptions = {
    showMetrics?: boolean;
};

export class RenderContext {
    readonly renderer: WebGPURenderer;
    readonly domElement: HTMLElement;
    private readonly resizeObserver: ResizeObserver;
    private readonly metrics: PerformanceMetrics | null;
    private _width: number;
    private _height: number;

    constructor(container: HTMLElement, renderer: WebGPURenderer, options?: RenderContextOptions) {
        this.metrics = options?.showMetrics ? new PerformanceMetrics(renderer) : null;

        this.domElement = container;
        this.renderer = renderer;

        const width = container.clientWidth;
        const height = container.clientHeight;
        this._width = width;
        this._height = height;
        renderer.setSize(width, height);

        this.resizeObserver = new ResizeObserver(() => {
            const w = container.clientWidth;
            const h = container.clientHeight;
            this._width = w;
            this._height = h;
            this.renderer.setSize(w, h);
        });
        this.resizeObserver.observe(container);
    }

    get width(): number {
        return this._width;
    }

    get height(): number {
        return this._height;
    }

    get aspect(): number {
        return this._width / this._height;
    }

    setMetricsVisible(visible: boolean): void {
        this.metrics?.setVisible(visible);
    }

    render(layers: readonly RenderLayer[], deltaTime: number): void {
        const { autoClear } = this.renderer;
        try {
            this.renderer.autoClear = false;
            for (let i = 0; i < layers.length; i++) {
                const layer = layers[i];
                if (i === 0) this.renderer.clear(true, true, true);
                else if (layer.clearDepth) this.renderer.clearDepth();
                this.renderer.render(layer.scene, layer.camera);
            }
        } finally {
            this.renderer.autoClear = autoClear;
        }
        this.metrics?.update(deltaTime);
    }

    dispose(): void {
        this.resizeObserver.disconnect();
        this.metrics?.dispose();
    }
}
