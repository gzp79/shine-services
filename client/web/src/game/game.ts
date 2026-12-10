import { AssetStore } from '../engine/assets/asset-store';
import { DebugPanel } from '../engine/compositor/debug-panel';
import { RenderContext } from '../engine/compositor/render-context';
import { type InputSystem, inputSystem } from '../engine/input/input-system';
import { TextSpriteFactory } from '../engine/resources/text-sprite';
import type { Scene, SceneContext } from '../engine/scene';
import { RtsCamera } from './avatar/rts-camera';
import { WorldCursor } from './avatar/world-cursor';
import type { GameSystem } from './game-system';
import { desktopSchema, touchSchema } from './input-schemas';
import { InputState } from './input-state';
import { CameraFollowCursorSystem } from './systems/camera-follow-cursor-system';
import { CameraViewportSystem } from './systems/camera-viewport-system';
import { ClearInputStateSystem } from './systems/clear-input-state-system';
import { CursorDriveSystem } from './systems/cursor-drive-system';
import { SelectionSystem } from './systems/selection-system';
import { WorldReferenceSystem } from './systems/world-reference-system';
import { GameWorld } from './world/world';

export class Game implements Scene {
    private readonly events: EventTarget;
    private readonly renderContext: RenderContext;
    private readonly inputSystem: InputSystem<InputState>;
    private readonly inputState: InputState;
    private readonly camera: RtsCamera;
    private readonly worldCursor: WorldCursor;
    private readonly debugPanel: DebugPanel;
    private readonly world: GameWorld;
    private readonly assets: AssetStore;
    private readonly textSprites: TextSpriteFactory;
    private readonly systems: GameSystem[] = [];

    constructor(context: SceneContext) {
        const { container, renderer, catalogBuilder } = context;
        if (!container.hasAttribute('tabindex')) {
            container.tabIndex = 0;
        }
        container.style.outline = 'none';
        container.focus();

        // Register resources
        this.events = new EventTarget();
        this.renderContext = new RenderContext(container, renderer, { showMetrics: true });
        this.debugPanel = new DebugPanel(container);

        this.camera = new RtsCamera(this.events);
        this.worldCursor = new WorldCursor(this.renderContext.scene, this.events);
        this.textSprites = new TextSpriteFactory();
        this.world = new GameWorld(this.textSprites, this.events, this.debugPanel);
        this.assets = new AssetStore(catalogBuilder);

        this.inputState = new InputState();
        this.inputSystem = inputSystem(this.inputState).schema(desktopSchema).schema(touchSchema).build(container);

        this.worldCursor.showMesh = true;
        const controls = this.debugPanel.scope('Controls');
        controls.add(this.worldCursor, 'showMesh').name('Show World Cursor');

        // Register systems in execution order
        this.systems.push(new CameraViewportSystem(this.camera, this.renderContext));
        this.systems.push(new CursorDriveSystem(this.worldCursor, this.inputState, this.camera));
        this.systems.push(new CameraFollowCursorSystem(this.camera, this.worldCursor, this.events));
        this.systems.push(new WorldReferenceSystem(this.worldCursor, this.world, this.events, this.debugPanel));
        this.systems.push(new SelectionSystem(this.world, this.inputState, this.camera, this.debugPanel));
        this.systems.push(new ClearInputStateSystem(this.inputState));

        // Add world to scene
        this.renderContext.scene.add(this.world.group);
    }

    frame(dt: number): void {
        this.inputSystem.update(dt);
        for (const system of this.systems) {
            system.update(dt);
        }
        this.renderContext.render(this.camera.camera, dt);
    }

    setInputEnabled(enabled: boolean): void {
        this.inputSystem.enabled = enabled;
    }

    dispose(): void {
        this.inputSystem.dispose();
        this.camera.dispose();
        this.worldCursor.dispose();
        for (const system of this.systems) {
            system.dispose();
        }
        this.world.dispose();
        this.assets.dispose();
        this.textSprites.dispose();
        this.renderContext.dispose();
        this.debugPanel.dispose();
    }
}
