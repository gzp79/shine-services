import { StrokeLineOverlay } from '../../engine/compositor/stroke-line-overlay';
import { input } from '../../engine/input/catalog';
import { DetectorConst } from '../../engine/input/detectors/constants';
import { type InputSystem, inputSystem } from '../../engine/input/input-system';
import { type SchemaBuilder, schema } from '../../engine/input/schema';
import type { SceneContext } from '../../engine/scene';
import { Experiment } from '../experiment';

type EventLogEntry = {
    timestamp: number;
    eventName: string;
    data: string;
};

// Short text of whatever a source emits
function format(value: unknown): string {
    if (value === undefined) return '';
    if (typeof value === 'number') return Number.isInteger(value) ? String(value) : value.toFixed(2);
    if (value instanceof Float32Array) return `${value.length / 2} pts`;
    if (Array.isArray(value)) return value.map(format).join(' / ');
    if (typeof value === 'object' && value !== null) {
        const record = value as Record<string, unknown>;
        if (typeof record.x === 'number' && typeof record.y === 'number') {
            return `(${Math.round(record.x)}, ${Math.round(record.y)})`;
        }
        return Object.entries(record)
            .map(([key, v]) => `${key}:${format(v)}`)
            .join(' ');
    }
    return String(value);
}

// The app state of the experiment: every source of the input system is logged, so it can be tried by hand.
class Probe {
    readonly entries: EventLogEntry[] = [];
    readonly last: Record<string, string> = {};
    // The stroke being drawn
    stroke: Float32Array | null = null;

    constructor(private readonly onEntry: () => void) {}

    // The action of one source; it takes the value of any source
    log = (name: string) => (value: unknown) => {
        const data = format(value);
        this.last[name] = data;
        if (name.endsWith('.move') || name.endsWith('.delta') || name.endsWith('.at')) {
            // Continuous sources would flood the log; the panel shows their last value
            if (name.endsWith('.move') && name.includes('stroke')) this.stroke = value as Float32Array;
            return;
        }
        if (name.endsWith('.draw.end') || name.endsWith('capture')) this.stroke = null;
        this.add(name, data);
    };

    add(eventName: string, data: string): void {
        this.entries.unshift({ timestamp: performance.now(), eventName, data });
        if (this.entries.length > 12) this.entries.pop();
        this.onEntry();
    }
}

type Press = typeof input.pointer.left;

function mapPress(builder: SchemaBuilder<Probe>, name: string, press: Press): SchemaBuilder<Probe> {
    return builder
        .map(press.held, (s) => s.log(`${name}.held`))
        .map(press.tap, (s) => s.log(`${name}.tap`))
        .map(press.tapConfirmed, (s) => s.log(`${name}.tapConfirmed`))
        .map(press.doubleTap, (s) => s.log(`${name}.doubleTap`))
        .map(press.longTap, (s) => s.log(`${name}.longTap`))
        .map(press.drag.start, (s) => s.log(`${name}.drag.start`))
        .map(press.drag.move, (s) => s.log(`${name}.drag.move`))
        .map(press.drag.delta, (s) => s.log(`${name}.drag.delta`))
        .map(press.drag.end, (s) => s.log(`${name}.drag.end`))
        .map(press.longDrag.start, (s) => s.log(`${name}.longDrag.start`))
        .map(press.longDrag.move, (s) => s.log(`${name}.longDrag.move`))
        .map(press.longDrag.delta, (s) => s.log(`${name}.longDrag.delta`))
        .map(press.longDrag.end, (s) => s.log(`${name}.longDrag.end`));
}

const wasd = input.keys.axis2d({ up: 'w', down: 's', left: 'a', right: 'd' });

