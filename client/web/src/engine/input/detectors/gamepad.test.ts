import { describe, expect, it } from 'vitest';
import type { DetectorHost } from '../detector';
import { DetectorConst } from './constants';
import { gamepad } from './gamepad';

type Pad = { axes: number[]; buttons: boolean[] };

function setup(pad: Pad | null = { axes: [0, 0, 0, 0], buttons: [false, false, false, false] }) {
    const state = { pad };
    const read = () =>
        state.pad
            ? ([
                  {
                      connected: true,
                      mapping: 'standard',
                      axes: state.pad.axes,
                      buttons: state.pad.buttons.map((pressed) => ({ pressed }))
                  }
              ] as unknown as Gamepad[])
            : [];
    const detector = gamepad({ read }).create({} as DetectorHost);
    const log: string[] = [];
    for (const name of ['leftStick', 'rightStick', 'buttonA', 'buttonB']) {
        detector.on(name, (v) => log.push(`${name}:${JSON.stringify(v)}`));
    }
    return { state, detector, log };
}

describe('Gamepad', () => {
    it('emits only on change, with up as positive y', () => {
        const { state, detector, log } = setup();
        detector.poll!(0.016);
        expect(log).toEqual([]);

        state.pad!.axes = [0, -1, 0, 0];
        detector.poll!(0.016);
        detector.poll!(0.016);

        expect(log).toEqual(['leftStick:{"x":0,"y":1}']);
    });

    it('applies the dead zone and rescales above it', () => {
        const { state, detector, log } = setup();
        state.pad!.axes = [DetectorConst.GAMEPAD_DEAD_ZONE / 2, 0, 0, 0];
        detector.poll!(0.016);
        expect(log).toEqual([]);

        state.pad!.axes = [1, 0, 0, 0];
        detector.poll!(0.016);
        expect(log).toEqual(['leftStick:{"x":1,"y":0}']);
    });

    it('reports buttons and returns to rest when the pad goes away', () => {
        const { state, detector, log } = setup();
        state.pad!.buttons[0] = true;
        detector.poll!(0.016);
        state.pad = null;
        detector.poll!(0.016);

        expect(log).toEqual(['buttonA:true', 'buttonA:false']);
        expect(detector.isActive()).toBe(false);
    });

    it('cancel emits nothing while idle', () => {
        const { detector, log } = setup();
        detector.poll!(0.016);

        detector.cancel();

        expect(log).toEqual([]);
    });

    it('cancel rests held outputs and keeps them silent until neutral', () => {
        const { state, detector, log } = setup();
        state.pad!.buttons[1] = true;
        state.pad!.axes = [0, 0, 1, 0];
        detector.poll!(0.016);
        log.length = 0;

        detector.cancel();
        expect(log.sort()).toEqual(['buttonB:false', 'rightStick:{"x":0,"y":0}']);
        log.length = 0;

        detector.poll!(0.016);
        expect(log).toEqual([]);

        state.pad!.buttons[1] = false;
        state.pad!.axes = [0, 0, 0, 0];
        detector.poll!(0.016);
        state.pad!.buttons[1] = true;
        detector.poll!(0.016);

        expect(log).toEqual(['buttonB:true']);
    });
});
