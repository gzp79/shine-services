/* tslint:disable */
/* eslint-disable */

export type BaseLayerOp =
| { op: "sync" }
| { op: "clear"; value: number }
| { op: "setQuadrant"; tile: number; quadrant: number; value: number }
| { op: "setCell"; cell: number; value: number };

interface World {
    chunk_world_offset(ref_q: number, ref_r: number, q: number, r: number): [number, number];
    update_base_layer(q: number, r: number, op: BaseLayerOp): ChangeLog | undefined;
}



export type ReplicaStreamStatus = "waiting" | "live" | "desynced";

export type ReplicaApplyResult = "applied" | "resubscribe" | "diverged";

export class CdtMesh {
    private constructor();
    free(): void;
    [Symbol.dispose](): void;
    constraints(): Uint32Array;
    error_message(): string | undefined;
    triangles(): Uint32Array;
    vertices(): Float32Array;
}

export class ChangeLog {
    private constructor();
    free(): void;
    [Symbol.dispose](): void;
    /**
     * Change-log bit count (matches `values().length`); TS wraps `len`/`packed_words` into a
     * `BitSetLike`.
     */
    len(): number;
    /**
     * Internal packed change-log storage: one bit per tile id, set if it changed during
     * `update`. Not a public bit-set API by itself — TS wraps it via `asBitSet`.
     */
    packed_words(): Uint32Array;
    /**
     * All tile values in the layer, dense per tile id.
     */
    values(): Uint32Array;
}

export class ChatReplay {
    free(): void;
    [Symbol.dispose](): void;
    /**
     * Appends a command to the log. Throws when the bytes are not a canonical, well-formed command: the server
     * refuses those at ingest, so they never reach the log.
     */
    apply(command_id: string, user_id: string, command: Uint8Array): void;
    chain_hash(): string;
    constructor();
    /**
     * The postcard bytes of the state, as the server stores it in a snapshot.
     */
    snapshot(): Uint8Array;
    /**
     * The hashes are `u64`: decimal strings, as in `chat-golden.json`.
     */
    state_hash(): string;
    version(): number;
}

/**
 * Zero-copy WASM view over a CornerCells snapshot.
 */
export class CornerCells {
    private constructor();
    free(): void;
    [Symbol.dispose](): void;
    cell_ids(): Uint32Array | undefined;
    indices(): Uint32Array | undefined;
    ranges(): Uint32Array | undefined;
    /**
     * Whether the source chunk is unchanged; `false` means every accessor returns `undefined`.
     */
    valid(): boolean;
    vertices(): Float32Array | undefined;
}

/**
 * Which side of a CornerCells polygon a tile belongs to. Matches Rust CornerSide indices exactly.
 */
export enum CornerSide {
    Owner = 0,
    CcwNeighbor = 1,
    CwNeighbor = 2,
}

/**
 * Zero-copy WASM view over an EdgeCells snapshot.
 */
export class EdgeCells {
    private constructor();
    free(): void;
    [Symbol.dispose](): void;
    cell_ids(): Uint32Array | undefined;
    indices(): Uint32Array | undefined;
    ranges(): Uint32Array | undefined;
    /**
     * Whether the source chunk is unchanged; `false` means every accessor returns `undefined`.
     */
    valid(): boolean;
    vertices(): Float32Array | undefined;
}

/**
 * Which side of an EdgeCells polygon a tile belongs to. Matches Rust EdgeSide indices exactly.
 */
export enum EdgeSide {
    Owner = 0,
    Neighbor = 1,
}

/**
 * 6 neighbor direction for a flat-topped hex grid in CCW order.
 */
export enum HexFlatDir {
    NE = 0,
    N = 1,
    NW = 2,
    SW = 3,
    S = 4,
    SE = 5,
}

export class HexMesh {
    private constructor();
    free(): void;
    [Symbol.dispose](): void;
    dual(): WiredPolygonMeshHandle;
    primal(): WiredPolygonMeshHandle;
    world_size(): number;
}

/**
 * 6 neighbor direction for a pointy-topped hex grid in CCW order.
 */
export enum HexPointyDir {
    E = 0,
    NE = 1,
    NW = 2,
    W = 3,
    SW = 4,
    SE = 5,
}

/**
 * Zero-copy WASM view over an InnerCells snapshot.
 */
export class InnerCells {
    private constructor();
    free(): void;
    [Symbol.dispose](): void;
    cell_ids(): Uint32Array | undefined;
    indices(): Uint32Array | undefined;
    ranges(): Uint32Array | undefined;
    /**
     * Whether the source chunk is unchanged; `false` means every accessor returns `undefined`.
     */
    valid(): boolean;
    vertices(): Float32Array | undefined;
}

