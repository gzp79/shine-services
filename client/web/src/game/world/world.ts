import { World } from '#wasm';
import * as THREE from 'three';
import { ChunkConst } from '../../constants';
import type { DebugPanel } from '../../engine/compositor/debug-panel';
import { EventDispatcher, EventSubscriptions } from '../../engine/events';
import type { TextSpriteFactory } from '../../engine/resources/text-sprite';
import { span } from '../../engine/utils';
import {
    WORLD_FOCUS_CHANGED,
    WORLD_REFERENCE_CHANGED,
    type WorldFocusChangedEvent,
    type WorldReferenceChangedEvent
} from '../systems/world-reference-system';
import { Chunk } from './chunk';
import { ChunkCorner, ChunkCornerId } from './chunk-corner';
import { ChunkEdge, ChunkEdgeId } from './chunk-edge';
import { ChunkId, HexFlatDir, HexPointyDir } from './chunk-id';
import { CellWires } from './diagnostics/cell-wires';
import { ChunkLabels } from './diagnostics/chunk-labels';
import type { Diagnostic } from './diagnostics/diagnostic';
import { SelectionManager } from './selection/selection-manager';
import type { WorldEntity, WorldEntityId } from './world-entity';
import { ENTITY_LOADED, ENTITY_UNLOADED, type EntityLoadedEvent, type EntityUnloadedEvent } from './world-events';

type WorldConsts = {
    chunkWorldSize: number;
    cellWorldSize: number;
};

export class GameWorld {
    private readonly SCOPE = 'World';
    readonly group = new THREE.Group();
    private readonly world: World;
    readonly chunks = new Map<string, Chunk>();
    readonly chunkEdges = new Map<string, ChunkEdge>();
    readonly chunkCorners = new Map<string, ChunkCorner>();
    private _referenceChunkId = ChunkId.ORIGIN;
    private _focusedChunkId = ChunkId.ORIGIN;
    private readonly subscriptions: EventSubscriptions;
    private readonly dispatcher: EventDispatcher;
    readonly selection: SelectionManager;
    private readonly diagnostics: Diagnostic[] = [];
    private readonly debugPanel: DebugPanel | null;
    private pendingChunkUpdate: number | null = null;
    private loadQueue: ChunkId[] = [];

    public readonly consts: WorldConsts;

    get referenceChunkId(): ChunkId {
        return this._referenceChunkId;
    }

    get focusedChunkId(): ChunkId {
        return this._focusedChunkId;
    }

    constructor(textSprites: TextSpriteFactory, events: EventTarget, debugPanel: DebugPanel | null) {
        this.world = new World();
        this.consts = {
            chunkWorldSize: this.world.const_chunk_world_size(),
            cellWorldSize: this.world.const_cell_world_size()
        };
        this.subscriptions = new EventSubscriptions(events);
        this.dispatcher = new EventDispatcher(events);
        this.selection = new SelectionManager(events, debugPanel);
        this.debugPanel = debugPanel;

        // Register diagnostics
        this.diagnostics.push(new ChunkLabels(this, textSprites, events, debugPanel));
        this.diagnostics.push(new CellWires(this, events, debugPanel));

        // Subscribe to world reference changed
        this.subscriptions.on<WorldReferenceChangedEvent>(WORLD_REFERENCE_CHANGED, this.handleWorldReferenceChanged);
        this.subscriptions.on<WorldFocusChangedEvent>(WORLD_FOCUS_CHANGED, this.handleWorldFocusChanged);

        this.loadQueue = Array.from(this._focusedChunkId.spiral(ChunkConst.MAX_LOADED_DISTANCE));
        this.scheduleLoadQueue();
    }

    getEntity(id: WorldEntityId): WorldEntity | undefined {
        switch (id.kind) {
            case 'chunk':
                return this.chunks.get(id.key());
            case 'edge':
                return this.chunkEdges.get(id.key());
            case 'corner':
                return this.chunkCorners.get(id.key());
        }
    }

    *entities(): Iterable<WorldEntity> {
        yield* this.chunks.values();
        yield* this.chunkEdges.values();
        yield* this.chunkCorners.values();
    }

