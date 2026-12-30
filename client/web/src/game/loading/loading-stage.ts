import * as THREE from 'three';
import type { Game } from '../game';
import { GameStage } from '../game-stage';
import { type LoadingVisual, createLoadingVisual } from './loading-appearance';
import { createLoadingImage } from './loading-image';

export type LoadingProgress = (progress: number) => void;
export type LoadingWork<Context = void> = (reportProgress: LoadingProgress, context: Context) => Promise<Context>;
export type NextStageBuilder<Context = void> = (game: Game, context: Context) => GameStage;

const PROGRESS_ANIMATION_RATE = 1;
type LoadingStageOptions<Context> = { initialContext: Context };
type LoadingStageArguments<Context> = [Context] extends [void] ? [] : [options: LoadingStageOptions<Context>];

export class LoadingStage<Context = void> extends GameStage {
    private readonly scene: THREE.Scene;
    private readonly camera: THREE.OrthographicCamera;
    private readonly visual: LoadingVisual;
    private progress = 0;
    private targetProgress = 0;
    private loadFinished = false;
    private loadError: Error | null = null;
    private readonly resizeObserver: ResizeObserver;
    private loadedContext: Context;

    private readonly load: LoadingWork<Context>[];
    private readonly createNextStage: NextStageBuilder<Context>;

    constructor(
        game: Game,
        load: LoadingWork<Context>[],
        createNextStage: NextStageBuilder<Context>,
        ...args: LoadingStageArguments<Context>
    ) {
        super(game);
        this.load = load;
        this.createNextStage = createNextStage;
        this.loadedContext = (args[0] as LoadingStageOptions<Context> | undefined)?.initialContext as Context;
        this.scene = new THREE.Scene();
        this.camera = new THREE.OrthographicCamera(-1, 1, 1, -1, 0.1, 10);
        this.camera.position.z = 2;
        this.visual = createLoadingVisual(createLoadingImage());
        this.scene.add(this.visual.group);
        this.resizeCamera();
        this.resizeObserver = new ResizeObserver(() => this.resizeCamera());
        this.resizeObserver.observe(game.container);
        this.layers.push({
            scene: this.scene,
            camera: this.camera,
            dispose: () => {
                this.resizeObserver.disconnect();
                this.visual.dispose();
            }
        });
    }

    private resizeCamera(): void {
        const width = this.game.container.clientWidth;
        const height = this.game.container.clientHeight;
        const aspect = width / Math.max(height, 1);
        this.camera.left = -aspect;
        this.camera.right = aspect;
        this.camera.top = 1;
        this.camera.bottom = -1;
        this.camera.updateProjectionMatrix();
        this.visual.resize(aspect);
    }

    override onStart(): void {
        void this.runLoad();
    }

    private async runLoad(): Promise<void> {
        try {
            const updateProgress = (progress: number) => {
                this.targetProgress = Math.max(this.targetProgress, Math.min(progress, 1));
            };

            for (const work of this.load) {
                this.loadedContext = await work(updateProgress, this.loadedContext);
            }
            this.targetProgress = 1;
            this.loadFinished = true;
        } catch (error) {
            this.loadError = error instanceof Error ? error : new Error(String(error));
        }
    }

    protected override onPostUpdate(dt: number): void {
        if (this.loadError) throw this.loadError;
        this.progress = Math.min(this.progress + PROGRESS_ANIMATION_RATE * dt, this.targetProgress);
        this.visual.update(this.progress, dt);
        if (this.loadFinished && this.progress === this.targetProgress) {
            this.game.transition(this.createNextStage(this.game, this.loadedContext));
        }
    }
}