const desktop = (() => {
    const left = input.pointer.left;
    const builder = schema<Probe>('desktop')
        .map(wasd, (s) => s.log('wasd'))
        .map(input.keys.hold('Shift'), (s) => s.log('shift'))
        .map(input.keys.axis1d({ negative: 'q', positive: 'e' }), (s) => s.log('q/e'))
        .map(input.keys.axis1d({ negative: 'r', positive: 'f' }), (s) => s.log('r/f'))
        .map(input.wheel.delta, (s) => s.log('wheel.delta'))
        .map(input.wheel.scroll, (s) => s.log('wheel.scroll'))
        .map(input.hover.enter, (s) => s.log('hover.enter'))
        .map(input.hover.at, (s) => s.log('hover.at'))
        .map(input.hover.leave, (s) => s.log('hover.leave'))
        .map(input.pointer.stroke.capture, (s) => s.log('stroke.capture'))
        .map(input.pointer.stroke.draw.move, (s) => s.log('stroke.draw.move'))
        .map(input.pointer.stroke.draw.end, (s) => s.log('stroke.draw.end'))
        .map(input.gamepad.leftStick, (s) => s.log('pad.leftStick'))
        .map(input.gamepad.rightStick, (s) => s.log('pad.rightStick'))
        .map(input.gamepad.buttonA, (s) => s.log('pad.A'))
        .map(input.gamepad.buttonB, (s) => s.log('pad.B'))
        .map(input.gamepad.buttonX, (s) => s.log('pad.X'))
        .map(input.gamepad.buttonY, (s) => s.log('pad.Y'));
    mapPress(builder, 'left', left);
    mapPress(builder, 'middle', input.pointer.middle);
    mapPress(builder, 'right', input.pointer.right);
    return builder
        .exclusiveGroup('stroke', [input.pointer.stroke.draw, left.tap, left.tapConfirmed, left.doubleTap, left.longTap, left.drag, left.longDrag])
        .exclusiveGroup('hover', [left.longDrag, input.hover.at])
        .build();
})();

const touch = (() => {
    const finger = input.touch.finger;
    const builder = schema<Probe>('touch')
        .map(input.touch.pinch.start, (s) => s.log('pinch.start'))
        .map(input.touch.pinch.move, (s) => s.log('pinch.move'))
        .map(input.touch.pinch.end, (s) => s.log('pinch.end'))
        .map(input.touch.stroke.capture, (s) => s.log('stroke.capture'))
        .map(input.touch.stroke.draw.move, (s) => s.log('stroke.draw.move'))
        .map(input.touch.stroke.draw.end, (s) => s.log('stroke.draw.end'));
    mapPress(builder, 'finger', finger);
    return builder
        .exclusiveGroup('touch', [
            input.touch.stroke.draw,
            input.touch.pinch,
            finger.tap,
            finger.tapConfirmed,
            finger.doubleTap,
            finger.longTap,
            finger.drag,
            finger.longDrag
        ])
        .build();
})();

export class InputControl extends Experiment {
    private readonly system: InputSystem<Probe>;
    private readonly probe: Probe;
    private readonly strokeLine: StrokeLineOverlay;
    private readonly logDiv: HTMLDivElement;

    constructor(context: SceneContext) {
        super(context, { title: 'Input Control', addOrbitCamera: false });
        const { container } = context;

        this.logDiv = document.createElement('div');
        this.logDiv.style.cssText = `
            position: absolute; top: 48px; left: 10px;
            background: rgba(0,0,0,0.8); color: #00ff00;
            font-family: monospace; font-size: 11px;
            padding: 8px; border-radius: 4px;
            pointer-events: none; line-height: 1.3;
        `;
        container.appendChild(this.logDiv);

        this.probe = new Probe(() => this.renderLog());
        this.system = inputSystem(this.probe)
            .schema(desktop)
            .schema(touch)
            .build(container, {
                onSwitch: (name) => {
                    this.probe.stroke = null;
                    this.probe.add('schemaChanged', name);
                }
            });

        this.strokeLine = new StrokeLineOverlay(DetectorConst.STROKE_MAX_POINTS, 0x00ff00);
        this.renderContext.addOverlay(this.strokeLine);
    }

    setInputEnabled(enabled: boolean): void {
        this.system.enabled = enabled;
    }

    private renderLog() {
        this.logDiv.innerHTML = this.probe.entries
            .map((entry) => {
                const time = (entry.timestamp / 1000).toFixed(2);
                let color = '#00ff00';
                if (entry.eventName.includes('schema')) color = '#ff00ff';
                else if (entry.eventName.includes('pinch')) color = '#ff8c00';
                else if (entry.eventName.includes('stroke')) color = '#00bfff';
                else if (entry.eventName.includes('longDrag') || entry.eventName.includes('longTap')) color = '#ff4500';
                else if (entry.eventName.includes('pad')) color = '#ffff00';
                return `<div style="color:${color}">[${time}s] ${entry.eventName} ${entry.data}</div>`;
            })
            .join('');
    }

    protected onUpdate(deltaTime: number) {
        this.system.update(deltaTime);
        this.debugPanel.setValues('Schema', { active: this.system.active.toUpperCase(), ...this.system.states() });
        this.debugPanel.setValues('Last', this.probe.last);

        const stroke = this.probe.stroke;
        if (stroke && stroke.length >= 2) {
            this.strokeLine.update(stroke, stroke.length / 2);
        } else {
            this.strokeLine.clear();
        }
    }

    dispose() {
        this.system.dispose();
        this.strokeLine.dispose();
        this.logDiv.remove();
        super.dispose();
    }
}
