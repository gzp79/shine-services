import type * as THREE from 'three';

export interface RenderLayer {
    readonly scene: THREE.Scene;
    readonly camera: THREE.Camera;
    readonly clearDepth?: boolean;
}
