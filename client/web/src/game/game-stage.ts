import type { RenderLayer } from '../engine/compositor/render-layer';
import type { Game } from './game';
import type { GameSystem } from './game-system';

export type StageLayer = RenderLayer & {
    dispose?: () => void;
};

export abstract class GameStage {
    protected readonly layers: StageLayer[] = [];
    protected readonly systems: GameSystem[] = [];
    private inputEnabled = true;
    private disposed = false;

    protected constructor(protected readonly game: Game) {}

    start(previous?: GameStage): void {
        this.onStart(previous);
    }

    stop(): void {
        if (this.disposed) return;
        this.disposed = true;
        for (let i = this.systems.length - 1; i >= 0; i--) this.systems[i].dispose();
        this.onStop();
        for (const layer of this.layers) {
            layer.dispose?.();
            layer.scene.clear();
        }
        this.layers.length = 0;
    }

    setInputEnabled(enabled: boolean): void {
        if (this.inputEnabled === enabled) return;
        this.inputEnabled = enabled;
        this.onInputEnabled(enabled);
    }

    frame(dt: number): void {
        this.onPreUpdate(dt);
        for (const system of this.systems) system.update(dt);
        this.onPostUpdate(dt);
        this.game.renderContext.render(this.layers, dt);
    }

    protected onStart(_previous?: GameStage): void {}
    protected onStop(): void {}
    protected onInputEnabled(_enabled: boolean): void {}
    protected onPreUpdate(_dt: number): void {}
    protected onPostUpdate(_dt: number): void {}
}
