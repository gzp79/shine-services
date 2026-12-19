export type Point = { x: number; y: number };
export type PointPair = [Point, Point];

export type DragStep = {
    start: Point;
    prev: Point;
    cur: Point;
};

export type PinchStep = {
    start: PointPair;
    prev: PointPair;
    cur: PointPair;
};