    loadChunk(id: ChunkId): Chunk {
        const key = id.key();
        const existing = this.chunks.get(key);
        if (existing) return existing;

        using _s = span(`loadChunk(${id.q},${id.r})`);

        this.world.init_chunk(id.q, id.r);

        const chunk = new Chunk(this.world, id, this.subscriptions.events);
        this.group.add(chunk.group);
        this.chunks.set(key, chunk);
        this.updateDebugPanel();

        chunk.init(this._referenceChunkId);
        this.dispatcher.dispatch<EntityLoadedEvent>(ENTITY_LOADED, { id: chunk.id });

        this.updateChunkEdgesForChunk(id);
        for (const dir of [HexFlatDir.SW, HexFlatDir.S, HexFlatDir.SE] as const) {
            this.updateChunkEdgesForChunk(id.neighbor(dir));
        }

        this.updateChunkCornersForChunk(id);
        for (const dir of [
            HexFlatDir.SW,
            HexFlatDir.S,
            HexFlatDir.SE,
            HexFlatDir.NE,
            HexFlatDir.N,
            HexFlatDir.NW
        ] as const) {
            this.updateChunkCornersForChunk(id.neighbor(dir));
        }

        return chunk;
    }

    unloadChunk(id: ChunkId): void {
        const key = id.key();
        const chunk = this.chunks.get(key);
        if (!chunk) return;

        this.selection.clearIfOwner(chunk);

        this.removeChunkEdgesForChunk(id);
        this.removeChunkCornersForChunk(id);

        this.dispatcher.dispatch<EntityUnloadedEvent>(ENTITY_UNLOADED, { id: chunk.id });
        this.group.remove(chunk.group);
        chunk.dispose();
        this.chunks.delete(key);
        this.world.remove_chunk(id.q, id.r);
        this.updateDebugPanel();
    }

    dispose(): void {
        if (this.pendingChunkUpdate !== null) {
            cancelIdleCallback(this.pendingChunkUpdate);
            this.pendingChunkUpdate = null;
        }
        this.loadQueue = [];

        // Cleanup event listeners
        this.subscriptions.dispose();

        for (let i = this.diagnostics.length - 1; i >= 0; i--) {
            this.diagnostics[i].dispose();
        }

        // Dispose boundary entities
        for (const edge of this.chunkEdges.values()) {
            this.group.remove(edge.group);
            edge.dispose();
        }
        this.chunkEdges.clear();

        for (const corner of this.chunkCorners.values()) {
            this.group.remove(corner.group);
            corner.dispose();
        }
        this.chunkCorners.clear();

        // Dispose chunks
        for (const chunk of this.chunks.values()) {
            this.group.remove(chunk.group);
            chunk.dispose();
        }
        this.chunks.clear();

        this.debugPanel?.removeScope(this.SCOPE);
        this.world.free();
    }

    private handleWorldReferenceChanged = (event: WorldReferenceChangedEvent): void => {
        this._referenceChunkId = event.newChunkId;

        const delta = event.deltaPosition;
        for (const chunk of this.chunks.values()) {
            chunk.group.position.x += delta.x;
            chunk.group.position.y += delta.y;
        }
        for (const edge of this.chunkEdges.values()) {
            edge.group.position.x += delta.x;
            edge.group.position.y += delta.y;
        }
        for (const corner of this.chunkCorners.values()) {
            corner.group.position.x += delta.x;
            corner.group.position.y += delta.y;
        }
    };

    private handleWorldFocusChanged = (event: WorldFocusChangedEvent): void => {
        this._focusedChunkId = event.newChunkId;
        this.updateDebugPanel();

        if (this.pendingChunkUpdate !== null) {
            cancelIdleCallback(this.pendingChunkUpdate);
        }

        // Rebuild load queue sorted by distance (closest first), then drain it chunk-by-chunk
        this.loadQueue = Array.from(this._focusedChunkId.spiral(ChunkConst.MAX_LOADED_DISTANCE)).filter(
            (id) => !this.chunks.has(id.key())
        );

        this.unloadDistantChunks();
        this.scheduleLoadQueue();
    };

    private scheduleLoadQueue(): void {
        if (this.loadQueue.length === 0) return;
        this.pendingChunkUpdate = requestIdleCallback((deadline) => {
            this.pendingChunkUpdate = null;
            while (this.loadQueue.length > 0 && deadline.timeRemaining() > 1) {
                const chunkId = this.loadQueue.shift()!;
                this.loadChunk(chunkId);
            }
            this.scheduleLoadQueue();
        });
    }

