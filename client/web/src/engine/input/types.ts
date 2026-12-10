export type Point = { x: number; y: number };
export type PointPair = [Point, Point];

// One step of a two-finger gesture: where it started, where it was and where it is.
export type PinchStep = {
    start: PointPair;
    prev: PointPair;
    cur: PointPair;
};
