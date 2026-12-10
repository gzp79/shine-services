import * as THREE from 'three';
import { CameraConst } from '../constants';
import type { Point } from '../engine/input/types';

export type PendingInteractKind = 'start' | 'move' | 'end';

export type PendingInteract = {
    kind: PendingInteractKind;
    x: number;
    y: number;
};

// What the systems read.
export interface IInputState {
    readonly moveSpeed: Readonly<THREE.Vector2>;
    readonly rotateSpeed: number;
    readonly zoomSpeed: number;
    readonly pointerPos: Point | null;
    readonly pendingMoveTo: Point | null;
    readonly pendingRotateBy: number;
    readonly pendingZoomBy: number;
    readonly pendingInteracts: readonly PendingInteract[];
    readonly pendingInteractCount: number;
}

// The game's input state. The input schemas call its `actions`; the systems read the result each frame.
// Rates (`moveSpeed`, `rotateSpeed`, `zoomSpeed`) hold while an input is held; `pending*` values accumulate
// until `clear`.
export class InputState implements IInputState {
    readonly moveSpeed = new THREE.Vector2(0, 0);
    rotateSpeed = 0;
    zoomSpeed = 0;
    pointerPos: Point | null = null;
    pendingMoveTo: Point | null = null;
    pendingRotateBy = 0;
    pendingZoomBy = 0;
    readonly pendingInteracts: PendingInteract[] = [];
    pendingInteractCount = 0;

    private moveDirection: Point = { x: 0, y: 0 };
    private sprinting = false;

    // Arrow properties, so a schema can select one and `this` stays bound.
    readonly actions = {
        pointerAt: (pos: Point): void => {
            this.pointerPos = { x: pos.x, y: pos.y };
        },
        pointerLeave: (): void => {
            this.pointerPos = null;
        },

        moveTo: (pos: Point): void => {
            this.pendingMoveTo = { x: pos.x, y: pos.y };
        },
        rotateBy: (angle: number): void => {
            this.pendingRotateBy -= angle;
        },
        zoomBy: (delta: number): void => {
            this.pendingZoomBy += delta;
        },

        // A direction of at most unit length
        move: (direction: Point): void => {
            this.moveDirection = direction;
            this.updateMoveSpeed();
        },
        sprint: (held: boolean): void => {
            this.sprinting = held;
            this.updateMoveSpeed();
        },
        rotate: (rate: number): void => {
            this.rotateSpeed = -rate * CameraConst.CURSOR_ROTATE_SPEED;
        },
        zoom: (rate: number): void => {
            this.zoomSpeed = rate * CameraConst.CURSOR_ZOOM_SPEED;
        },

        interactStart: (pos: Point): void => this.pushInteract('start', pos),
        interactMove: (pos: Point): void => this.pushInteract('move', pos),
        interactEnd: (pos: Point): void => this.pushInteract('end', pos)
    };

    clear(): void {
        this.pendingMoveTo = null;
        this.pendingRotateBy = 0;
        this.pendingZoomBy = 0;
        this.pendingInteractCount = 0;
    }

    private updateMoveSpeed(): void {
        const speed = CameraConst.CURSOR_MOVE_SPEED * (this.sprinting ? CameraConst.CURSOR_SPRINT_MULTIPLIER : 1);
        this.moveSpeed.set(this.moveDirection.x * speed, this.moveDirection.y * speed);
    }

    private pushInteract(kind: PendingInteractKind, pos: Point): void {
        if (this.pendingInteractCount < this.pendingInteracts.length) {
            const slot = this.pendingInteracts[this.pendingInteractCount]!;
            slot.kind = kind;
            slot.x = pos.x;
            slot.y = pos.y;
        } else {
            this.pendingInteracts.push({ kind, x: pos.x, y: pos.y });
        }
        this.pendingInteractCount++;
    }
}
