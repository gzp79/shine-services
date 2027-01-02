# Game Stages

_Game stages own mode-specific presentation and behavior while the game shares long-lived resources and rendering infrastructure._

## Problem

The game needs a loading mode followed by the playable world, with room for additional modes that configure their own input, systems, and presentation. Transitions replace mode-specific render layers without rebuilding shared services or the renderer. The loading presentation is a full-screen field of luminous spheres with a progress slider and percentage counter beneath it. The loading scene does not wait for world chunks; an empty world is valid while chunk streaming continues in the background.

## Approaches

| Approach                                                                            | Trade-off                                                                                                            | Decision                                                                            |
| ----------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------- |
| Keep one game-owned scene and camera, with each stage changing its contents         | Minimizes render API changes, but couples stages through shared scene/camera state.                                  | Not selected                                                                        |
| Make each stage own ordered scene/camera layers, with renderer-only `RenderContext` | Stages control their own presentation and lifecycle; requires adapting experiments to pass layers explicitly.        | Selected: clean ownership boundaries and supports full-screen or composited stages. |
| Treat every stage as an outer `SceneRuntime` scene                                  | Reuses the existing scene abstraction, but recreates runtime-level scene ownership and complicates shared resources. | Not selected                                                                        |

## Architecture

`Game` owns shared resources, rendering infrastructure, and the active stage. A stage requests a transition by constructing the next stage and calling `Game.transition(next)`. The next stage starts while the previous stage is still alive and may take ownership of its layers or other resources; then the previous stage stops and disposes what remains. A stage owns its layers, input, and ordered systems; `RenderContext` renders explicit layers without owning a scene or camera.

```mermaid
stateDiagram-v2
    [*] --> LoadingStage
    LoadingStage --> WorldStage
```

`Game.transition()` hands off lifecycle and layer ownership as follows:

```mermaid
sequenceDiagram
    participant Game
    participant Previous as Previous stage
    participant Next as Next stage
    participant Renderer as RenderContext

    Game->>Previous: update
    Previous->>Game: transition(new stage)
    Game->>Next: start(previous)
    Next->>Previous: take reusable resources
    Game->>Previous: stop and dispose remaining resources
    Game->>Renderer: render next stage layers
```

## Key rules

| Concern           | Rule                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                    |
| ----------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Shared ownership  | `Game` owns `AssetStore`, `TextSpriteFactory`, `DebugPanel`, events, and `RenderContext`; stages access shared services through their `game` reference.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                 |
| Stage ownership   | A stage owns its scene layers, camera(s), input setup, and ordered `GameSystem`s; it disposes owned objects on stop, excluding transferred layers.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                      |
| Transition        | `Game.transition(next)` calls `next.start(previous)`, then `previous.stop()`, then sets `next` current.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                 |
| Rendering         | `RenderContext` owns renderer/canvas, resizing, metrics, and ordered layer composition; it does not own a scene or camera.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                              |
| Layer composition | A stage supplies ordered layers; the first layer clears the frame, later layers preserve color and can clear depth before rendering.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                    |
| Loading           | `LoadingStage<Context = void>` runs asynchronous preparation with a monotonic progress callback and passes the returned context to a next-stage builder together with `Game`. Reported progress sets a monotonic target; displayed progress advances at 1.0 progress unit per second. Load completion targets 1, and transition occurs when loading is finished and displayed progress reaches its target. Load failures escape through the frame boundary to `SceneRuntime`'s fatal handler. The default visual uses a viewport-covering TSL shader plane to reveal a clustered field of luminous spheres from displayed progress. Each sphere has a flat solid color and a smooth antialiased edge; it appears fully at its progress threshold. A slider overlays the sphere field, with a centered percentage counter beneath it; both are driven by displayed progress. The world starts empty and streams chunks in the background; loading does not wait for chunks. |
| World mode        | `WorldStage` owns the current gameplay input and gameplay systems; world model lifetime is stage-local unless moved to shared resources when persistence is required.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                   |
| Tests             | Do not add trivial tests for stage framework plumbing; validate through type-check/build and focused integration checks where practical.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                |

## File map

| File                                                 | Role                                                                                                    |
| ---------------------------------------------------- | ------------------------------------------------------------------------------------------------------- |
| `client/web/src/game/game.ts`                        | Owns shared resources and active stage; runs rendering and stage transitions.                           |
| `client/web/src/game/game-stage.ts`                  | Base start/stop lifecycle, stage-owned layers and ordered systems, with overridable input/update hooks. |
| `client/web/src/engine/compositor/render-layer.ts`   | Scene/camera layer and clear/composition policy.                                                        |
| `client/web/src/game/loading/loading-stage.ts`       | Full-screen loading presentation, generic context handoff, and completion transition.                   |
| `client/web/src/game/loading/loading-appearance.ts`  | Procedural sphere field, progress slider, and percentage counter visual.                                  |
| `client/web/src/game/stages/world-stage.ts`          | Gameplay scene, input, and systems.                                                                     |
| `client/web/src/game/world/world.ts`                 | World state and background chunk loading.                                                               |
| `client/web/src/engine/compositor/render-context.ts` | Renderer-only composition of passed render layers, resize, and metrics.                                 |
| `client/web/src/experiments/experiment.ts`           | Adapts experiments to own their scenes and pass render layers.                                          |

<details data-agent="implementation">
<summary>Transition and layer lifecycle</summary>

A stage may request a transition from its update hook. `Game.frame()` renders the active stage after its update returns, so the handoff takes effect immediately without the old stage being updated or rendered again. `Game.transition(next)` calls `next.start(previous)`, then `previous.stop()`, and finally makes `next` current. A stage can call `previous.takeLayer(layer)` in its `onStart` hook to adopt a layer; `previous.stop()` only disposes layers it still owns. Shared state that must survive more than one transition belongs in `Game` resources.

</details>
