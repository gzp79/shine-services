import type { OutputMetas } from '../detector';
import type { Point } from '../types';

// What a press (a mouse button or one finger) can end as. Exactly one outcome per press.
export type PressOutputs = {
    tap: Point;
    'drag.start': Point;
    'drag.delta': Point;
    'drag.end': Point;
    longTap: Point;
    'longDrag.start': Point;
    'longDrag.delta': Point;
    'longDrag.end': Point;
};

// A drag and a long drag each run under one claim, shared by their start, delta and end.
// A tap and a long tap run under the claim of their own name.
export const pressOutputs: OutputMetas<PressOutputs> = {
    tap: {},
    'drag.start': { claim: 'drag' },
    'drag.delta': { claim: 'drag' },
    'drag.end': { claim: 'drag' },
    longTap: {},
    'longDrag.start': { claim: 'longDrag' },
    'longDrag.delta': { claim: 'longDrag' },
    'longDrag.end': { claim: 'longDrag' }
};
