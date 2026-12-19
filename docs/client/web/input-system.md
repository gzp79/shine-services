# Input System

*Typed input sources wired to game-owned actions through declarative schemas; one set of browser listeners and one detector per physical source.*

## Problem

Games and experiments need the same physical inputs (mouse, touch, keys, wheel, gamepad, on-screen stick) to mean different things per mode: desktop or controller, running or climbing. The engine separates browser events, detection of gestures, the mapping from inputs to actions, and the game's own state, so that a mapping that does not type-check does not compile, a gesture can never emit contradicting outcomes, and switching modes never leaves an action stuck. Runtime state belongs to one `InputSystem`; nothing is global.

## Architecture

The app declares schemas against its own state type; the builder collects every signal the schemas use, creates each detector once, and installs one listener per browser event type. The runtime routes detector outputs through the active schema's mappings into the game's actions.

```mermaid
flowchart TD
    classDef indigo fill:#6366f122,stroke:#6366f1
    classDef teal fill:#14b8a622,stroke:#14b8a6
    classDef blue fill:#0ea5e922,stroke:#0ea5e9
    classDef green fill:#22c55e22,stroke:#22c55e
    classDef orange fill:#fb923c22,stroke:#fb923c
    classDef violet fill:#a855f722,stroke:#a855f7

    Browser["Browser events<br/>pointer, wheel, key, blur"]:::indigo
    Pad["Gamepad API<br/>polled in update"]:::indigo

    Builder["InputSystemBuilder<br/>collect, dedupe, build once"]:::blue
    System["InputSystem<br/>owns everything below"]:::blue
    RawIn["RawInput<br/>one listener per event type"]:::teal

    subgraph Detectors["Detectors: one instance per definition"]
        PG["PointerGesture<br/>tap, longTap, drag, longDrag"]:::teal
        PN["Pinch"]:::teal
        KS["KeyAxis / KeyHold"]:::teal
        WH["Wheel, Hover, Stroke"]:::teal
        GP["Gamepad"]:::teal
    end

    Sources["Typed signals<br/>grouped as input sources"]:::violet
    Group["Exclusive groups<br/>first activation wins"]:::orange
    Schema["Active schema<br/>signal to action mappings"]:::teal
    Game["GameState actions<br/>(value: T) to void"]:::green

    Builder -. "creates once" .-> System
    System -. "owns" .-> RawIn
    System -. "owns" .-> Detectors
    Browser --> RawIn
    RawIn -- "normalized events" --> PG
    RawIn --> PN
    RawIn --> KS
    RawIn --> WH
    Pad --> GP
    Widget --> GP
    Detectors -- "outcomes" --> Sources
    Sources --> Schema
    Group -. "arbitrates" .-> Schema
    Schema -- "calls, while active" --> Game
```

Detectors never see actions and schemas never see the DOM. Schemas that are not active still have their detectors fed, but their mappings are dropped.

### Build

`build(container)` runs once. Several schemas that mention outputs of the same detector end up with a single detector and a single set of listeners.

```mermaid
sequenceDiagram
    participant App
    participant B as InputSystemBuilder
    participant S as Schemas
    participant Sys as InputSystem
    participant R as RawInput
    participant D as Detectors

    App->>B: inputSystem(state).schema(a).schema(b)
    App->>B: build(container)
    B->>S: validate each schema against its own mappings and groups
    B->>B: collect signals of all schemas, dedupe detector definitions by identity
    B->>B: reject two detectors on one physical source
    B->>Sys: create runtime
    Sys->>D: create one detector per definition
    Sys->>R: subscribe once per event type the detectors need
    R->>D: route normalized events
    Sys->>Sys: activate the first schema
    Sys-->>App: InputSystem
```

### One pointer interaction

A press ends as exactly one outcome, decided by time and movement. Drag-type outcomes ask their exclusive group before they start; taps never do.

