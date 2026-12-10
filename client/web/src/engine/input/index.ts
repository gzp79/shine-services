// The old input layer, until the game and the experiments have moved to the new one
export * from './input-handler';
export * from './input-manager';

export { input } from './catalog';
export {
    inputSystem,
    InputSystem,
    InputSystemBuilder,
    InputSystemError,
    type InputSystemOptions
} from './input-system';
export { schema, SchemaBuilder, SchemaError, type SchemaDefinition } from './schema';
export type { InputSource, Signal } from './source';
export type { DragStep, PinchStep } from './types';
export type { StrokePoints } from './detectors/stroke';
export type { WheelScroll } from './detectors/wheel';