/**
 * The pixel map stream of one client. It moves no data: the caller sends the frames it returns and
 * feeds it the frames of the server.
 */
export class PixelMapStream {
    free(): void;
    [Symbol.dispose](): void;
    /**
     * The colors as the user sees them (confirmed and pending), row by row.
     */
    colors(): Uint8Array;
    /**
     * How many pending paints syncs have dropped since the start: they are not sent again.
     */
    dropped_count(): number;
    /**
     * Applies a text frame of the server; tells what the caller has to do next: nothing, send `subscribe_frame()`
     * again, or note that a checkpoint contradicted the state (the stream is desynced; the usual retry resyncs it).
     */
    apply_message(text: string): ReplicaApplyResult;
    height(): number;
    constructor(stream_id: string, user_id: string);
    /**
     * Paints a pixel: it shows at once and is pending until the server confirms it. Returns the frame
     * to send. Throws when the stream is not live or the arguments are not valid.
     */
    paint(x: number, y: number, color: number, command_id: string): string;
    palette_size(): number;
    pending_count(): number;
    /**
     * One byte per pixel, 1 where a paint of this client is not confirmed yet.
     */
    pending_mask(): Uint8Array;
    /**
     * Starts over as after a connect; returns the subscribe frame to send.
     */
    resync(): string;
    /**
     * Changes whenever the colors or the pending mask change.
     */
    revision(): number;
    status(): ReplicaStreamStatus;
    subscribe_frame(): string;
    /**
     * The version of the confirmed state.
     */
    version(): number;
    width(): number;
}

/**
 * Zero-copy WASM view over a TileGeometries snapshot.
 */
export class TileGeometries {
    private constructor();
    free(): void;
    [Symbol.dispose](): void;
    /**
     * Number of tiles (`tile_distortions().length / 8`), `undefined` if the source chunk changed.
     */
    tile_count(): number | undefined;
    tile_distortions(): Float32Array | undefined;
    /**
     * Per-tile-edge blend factor (4 per tile); currently always 0.5, see `TileGeometries::tile_edge_blends`.
     */
    tile_edge_blends(): Float32Array | undefined;
    /**
     * Whether the source chunk is unchanged; `false` means every accessor returns `undefined`.
     */
    valid(): boolean;
}

/**
 * Zero-copy WASM view over a WiredPolygonMesh.
 * All accessors return views into Wasm linear memory — clone on the JS side
 * (e.g. `arr.slice()`) if the data must outlive this object or any further Wasm call.
 */
export class WiredPolygonMeshHandle {
    private constructor();
    free(): void;
    [Symbol.dispose](): void;
    has_wires(): boolean;
    indices(): Uint32Array;
    ranges(): Uint32Array;
    vertices(): Float32Array;
    wire_indices(): Uint32Array;
    wire_ranges(): Uint32Array;
}

export class World {
    free(): void;
    [Symbol.dispose](): void;
    const_cell_world_size(): number;
    const_chunk_world_size(): number;
    corner_cells(q: number, r: number, corner_idx: HexPointyDir): CornerCells | undefined;
    edge_cells(q: number, r: number, edge_idx: HexFlatDir): EdgeCells | undefined;
    hex_vertices(q: number, r: number): Float32Array | undefined;
    init_chunk(q: number, r: number): void;
    inner_cells(q: number, r: number): InnerCells | undefined;
    constructor();
    remove_chunk(q: number, r: number): void;
    tile_geometries(q: number, r: number): TileGeometries | undefined;
}

/**
 * Generate a CDT from random points and constraint edges.
 * `config_json`: { "n_points": u32, "n_edges": u32, "seed": u32, "bound": i32 }
 */
export function generate_cdt(config_json: string): CdtMesh;

/**
 * Generate a hex quad mesh from a JSON config string.
 */
export function generate_mesh(config_json: string): HexMesh;

/**
 * Axial distance between two hex coordinates.
 */
export function hex_distance(aq: number, ar: number, bq: number, br: number): number;

/**
 * Nearest flat-top hex [q, r] for world position (x, y) with given circumradius size.
 * Inverse of hex_flat_to_position.
 */
export function hex_flat_from_position(x: number, y: number, size: number): Int32Array;

/**
 * Neighbor of (q, r) in the given flat-top direction. Returns [q, r].
 */
export function hex_flat_neighbor(q: number, r: number, dir: HexFlatDir): Int32Array;