| | Released before the hold time | Released after the hold time |
|---|---|---|
| **Not moved past the threshold** | `tap` | `longTap` |
| **Moved past the threshold** | `drag` | `longDrag` |

```mermaid
sequenceDiagram
    participant R as RawInput
    participant P as PointerGesture
    participant G as Exclusive group
    participant M as Schema mapping
    participant A as Game action

    R->>P: pointerdown (button, id), capture pointer
    alt released in place
        R->>P: pointerup
        P->>M: tap(pos), or longTap(pos) after the hold time
        M->>A: action(pos)
    else moved past the threshold
        R->>P: pointermove
        P->>G: tryClaim
        alt granted
            G-->>P: granted
            P->>M: drag.start(pos)
            loop each move
                R->>P: pointermove
                P->>M: drag.delta(d)
                M->>A: action(d)
            end
            R->>P: pointerup or pointercancel
            P->>M: drag.end(pos)
            P->>G: release
        else denied
            G-->>P: denied
            Note over P: press is voided, no drag and no tap on release
        end
    end
```

### Exclusion

Members of an `exclusiveGroup` never run together. The group is declared apart from the mappings, so declaration order never matters. Input sources outside the group are independent.

```mermaid
sequenceDiagram
    participant R as Right drag
    participant G as Group pointerControl
    participant W as Wheel
    participant M as Middle tap
    participant A as Game actions

    R->>G: tryClaim
    G-->>R: granted (first activation)
    R->>A: cameraRotate(d)
    W->>G: tryClaim
    G-->>W: denied, output dropped
    M->>A: interact (not in the group, always runs)
    R->>G: drag end, release
    W->>G: tryClaim
    G-->>W: granted
```

When two members are decided by the same event, the one listed first in the `exclusiveGroup` array wins.

### Switching schemas

`use(name)` switches explicitly. With `autoSwitch` on, a detector's first use at the start of an interaction switches to the first other schema that maps it, but only while the active schema is idle.

```mermaid
sequenceDiagram
    participant App
    participant Sys as InputSystem
    participant Old as Old schema
    participant D as Detectors
    participant A as Game actions
    participant New as New schema

    alt explicit
        App->>Sys: use("controller")
    else autoSwitch
        D->>Sys: interaction starts on a detector the active schema does not map
        Sys->>Sys: active schema idle? else ignore
    end
    Sys->>D: cancel in-progress gestures
    D->>A: held outputs emit their neutral value
    Sys->>Old: deactivate, drop pending state
    Sys->>New: activate
    Sys-->>App: onSchemaChanged(name)
```

### Frame update

Actions are called when the outcome happens; nothing is queued, so no event is lost and no stale delta can leak into the next schema. Only polled devices wait for `update`.

```mermaid
sequenceDiagram
    participant Loop as Game loop
    participant Sys as InputSystem
    participant GP as Gamepad
    participant M as Schema mapping
    participant A as Game action

    Loop->>Sys: update(dt)
    Sys->>GP: poll, apply dead zone
    GP->>M: leftStick(v) when changed
    M->>A: move(v)
    Loop->>A: read and reset accumulated deltas
```

## Typed contract

A detector definition lists its outputs and the type each emits; a **signal** names one of them, so a misspelled output or a wrong value type does not compile. An **input source** groups the signals that run under one claim and is what a schema excludes. A mapping's target is a selector over the app state, so the compiler compares the signal type with the action's parameter.

