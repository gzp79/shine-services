import * as THREE from 'three';
import type { PinchStep, Point } from '../input/types';

export type OrthoCameraOptions = {
    // Pixels per world unit at start
    scale?: number;
    minScale?: number;
    maxScale?: number;
    center?: Point;
};

const CAMERA_Z = 10;

// What consumers see of the camera: no way to move it. Only `OrthoCameraSystem` holds the `OrthoCamera`.
export interface IOrthoCamera {
    readonly camera: THREE.OrthographicCamera;
    // The world point shown in the middle of the viewport
    readonly center: Readonly<Point>;
    // Pixels per world unit
    readonly scale: number;
    // Grows whenever the view or the viewport changes
    readonly revision: number;

    screenToWorld(p: Point): Point;
}

// A 2D orthographic camera looking down -Z at the XY plane (y up). The view is a center in world units and a
// scale in pixels per world unit, so zooming around a screen point and panning by screen pixels are exact.
export class OrthoCamera implements IOrthoCamera {
    readonly camera = new THREE.OrthographicCamera(-1, 1, 1, -1, 0.1, 100);
    private readonly _center: Point;
    private _scale: number;
    private readonly minScale: number;
    private readonly maxScale: number;

    private _revision = 0;
    private appliedRevision = -1;
    private width = 0;
    private height = 0;

    constructor(
        private readonly element: HTMLElement,
        options: OrthoCameraOptions = {}
    ) {
        this._scale = options.scale ?? 20;
        this.minScale = options.minScale ?? 2;
        this.maxScale = options.maxScale ?? 400;
        this._center = { ...(options.center ?? { x: 0, y: 0 }) };
    }

    get center(): Readonly<Point> {
        return this._center;
    }

    get scale(): number {
        return this._scale;
    }

    get revision(): number {
        return this._revision;
    }

    // Shows the whole `width` x `height` area, centered on the origin.
    fit(width: number, height: number, margin = 0.9): void {
        const { w, h } = this.size();
        this._center.x = 0;
        this._center.y = 0;
        this.setScale(Math.min(w / width, h / height) * margin);
        this._revision++;
    }

    // The world point under a client-space screen point.
    screenToWorld(p: Point): Point {
        const rect = this.element.getBoundingClientRect();
        return {
            x: this._center.x + (p.x - rect.left - rect.width / 2) / this._scale,
            y: this._center.y - (p.y - rect.top - rect.height / 2) / this._scale
        };
    }

    panBy(delta: Point): void {
        this._center.x -= delta.x / this._scale;
        this._center.y += delta.y / this._scale;
        this._revision++;
    }

    // Keeps the world point under `at` (client-space) fixed.
    zoomAt(at: Point, factor: number): void {
        const before = this.screenToWorld(at);
        this.setScale(this._scale * factor);
        const after = this.screenToWorld(at);
        this._center.x += before.x - after.x;
        this._center.y += before.y - after.y;
        this._revision++;
    }

    // Two fingers: the midpoint pans, the change of their distance zooms around the midpoint.
    pinch(step: PinchStep): void {
        const prevMid = midpoint(step.prev);
        const curMid = midpoint(step.cur);
        const prevDist = distance(step.prev);
        this.panBy({ x: curMid.x - prevMid.x, y: curMid.y - prevMid.y });
        if (prevDist > 0) this.zoomAt(curMid, distance(step.cur) / prevDist);
    }

    // Applies the view to the frustum when it or the viewport changed.
    sync(): void {
        const { w, h } = this.size();
        if (w !== this.width || h !== this.height) {
            this.width = w;
            this.height = h;
            this._revision++;
        }
        if (this.appliedRevision === this._revision) return;
        this.appliedRevision = this._revision;

        const halfW = w / 2 / this._scale;
        const halfH = h / 2 / this._scale;
        const cam = this.camera;
        cam.left = -halfW;
        cam.right = halfW;
        cam.top = halfH;
        cam.bottom = -halfH;
        cam.position.set(this._center.x, this._center.y, CAMERA_Z);
        cam.updateProjectionMatrix();
    }

    private setScale(scale: number): void {
        this._scale = Math.min(this.maxScale, Math.max(this.minScale, scale));
    }

    private size(): { w: number; h: number } {
        const rect = this.element.getBoundingClientRect();
        return { w: Math.max(1, rect.width), h: Math.max(1, rect.height) };
    }
}

function midpoint([a, b]: [Point, Point]): Point {
    return { x: (a.x + b.x) / 2, y: (a.y + b.y) / 2 };
}

function distance([a, b]: [Point, Point]): number {
    return Math.hypot(a.x - b.x, a.y - b.y);
}
