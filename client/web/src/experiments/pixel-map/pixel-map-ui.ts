import type { ConnectionState } from '../../engine/net/stream-hub';
import { PALETTE_SIZE, paletteRgba } from './pixel-map-layout';

export function statusText(
    connection: ConnectionState,
    stream: 'waiting' | 'live' | 'desynced',
    // Time until the next connect attempt, when the hub knows it
    retryInMs: number | null = null
): string {
    if (connection === 'closed') return 'Disconnected';
    if (connection === 'replaced') return 'Opened in another tab, reload to take over';
    if (connection === 'reconnecting') {
        return retryInMs !== null && retryInMs > 0
            ? `Reconnecting in ${Math.ceil(retryInMs / 1000)} s`
            : 'Reconnecting…';
    }
    if (stream === 'desynced') return 'Stream unavailable, retrying';
    if (connection === 'connecting' || stream === 'waiting') return 'Connecting…';
    return 'Live';
}

// The palette swatches over the canvas; their pointer events do not reach the scene.
export class PixelMapUi {
    private readonly root: HTMLDivElement;
    private readonly swatches: HTMLButtonElement[] = [];
    private selected = 1;

    constructor(host: HTMLElement) {
        this.root = document.createElement('div');
        this.root.style.cssText = 'position:absolute;left:42px;top:10px;font:13px sans-serif;pointer-events:none;';
        // The host also hosts the scene input: what happens on the controls is not for the scene.
        for (const type of ['pointerdown', 'pointermove', 'pointerup', 'pointercancel', 'wheel', 'contextmenu']) {
            this.root.addEventListener(type, (ev) => ev.stopPropagation());
        }

        const palette = document.createElement('div');
        palette.style.cssText =
            'display:grid;grid-template-columns:repeat(8,22px);gap:6px;padding:10px;width:max-content;pointer-events:auto;' +
            'background:#3b4060;border-radius:12px;box-shadow:0 2px 10px #0006;';
        for (let index = 0; index < PALETTE_SIZE; index++) {
            const swatch = document.createElement('button');
            const [r, g, b] = paletteRgba(index);
            swatch.style.cssText = `width:22px;height:22px;border:0;outline-offset:2px;border-radius:6px;background:rgb(${r},${g},${b});cursor:pointer;box-shadow:inset 0 0 0 1px #0003;`;
            swatch.title = index === 0 ? 'Erase' : `Color ${index}`;
            swatch.addEventListener('click', () => this.select(index));
            palette.append(swatch);
            this.swatches.push(swatch);
        }
        this.root.append(palette);

        host.append(this.root);
        this.select(this.selected);
    }

    get selectedColor(): number {
        return this.selected;
    }

    dispose(): void {
        this.root.remove();
    }

    private select(index: number): void {
        this.selected = index;
        this.swatches.forEach((swatch, i) => {
            swatch.style.outline = i === index ? '2px solid #fff' : 'none';
        });
    }
}