```ts
type DetectorDefinition<O> = {
    id: string;
    physical: string; // the physical source it listens on; two definitions must not share one
    // per output: the claim it runs under (default: the output name)
    outputs: { [K in keyof O]: { claim?: string } };
    create(host: DetectorHost): Detector;
};
function detectorDefinition<O>(id: string, physical: string, outputs: ..., create: ...): DetectorDefinition<O>;

// One typed output of a detector; a schema maps it to an action
type Signal<T> = {
    id: string;           // detector id + output
    detector: DetectorDefinition;
    output: string;       // the detector output it reads
};
function signal<O, K extends keyof O>(detector: DetectorDefinition<O>, output: K): Signal<O[K]>;

// What an app excludes: signals that run under one claim, such as the start, delta and end of a drag.
// `input.left.drag` is an input source of three signals; `input.left.tap` is a signal that is one itself.
// The claim is not a property; the engine reads it with claimOf().
type InputSource<S> = S & { kind: 'source' };
function source<S extends Record<string, Signal<unknown>>>(signals: S): InputSource<S>;
function source<T>(single: Signal<T>): InputSource<Signal<T>>;

interface SchemaBuilder<S> {
    map<T>(sig: Signal<T>, target: (state: S) => (value: T) => void): this;
    map<T, U>(sig: Signal<T>, target: (state: S) => (value: U) => void, transform: (v: T) => U): this;
    exclusiveGroup(name: string, members: InputSource[]): this; // input.left.drag, never input.left.drag.start
    build(): SchemaDefinition<S>;
}
```

`Point` is the engine's `Vec2`. Actions are declared as arrow properties (not methods) so parameter types are checked strictly and `this` stays bound.

### Source catalog

The catalog is small and explicit; apps import `input` and never write ids. Each row is an input source or a signal of one; for example `input.pointer.left.drag` is an input source whose signals are `start`, `delta` and `end`.

| Source / signal | Value | Detector |
|---|---|---|
| `pointer.left / right / middle` `.tap`, `.longTap` | `Point` | `PointerGesture(button)` |
| `pointer.*` `.tapConfirmed` | `Point`; a tap that no second tap followed within the double tap window (300 ms), so it comes late | same |
| `pointer.*` `.doubleTap` | `Point` (the second tap); two taps within the window and 30 px, after the `tap` of the second | same |
| `pointer.*` `.held` | `Point` (press start); fires once when the hold time elapses on an unmoved press, before the outcome is decided | same |
| `pointer.*` `.drag.start`, `.drag.end`, `.longDrag.start`, `.longDrag.end` | `Point` | same |
| `pointer.*` `.drag.delta`, `.longDrag.delta` | `Point` (cur minus prev) | same |
| `pointer.*` `.drag.move`, `.longDrag.move` | `DragStep` (start, prev, cur) | same |
| `touch.finger.*` | same shape as a pointer button | `TouchGesture` |
| `touch.pinch.start / move / end` | `PinchStep` | `Pinch` |
| `pointer.stroke.capture`, `touch.stroke.capture` | `boolean` (capture mode on or off) | `Stroke(source, toggle key)` |
| `pointer.stroke.draw.move / .end`, `touch.stroke.draw.move / .end` | `Float32Array`, interleaved `x, y` in -1 to 1 of the container, y up | same |
| `wheel.delta` / `wheel.scroll` | `number` in pixels / `{ delta, at }` | `Wheel` |
| `hover.enter` / `.at` / `.leave` | `Point` relative to the container / `Point` / `void` | `Hover` |
| `keys.axis2d(keys)` / `keys.axis1d(keys)` | `Point` (at most unit length) / `number` in -1 to 1 | `KeyAxis` |
| `keys.hold(key)` | `boolean` | `KeyHold` |
| `gamepad.leftStick / rightStick` | `Point` (up is positive y, dead zone applied) | `Gamepad` |
| `gamepad.buttonA / B / X / Y` | `boolean` | `Gamepad` |

## Key rules

