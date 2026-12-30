import { AssetStore } from '../engine/assets/asset-store';
import { DebugPanel } from '../engine/compositor/debug-panel';
import { RenderContext } from '../engine/compositor/render-context';
import { TextSpriteFactory } from '../engine/resources/text-sprite';
import type { Scene, SceneContext } from '../engine/scene';
import { sleep } from '../engine/utils/async';
import { GameStage } from './game-stage';
import { LoadingStage } from './loading/loading-stage';
import { WorldStage } from './stages/world-stage';

export class Game implements Scene {
    readonly container: HTMLElement;
    readonly events = new EventTarget();
    readonly renderContext: RenderContext;
    readonly debugPanel: DebugPanel;
    readonly assets: AssetStore;
    readonly textSprites = new TextSpriteFactory();

    private stage: GameStage;
    private inputEnabled = true;
    private disposed = false;

    constructor(context: SceneContext) {
        const { container, renderer, catalogBuilder } = context;
        this.container = container;
        if (!container.hasAttribute('tabindex')) container.tabIndex = 0;
        container.style.outline = 'none';
        container.focus();

        this.renderContext = new RenderContext(container, renderer, { showMetrics: true });
        this.debugPanel = new DebugPanel(container);
        this.assets = new AssetStore(catalogBuilder);
        this.stage = new LoadingStage(
            this,
            [
                async (progress): Promise<void> => {
                    progress(0.2);
                    await sleep(1000);
                },
                async (progress): Promise<void> => {
                    progress(0.4);
                    await sleep(1000);
                },
                async (progress): Promise<void> => {
                    progress(0.8);
                    await sleep(3000);
                },
                async (progress): Promise<void> => {
                    progress(1.0);
                    await sleep(3000);
                }
            ],
            (game) => new WorldStage(game)
        );
        this.stage.start();
        this.stage.setInputEnabled(this.inputEnabled);
    }

    frame(dt: number): void {
        if (this.disposed) return;
        this.stage.frame(dt);
    }

    transition(next: GameStage): void {
        if (this.disposed) {
            next.stop();
            return;
        }
        const previous = this.stage;
        next.start(previous);
        next.setInputEnabled(this.inputEnabled);
        previous.stop();
        this.stage = next;
    }

    setInputEnabled(enabled: boolean): void {
        this.inputEnabled = enabled;
        this.stage.setInputEnabled(enabled);
    }

    dispose(): void {
        if (this.disposed) return;
        this.disposed = true;
        this.stage.stop();
        this.assets.dispose();
        this.textSprites.dispose();
        this.renderContext.dispose();
        this.debugPanel.dispose();
    }
}
