// Defaults of the detectors; a detector can override them through its options.
export const DetectorConst = {
    // How long a press must be held to count as a long press
    LONG_PRESS_MS: 500,
    // How far a press may move before it is a drag instead of a tap
    MOVE_THRESHOLD_PX: 6,
    // The time after a tap in which a second tap makes a double tap
    DOUBLE_TAP_MS: 300,
    // How far the second tap of a double tap may be from the first
    DOUBLE_TAP_SLOP_PX: 30,

    // A wheel that reports lines or pages is converted to pixels
    WHEEL_LINE_PX: 16,
    WHEEL_PAGE_PX: 100,

    // A recorded stroke longer than this is dropped
    STROKE_MAX_POINTS: 1000,

    // Part of a stick's travel around the center that reads as zero
    GAMEPAD_DEAD_ZONE: 0.15
} as const;