| Concern | Rule |
|---|---|
| Type safety | `map` fails to compile when the action parameter does not accept the signal value; a `transform` is the only way across types |
| Ownership | static definitions (signals, input sources, schemas) are shared; detectors, listeners, held and active state live in one `InputSystem` |
| Detector identity | deduplicated by definition object; two definitions that listen on the same physical source (same device and button) fail `build` |
| Listeners | one per browser event type, installed by `RawInput`; detectors never add their own |
| Gesture outcomes | one outcome per press; a drag never yields a tap, a long press never yields a tap, an `end` only follows a started gesture |
| Exclusive group | members are input sources (`input.left.drag`, `input.left.tap`); a signal such as `input.left.drag.start` is not one and does not compile; at least two, each with a mapped signal in that schema, no duplicates; sources of one press already exclude each other, so grouping them has no effect |
| Conflict policy | first activation holds the group until it ends; a simultaneous decision goes to the member listed first; a denied press is voided |
| Mappings | a signal maps to one action per schema; an action may have many signals |
| Schema names | unique per system; the initial schema must be registered |
| Schema switch | in-progress gestures are cancelled, held outputs emit their neutral value (the detector does it on `cancel`), pending values are dropped; detectors and listeners are not recreated |
| Physical state across a switch | not carried over: a key held through a switch must be pressed again, and nothing is replayed to the new schema |
| Continuous and discrete | outcomes call the action immediately; the game accumulates and resets its own deltas; held sources call on change only |
| Lost input | blur, `pointercancel` and `lostpointercapture` cancel gestures and release keys |
| Default prevention | context menu is suppressed only while a right-button detector exists; `touch-action: none` only while a touch detector exists |
| Build checks | `build` fails for no schema, a repeated schema name, an unknown initial schema, two definitions with one id or one physical source, a mapped output or a group claim the detector does not have; nothing stays attached when it fails |
| Keys | a key detector holds its claim from the first key down to the last key up; keys pressed while a group holds the claim do nothing |
| Enabled | `enabled = false` cancels everything, lets go of held values and drops browser events without preventing their defaults |
| Dispose | detectors let go silently: no action is called while the system is torn down |

## File map

| File | Role |
|---|---|
| `client/web/src/engine/input/index.ts` | Public barrel; it hides the claim internals. |
| `client/web/src/engine/input/types.ts` | `Point`, `PointPair`, `DragStep`, `PinchStep`. |
| `client/web/src/engine/input/source.ts` | `Signal<T>`, `signal()`, `InputSource`, `source()`, the claim behind them. |
| `client/web/src/engine/input/catalog.ts` | The `input` source catalog and the shared detector definitions behind it. |
| `client/web/src/engine/input/schema.ts` | `schema(name)` builder: typed `map`, `exclusiveGroup`, build-time validation. |
| `client/web/src/engine/input/claim.ts` | `Claim` and the exclusive group runtime (first activation wins). |
| `client/web/src/engine/input/input-system.ts` | `inputSystem(state)` builder and the `InputSystem` runtime: `use`, `update`, `states`, `dispose`, switching and auto-switching (`autoSwitch`, `onSwitch`, `initial` options). |
| `client/web/src/engine/input/raw-input.ts` | Central browser subscriptions, pointer capture, blur and cancel handling. |
| `client/web/src/engine/input/detector.ts` | Detector contract, `detectorDefinition`, and the `DetectorBase` class the detectors extend. |
| `client/web/src/engine/input/detectors/constants.ts` | Defaults of the detectors: press hold time and move threshold, wheel units, stroke length, gamepad dead zone. |
| `client/web/src/engine/input/detectors/press-recognizer.ts` | Device-free press logic (threshold, hold time, four outcomes, claims) and the `PressOutputs` shared by the mouse and touch press detectors. |
| `client/web/src/engine/input/detectors/pointer-gesture.ts` | Mouse and pen button adapter of the press recognizer. |
| `client/web/src/engine/input/detectors/touch-gesture.ts` | One-finger adapter of the press recognizer. |
| `client/web/src/engine/input/detectors/pinch.ts` | Two-finger pinch. |
| `client/web/src/engine/input/detectors/stroke.ts` | Stroke capture with a toggle key. |
| `client/web/src/engine/input/detectors/key-input.ts` | Shared base of the key detectors: held keys, typing guard, blur and cancel. |
| `client/web/src/engine/input/detectors/key-axis.ts` | Keys as a 1D or 2D axis. |
| `client/web/src/engine/input/detectors/key-hold.ts` | One key as a held button. |
| `client/web/src/engine/input/detectors/wheel.ts` | Wheel scroll with pointer position. |
| `client/web/src/engine/input/detectors/hover.ts` | Hover position and leave. |
| `client/web/src/engine/input/detectors/gamepad.ts` | Polled sticks and buttons with dead zone. |
| `client/web/src/engine/input/test-dom.ts` | Test helpers: event dispatchers and `record`. |
| `client/web/src/game/input-state.ts` | The game's state with its action properties. |
| `client/web/src/game/input-schemas.ts` | The game's schemas. |
| `client/web/src/experiments/input-control/index.ts` | Experiment that logs every source, for trying them by hand. |

