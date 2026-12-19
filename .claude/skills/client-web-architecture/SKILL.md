---
name: client-web-architecture
description: >
  Architecture guide for the client/web TypeScript game client in shine-services.
  Use whenever working on any file under client/web/src — systems, resources,
  input, rendering, events, world/chunk, avatar/cursor, or experiments. Invoke
  before writing or reviewing any code in that tree.
---

# Client Web Architecture

`client/web/src/` — TypeScript WebGPU game loop around a central `Game` store.

## `engine/` layout

| Folder | Role |
|---|---|
| `resources/` | Resource-lifetime primitives (ownership tracking, disposal-aware mesh wrappers) |
| `loaders/` | Asset ingestion from external formats, no scene objects |
| `geometry/` | Geometry-building functions, no materials or scene graph |
| `scene/` | Scene-graph classes meant to be added to the Three.js scene |
| `scene/instancing/` | GPU instanced-mesh rendering subsystem |
| `compositor/` | Renderer/scene setup, debug panel, perf metrics |
| `input/` | Typed input system: detectors → signals → schemas → game actions |
| `utils/` | Small stateless helpers; private modules re-exported via a barrel — always import from the barrel |

## Game — central store (`engine/game.ts`)

Three groups; no formal type boundary — just construction order.

### Engine core
Infra everything else depends on. Passed as constructor args.

| Field | Type | Role |
|---|---|---|
| `events` | `EventTarget` | typed event bus |
| `renderContext` | `RenderContext` | WebGPU renderer + Three.js scene |
| `debugPanel` | `DebugPanel` | lil-gui debug UI |
| `performanceMetrics` | `PerformanceMetrics` | frame/GPU stats |
| `inputState` | `InputState` (`game/input-state.ts`) | per-frame input accumulator with the game's input actions |
| `inputSystem` | `InputSystem` | DOM → detectors → schemas → inputState actions |

### Resources
Domain data stores. Read/write own state, may fire events, no direct cross-resource calls.

| Field | Type | Depends on |
|---|---|---|
| `camera` | `Camera` | events |
| `worldCursor` | `WorldCursor` | renderContext.scene, events |
| `world` | `World` | events, debugPanel |

### Systems
Per-frame workers. Implement `GameSystem` (`engine/game-system.ts`):
```ts
interface GameSystem { name: string; update(dt: number): void; dispose(): void; }
```
Run in order; read resources, write resources or emit events. Never call each other directly.

| System | Reads | Writes/emits |
|---|---|---|
| `CameraViewportSystem` | renderContext | camera aspect |
| `CursorDriveSystem` | inputState, camera | worldCursor |
| `CameraFollowCursorSystem` | worldCursor, events | camera view |
| `WorldReferenceSystem` | worldCursor, world | world rebase + events |
| `SelectionSystem` | inputState, camera, world | world selection |
| `ClearInputStateSystem` | inputState | clears pending input (runs last) |

## Events (`engine/events.ts`)

`EventDispatcher.dispatch<T>(name, detail)` — typed dispatch.
`EventSubscriptions.on<T>(name, handler)` — managed listeners, auto-cleanup via `dispose()`.

Rule: no DOM event controls game logic directly. DOM → `InputState` → systems.

## Input pipeline

```
DOM → RawInput (one listener per event type)
    → Detectors (one per definition, shared by all schemas) → typed signals
    → Schema mappings + exclusive groups (game/input-schemas.ts)
    → InputSystem — one active schema at a time, auto-switch only while idle
    → InputState actions (game/input-state.ts) — cleared by ClearInputStateSystem
```

Apps map `input.*` sources (`engine/input/catalog.ts`) to actions with `schema<State>(name).map(source, (s) => s.actions.x)`. `InputState` fields: `pointerPos`, `moveSpeed`, `rotateSpeed`, `zoomSpeed`, `pendingMoveTo`, `pendingRotateBy`, `pendingZoomBy`.

## Experiments (`experiments/`)

Isolated prototypes — not in `Game`, not shipped. Extend `Experiment` base class
(`experiments/experiment.ts`): own Three.js scene + camera + renderer + OrbitControls.
Minimal pattern: extend, build geometry in ctor, call `this.start()`, lil-gui params, `regenerate()` on change.
See `experiments/hex-mesh/` or `experiments/cdt/` as reference.

## Standalone (dev-only) code

`src/standalone/` is the standalone page (`index.html` → `main.ts`) and its dev `WebSocketStreamHub`. It is not part of the bundle (`src/index.ts`), which the Svelte host embeds with its own `StreamHub`. Nothing outside `standalone/` may import it (ESLint `no-restricted-imports`). The shared `StreamHub` contract stays in `engine/net/stream-hub.ts`.

## Adding things

- **Resource**: construct in `Game`, dispose in `Game.dispose()`
- **System**: impl `GameSystem`, register in `game.ts` `this.systems[]` in correct order
- **Event**: add const name, dispatch with `EventDispatcher`, subscribe with `EventSubscriptions`
- **Experiment**: extend `Experiment` in new `experiments/<name>/` — never wired into `Game`

## Ref docs

| Doc | Load when |
|---|---|
| `docs/client/stream-client.md` | touching streams (chat, pixel map), `client/stream-client`, `client/game-bindings`, `crates/shine-game/src/replica`, or the Rust/TS duplicated chat rules and their parity tests |
| `docs/client/web/input-system.md` | working on anything in `engine/input/` |
| `docs/client/web/chunk-lifecycle.html` | working on world streaming, chunk load/unload, or `WorldReferenceSystem` |
| `docs/client/web/world-reference-change.html` | working on world rebase, coordinate rebasing, or `WorldReferenceSystem` events |
