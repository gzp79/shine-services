import type { OrthoCamera } from './ortho-camera';
import type { OrthoCameraInput } from './ortho-camera-input';

// Integrates the pending camera input into the camera, then applies the view to the frustum.
export class OrthoCameraSystem {
    readonly name = 'Ortho Camera';

    constructor(
        private readonly camera: OrthoCamera,
        private readonly input: OrthoCameraInput
    ) {}

    update(_deltaTime: number): void {
        for (const op of this.input.drain()) {
            switch (op.kind) {
                case 'pan':
                    this.camera.panBy(op.delta);
                    break;
                case 'zoom':
                    this.camera.zoomAt(op.at, op.factor);
                    break;
                case 'pinch':
                    this.camera.pinch(op.step);
                    break;
                case 'fit':
                    this.camera.fit(op.width, op.height);
                    break;
            }
        }
        this.camera.sync();
    }

    dispose(): void {}
}
