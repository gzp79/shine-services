export const InputConst = {
    ROTATE_SENSITIVITY: 0.005, // radians per pixel
    ZOOM_SENSITIVITY: 0.5 // zoom speed multiplier for mouse wheel
} as const;

export const CameraConst = {
    MIN_DISTANCE: 500,
    MAX_DISTANCE: 4000,
    MIN_PITCH: 20 * (Math.PI / 180),
    MAX_PITCH: 85 * (Math.PI / 180),
    BASE_LERP: 0.5,
    LERP_DISTANCE_FACTOR: 0.1,
    ZOOM_DISTANCE_SCALE: 8, // distance-dependent zoom scale factor

    CURSOR_MOVE_SPEED: 1200, // units per second
    CURSOR_SPRINT_MULTIPLIER: 3,
    CURSOR_ROTATE_SPEED: 90 * (Math.PI / 180), // radians/second at rate=1
    CURSOR_ZOOM_SPEED: 250 // units/second at rate=1
} as const;

export const ChunkConst = {
    WORLD_SIZE: 1000,
    MAX_TRACKED_COUNT: 50,
    MAX_TRACKED_DISTANCE: 10,
    MAX_LOADED_DISTANCE: 4,
    MAX_ACTIVE_DISTANCE: 1
} as const;
