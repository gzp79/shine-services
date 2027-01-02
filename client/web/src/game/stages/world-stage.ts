import * as THREE from 'three';
import { type InputSystem, inputSystem } from '../../engine/input/input-system';
import { RtsCamera } from '../avatar/rts-camera';
import { WorldCursor } from '../avatar/world-cursor';
import type { Game } from '../game';
import { GameStage } from '../game-stage';
import { desktopSchema, touchSchema } from '../input-schemas';
import { InputState } from '../input-state';
import { CameraFollowCursorSystem } from '../systems/camera-follow-cursor-system';
import { CameraViewportSystem } from '../systems/camera-viewport-system';
import { ClearInputStateSystem } from '../systems/clear-input-state-system';
import { CursorDriveSystem } from '../systems/cursor-drive-system';
import { SelectionSystem } from '../systems/selection-system';
import { WorldReferenceSystem } from '../systems/world-reference-system';
import { GameWorld } from '../world/world';

export class WorldStage extends GameStage {
    private readonly camera: RtsCamera;
    private readonly worldCursor: WorldCursor;
    private readonly world: GameWorld;
    private readonly inputState: InputState;
    private readonly inputSystem: InputSystem<InputState>;
    private readonly scene: THREE.Scene;

    constructor(game: Game) {
        super(game);
        this.scene = new THREE.Scene();
        this.scene.background = new THREE.Color(0x1a1a2e);
        this.scene.add(new THREE.AmbientLight(0xffffff, 0.6));
        const directional = new THREE.DirectionalLight(0xffffff, 0.8);
        directional.position.set(1000, -500, 3000);
        this.scene.add(directional);

        this.camera = new RtsCamera(game.events);
        this.worldCursor = new WorldCursor(this.scene, game.events);
        this.world = new GameWorld(game.textSprites, game.events, game.debugPanel);
        this.inputState = new InputState();
        this.inputSystem = inputSystem(this.inputState).schema(desktopSchema).schema(touchSchema).build(game.container);
        this.inputSystem.enabled = false;
        this.systems.push(new CameraViewportSystem(this.camera, game.renderContext));
        this.systems.push(new CursorDriveSystem(this.worldCursor, this.inputState, this.camera));
        this.systems.push(new CameraFollowCursorSystem(this.camera, this.worldCursor, game.events));
        this.systems.push(new WorldReferenceSystem(this.worldCursor, this.world, game.events, game.debugPanel));
        this.systems.push(new SelectionSystem(this.world, this.inputState, this.camera, game.debugPanel));
        this.systems.push(new ClearInputStateSystem(this.inputState));

        this.worldCursor.showMesh = true;
        game.debugPanel.scope('Controls').add(this.worldCursor, 'showMesh').name('Show World Cursor');
        this.scene.add(this.world.group);
    }

    override onStart(_previous?: GameStage): void {
        this.layers.push({ scene: this.scene, camera: this.camera.camera });
    }

    override onStop(): void {
        this.inputSystem.dispose();
        this.camera.dispose();
        this.worldCursor.dispose();
        this.world.dispose();
        this.game.debugPanel.removeScope('World');
        this.game.debugPanel.removeScope('Controls');
    }

    protected override onInputEnabled(enabled: boolean): void {
        this.inputSystem.enabled = enabled;
    }

    protected override onPreUpdate(dt: number): void {
        this.inputSystem.update(dt);
    }
}
