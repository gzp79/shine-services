import type { GameSystem } from '../game-system';
import type { InputState } from '../input-state';

export class ClearInputStateSystem implements GameSystem {
    readonly name = 'Clear Input State';

    constructor(private readonly input: InputState) {}

    update(_deltaTime: number): void {
        this.input.clear();
    }

    dispose(): void {}
}