/**
 * World position [x, y] of the flat-top hex center at (q, r) with given circumradius size.
 */
export function hex_flat_to_position(q: number, r: number, size: number): Float32Array;

/**
 * Nearest pointy-top hex [q, r] for world position (x, y) with given circumradius size.
 * Inverse of hex_pointy_to_position.
 */
export function hex_pointy_from_position(x: number, y: number, size: number): Int32Array;

/**
 * Neighbor of (q, r) in the given pointy-top direction. Returns [q, r].
 */
export function hex_pointy_neighbor(q: number, r: number, dir: HexPointyDir): Int32Array;

/**
 * World position [x, y] of the pointy-top hex center at (q, r) with given circumradius size.
 */
export function hex_pointy_to_position(q: number, r: number, size: number): Float32Array;

/**
 * Flat [q0,r0, q1,r1, ...] for the ring at given radius from (q, r).
 * Order: starts at direction-0 corner, walks CCW — matches Rust RingIterator.
 */
export function hex_ring(q: number, r: number, radius: number): Int32Array;

export function memory_info(): any;

export function start(): void;

export type InitInput = RequestInfo | URL | Response | BufferSource | WebAssembly.Module;

export interface InitOutput {
    readonly memory: WebAssembly.Memory;
    readonly __wbg_cdtmesh_free: (a: number, b: number) => void;
    readonly __wbg_changelog_free: (a: number, b: number) => void;
    readonly __wbg_chatreplay_free: (a: number, b: number) => void;
    readonly __wbg_cornercells_free: (a: number, b: number) => void;
    readonly __wbg_edgecells_free: (a: number, b: number) => void;
    readonly __wbg_hexmesh_free: (a: number, b: number) => void;
    readonly __wbg_innercells_free: (a: number, b: number) => void;
    readonly __wbg_pixelmapstream_free: (a: number, b: number) => void;
    readonly __wbg_tilegeometries_free: (a: number, b: number) => void;
    readonly __wbg_wiredpolygonmeshhandle_free: (a: number, b: number) => void;
    readonly __wbg_world_free: (a: number, b: number) => void;
    readonly cdtmesh_constraints: (a: number) => any;
    readonly cdtmesh_error_message: (a: number) => [number, number];
    readonly cdtmesh_triangles: (a: number) => any;
    readonly cdtmesh_vertices: (a: number) => any;
    readonly changelog_len: (a: number) => number;
    readonly changelog_packed_words: (a: number) => any;
    readonly changelog_values: (a: number) => any;
    readonly chatreplay_apply: (a: number, b: number, c: number, d: number, e: number, f: number, g: number) => [number, number];
    readonly chatreplay_chain_hash: (a: number) => [number, number];
    readonly chatreplay_new: () => number;
    readonly chatreplay_snapshot: (a: number) => [number, number, number, number];
    readonly chatreplay_state_hash: (a: number) => [number, number];
    readonly chatreplay_version: (a: number) => number;
    readonly cornercells_cell_ids: (a: number) => any;
    readonly cornercells_indices: (a: number) => any;
    readonly cornercells_ranges: (a: number) => any;
    readonly cornercells_valid: (a: number) => number;
    readonly cornercells_vertices: (a: number) => any;
    readonly edgecells_cell_ids: (a: number) => any;
    readonly edgecells_indices: (a: number) => any;
    readonly edgecells_ranges: (a: number) => any;
    readonly edgecells_valid: (a: number) => number;
    readonly edgecells_vertices: (a: number) => any;
    readonly generate_cdt: (a: number, b: number) => number;
    readonly generate_mesh: (a: number, b: number) => [number, number, number];
    readonly hex_distance: (a: number, b: number, c: number, d: number) => number;
    readonly hex_flat_from_position: (a: number, b: number, c: number) => [number, number];
    readonly hex_flat_neighbor: (a: number, b: number, c: number) => [number, number];
    readonly hex_flat_to_position: (a: number, b: number, c: number) => [number, number];
    readonly hex_pointy_from_position: (a: number, b: number, c: number) => [number, number];
    readonly hex_pointy_neighbor: (a: number, b: number, c: number) => [number, number];
    readonly hex_pointy_to_position: (a: number, b: number, c: number) => [number, number];
    readonly hex_ring: (a: number, b: number, c: number) => [number, number];
    readonly hexmesh_dual: (a: number) => number;
    readonly hexmesh_primal: (a: number) => number;
    readonly hexmesh_world_size: (a: number) => number;
    readonly innercells_cell_ids: (a: number) => any;
    readonly innercells_indices: (a: number) => any;
    readonly innercells_ranges: (a: number) => any;
    readonly innercells_valid: (a: number) => number;
    readonly innercells_vertices: (a: number) => any;
    readonly memory_info: () => any;
    readonly pixelmapstream_colors: (a: number) => [number, number];
    readonly pixelmapstream_dropped_count: (a: number) => number;
    readonly pixelmapstream_apply_message: (a: number, b: number, c: number) => [number, number, number];
    readonly pixelmapstream_height: (a: number) => number;
    readonly pixelmapstream_new: (a: number, b: number, c: number, d: number) => [number, number, number];
    readonly pixelmapstream_paint: (a: number, b: number, c: number, d: number, e: number, f: number) => [number, number, number, number];
    readonly pixelmapstream_palette_size: (a: number) => number;
    readonly pixelmapstream_pending_count: (a: number) => number;
    readonly pixelmapstream_pending_mask: (a: number) => [number, number];
    readonly pixelmapstream_resync: (a: number) => [number, number];
    readonly pixelmapstream_revision: (a: number) => number;
    readonly pixelmapstream_status: (a: number) => [number, number];
    readonly pixelmapstream_subscribe_frame: (a: number) => [number, number];
    readonly pixelmapstream_version: (a: number) => number;
    readonly pixelmapstream_width: (a: number) => number;
    readonly start: () => void;
    readonly tilegeometries_tile_count: (a: number) => number;
    readonly tilegeometries_tile_distortions: (a: number) => any;
    readonly tilegeometries_tile_edge_blends: (a: number) => any;
    readonly tilegeometries_valid: (a: number) => number;
    readonly wiredpolygonmeshhandle_has_wires: (a: number) => number;
    readonly wiredpolygonmeshhandle_indices: (a: number) => any;
    readonly wiredpolygonmeshhandle_ranges: (a: number) => any;
    readonly wiredpolygonmeshhandle_vertices: (a: number) => any;
    readonly wiredpolygonmeshhandle_wire_indices: (a: number) => any;
    readonly wiredpolygonmeshhandle_wire_ranges: (a: number) => any;
    readonly world_chunk_world_offset: (a: number, b: number, c: number, d: number, e: number) => [number, number];
    readonly world_const_cell_world_size: (a: number) => number;
    readonly world_const_chunk_world_size: (a: number) => number;
    readonly world_corner_cells: (a: number, b: number, c: number, d: number) => number;
    readonly world_edge_cells: (a: number, b: number, c: number, d: number) => number;
    readonly world_hex_vertices: (a: number, b: number, c: number) => [number, number];
    readonly world_init_chunk: (a: number, b: number, c: number) => void;
    readonly world_inner_cells: (a: number, b: number, c: number) => number;
    readonly world_new: () => number;
    readonly world_remove_chunk: (a: number, b: number, c: number) => void;
    readonly world_tile_geometries: (a: number, b: number, c: number) => number;
    readonly world_update_base_layer: (a: number, b: number, c: number, d: any) => [number, number, number];
    readonly __wbindgen_malloc: (a: number, b: number) => number;
    readonly __wbindgen_realloc: (a: number, b: number, c: number, d: number) => number;
    readonly __wbindgen_exn_store: (a: number) => void;
    readonly __externref_table_alloc: () => number;
    readonly __wbindgen_externrefs: WebAssembly.Table;
    readonly __wbindgen_free: (a: number, b: number, c: number) => void;
    readonly __externref_table_dealloc: (a: number) => void;
    readonly __externref_drop_slice: (a: number, b: number) => void;
    readonly __wbindgen_start: () => void;
}

export type SyncInitInput = BufferSource | WebAssembly.Module;

/**
 * Instantiates the given `module`, which can either be bytes or
 * a precompiled `WebAssembly.Module`.
 *
 * @param {{ module: SyncInitInput }} module - Passing `SyncInitInput` directly is deprecated.
 *
 * @returns {InitOutput}
 */
export function initSync(module: { module: SyncInitInput } | SyncInitInput): InitOutput;

/**
 * If `module_or_path` is {RequestInfo} or {URL}, makes a request and
 * for everything else, calls `WebAssembly.instantiate` directly.
 *
 * @param {{ module_or_path: InitInput | Promise<InitInput> }} module_or_path - Passing `InitInput` directly is deprecated.
 *
 * @returns {Promise<InitOutput>}
 */
export default function __wbg_init (module_or_path?: { module_or_path: InitInput | Promise<InitInput> } | InitInput | Promise<InitInput>): Promise<InitOutput>;
