// Defaults of the detectors; a detector can override them through its options.
export const DetectorConst = {
    // How long a press must be held to count as a long press
    LONG_PRESS_MS: 500,
    // How far a press may move before it is a drag instead of a tap
    MOVE_THRESHOLD_PX: 6
} as const;
