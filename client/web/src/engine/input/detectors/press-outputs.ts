import type { OutputMetas } from '../detector';
import type { DragStep, Point } from '../types';

// What a press (a mouse button or one finger) can end as. Exactly one outcome per press.
export type PressOutputs = {
    tap: Point;
    'drag.start': Point;
    'drag.move': DragStep;
    'drag.delta': Point;
    'drag.end': Point;
    longTap: Point;
    'longDrag.start': Point;
    'longDrag.move': DragStep;
    'longDrag.delta': Point;
    'longDrag.end': Point;
};

export const pressOutputs: OutputMetas<PressOutputs> = {
    tap: {},
    'drag.start': { claim: 'drag' },
    'drag.move': { claim: 'drag' },
    'drag.delta': { claim: 'drag' },
    'drag.end': { claim: 'drag' },
    longTap: {},
    'longDrag.start': { claim: 'longDrag' },
    'longDrag.move': { claim: 'longDrag' },
    'longDrag.delta': { claim: 'longDrag' },
    'longDrag.end': { claim: 'longDrag' }
};