<details data-agent="implementation">
<summary>Why a selector target instead of global Action descriptors</summary>

An `Action<T>` descriptor would have to be implemented again per game state, which adds a lookup that carries no information. The selector `(state) => state.actions.cameraRotate` names the real function, and its parameter type is the only type the check needs. Global descriptors would also invite sharing action state between systems.

Method-style actions (`cameraRotate(d: Point) {}`) are compared bivariantly by TypeScript and would let a `Vec2` source map to a `number` action; arrow properties are checked strictly. A `// @ts-expect-error` test pins this.

</details>

<details data-agent="implementation">
<summary>Auto-switch and shared detectors</summary>

Because detectors are shared, "this raw was used" is no longer tied to one schema. A detector reports the start of an interaction to the system; the system looks at the active schema first and only when it does not map that detector looks for another schema that does. A detector mapped by both schemas never switches, so desktop-running and desktop-climbing switch only through `use`. A switch that happens at the start of an interaction delivers that interaction to the new schema.

</details>

<details data-agent="implementation">
<summary>Press ordering and claims</summary>

A `Claim` can be a member of several groups; `tryClaim()` is granted when the claim already holds or when none of its groups is taken, and then takes all of them or none. A claim in no group is always granted. `Stroke` claims at pointer down, not at the move threshold, so with capture mode on it always beats a press drag that is decided on the first move. A touch press that has not claimed is voided when a second finger appears; one that did claim keeps its drag and the pinch is denied by the same group.

</details>

<details data-agent="test">
<summary>Coverage map</summary>

| # | Case | Kind |
|--:|---|---|
| 1 | Tap emits tap and no drag; drag emits its lifecycle and no tap | callback |
| 2 | Long press emits longTap and no tap; longDrag emits its lifecycle | callback |
| 3 | `pointercancel` and blur end a started gesture and release its claim; no `end` without a `start` | state |
| 4 | Several mappings on one pointer button, across several schemas, create one detector and one listener per event type | state |
| 5 | Two definitions on one physical source fail `build` | block |
| 6 | Two `InputSystem` instances share no held, pointer or gesture state | state |
| 7 | `Point` signal to `number` action does not compile without a transform (`ts-expect-error`); `number` wheel to scalar action compiles | type |
| 8 | Invalid groups fail at build: unmapped member, duplicate, single member | block |
| 9 | Group conflict: first activation wins, listed order breaks a simultaneous tie, independent of `map` order | state |
| 10 | Middle tap fires while an excluded right drag runs | callback |
| 11 | `use` cancels detectors (held outputs emit their neutral value), cancels gestures, drops pending values, keeps detectors and listeners | state |
| 12 | `autoSwitch` only while the active schema is idle; shared detector never switches | state |
| 13 | Key held through a switch needs a new press; nothing replayed | state |
| 14 | Gamepad dead zone and normalization; a held stick stays silent after a cancel until it is neutral | callback |
| 15 | Game schemas: tap and drag move the cursor, WASD excludes a left drag, right drag rotates, wheel zooms, a finger on an idle desktop switches to touch | callback |

</details>