    private updateChunkEdgesForChunk(chunkId: ChunkId): void {
        if (!this.chunks.has(chunkId.key())) {
            return;
        }

        for (const edgeIdx of [HexFlatDir.NE, HexFlatDir.N, HexFlatDir.NW] as const) {
            const edgeId = new ChunkEdgeId(chunkId, edgeIdx);
            if (this.chunkEdges.has(edgeId.key())) {
                continue;
            }
            const [, neighbor] = edgeId.involvedChunkIds();
            if (!this.chunks.has(neighbor.key())) {
                continue;
            }

            const entity = new ChunkEdge(this.world, edgeId, this.subscriptions.events);
            entity.init(this._referenceChunkId);
            this.group.add(entity.group);
            this.chunkEdges.set(edgeId.key(), entity);
            this.dispatcher.dispatch<EntityLoadedEvent>(ENTITY_LOADED, { id: entity.id });
        }
    }

    private removeChunkEdgesForChunk(chunkId: ChunkId): void {
        for (const [key, edge] of this.chunkEdges.entries()) {
            if (edge.id.involvedChunkIds().some((id) => id.equals(chunkId))) {
                this.selection.clearIfOwner(edge);

                this.dispatcher.dispatch<EntityUnloadedEvent>(ENTITY_UNLOADED, { id: edge.id });
                this.group.remove(edge.group);
                edge.dispose();
                this.chunkEdges.delete(key);
            }
        }
    }

    private updateChunkCornersForChunk(chunkId: ChunkId): void {
        if (!this.chunks.has(chunkId.key())) {
            return;
        }

        for (const cornerIdx of [HexPointyDir.E, HexPointyDir.NE, HexPointyDir.NW] as const) {
            const cornerId = new ChunkCornerId(chunkId, cornerIdx);
            if (this.chunkCorners.has(cornerId.key())) {
                continue;
            }
            const [, n1, n2] = cornerId.involvedChunkIds();
            if (!this.chunks.has(n1.key()) || !this.chunks.has(n2.key())) {
                continue;
            }

            const entity = new ChunkCorner(this.world, cornerId, this.subscriptions.events);
            entity.init(this._referenceChunkId);
            this.group.add(entity.group);
            this.chunkCorners.set(cornerId.key(), entity);
            this.dispatcher.dispatch<EntityLoadedEvent>(ENTITY_LOADED, { id: entity.id });
        }
    }

    private removeChunkCornersForChunk(chunkId: ChunkId): void {
        for (const [key, corner] of this.chunkCorners.entries()) {
            if (corner.id.involvedChunkIds().some((id) => id.equals(chunkId))) {
                this.selection.clearIfOwner(corner);
                this.dispatcher.dispatch<EntityUnloadedEvent>(ENTITY_UNLOADED, { id: corner.id });
                this.group.remove(corner.group);
                corner.dispose();
                this.chunkCorners.delete(key);
            }
        }
    }

    private unloadDistantChunks(): void {
        const chunksWithDistance = Array.from(this.chunks.values())
            .map((chunk) => ({ chunk, distance: chunk.id.distanceTo(this._focusedChunkId) }))
            .sort((a, b) => b.distance - a.distance);

        for (const { chunk } of chunksWithDistance.filter((c) => c.distance > ChunkConst.MAX_TRACKED_DISTANCE)) {
            this.unloadChunk(chunk.id);
        }

        if (this.chunks.size > ChunkConst.MAX_TRACKED_COUNT) {
            const chunksToRemove = this.chunks.size - ChunkConst.MAX_TRACKED_COUNT;
            for (const { chunk } of chunksWithDistance
                .filter((c) => c.distance <= ChunkConst.MAX_TRACKED_DISTANCE)
                .slice(0, chunksToRemove)) {
                this.unloadChunk(chunk.id);
            }
        }
    }

    private updateDebugPanel(): void {
        this.debugPanel?.set(this.SCOPE, 'Focused Chunk', `(${this._focusedChunkId.q}, ${this._focusedChunkId.r})`);
        this.debugPanel?.set(this.SCOPE, 'Loaded Chunks', this.chunks.size.toString());
    }
}
