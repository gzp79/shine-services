import { PixelMapStream } from '#wasm';
import { type IOrthoCamera, OrthoCamera } from '../../engine/camera/ortho-camera';
import { OrthoCameraInput } from '../../engine/camera/ortho-camera-input';
import { OrthoCameraSystem } from '../../engine/camera/ortho-camera-system';
import { type InputSystem, inputSystem } from '../../engine/input/input-system';
import type { Point } from '../../engine/input/types';
import { RateCounter } from '../../engine/net/rate-counter';
import { RoundTripMeter } from '../../engine/net/round-trip-meter';
import type { ConnectionState, StreamHub, StreamSubscription } from '../../engine/net/stream-hub';
import type { SceneContext } from '../../engine/scene';
import { WorkQueue } from '../../engine/work-queue';
import { Experiment } from '../experiment';
import { PixelMapInput, pixelMapSchema } from './pixel-map-input';
import { cellAtPoint } from './pixel-map-layout';
import { PixelMapUi, statusText } from './pixel-map-ui';
import { PixelMapView } from './pixel-map-view';

const SEND_BUDGET_MS = 4;
const NACK_REASONS = ['notSubscribed', 'invalid', 'failed', 'busy', 'other'] as const;
type NackReason = (typeof NACK_REASONS)[number];

const DEFAULT_STREAM_ID = 'pixel-map:pixel-demo';

// A shared pixel map: click a cell to paint it. The map is a command stream of the builder service;
// the replay and pending paints live in the wasm PixelMapStream. The host owns the shared socket;
// this scene owns only its subscription between init() and dispose().
export class PixelMapExperiment extends Experiment {
    private stream: PixelMapStream | null = null;
    private view: PixelMapView | null = null;
    private readonly hub: StreamHub;
    private readonly ui: PixelMapUi;
    private readonly subscription: StreamSubscription;
    private readonly inputSystem: InputSystem<PixelMapInput>;
    private readonly cameraInput = new OrthoCameraInput();
    private readonly ortho: IOrthoCamera;
    private readonly orthoSystem: OrthoCameraSystem;
    private visibleColors: Uint8Array | null = null;
    private visibleRevision = -1;
    private connectionState: ConnectionState = 'connecting';
    private resubscribeTimer: ReturnType<typeof setTimeout> | null = null;
    private time = 0;
    private readonly status = { state: '', version: 0, pending: 0, queued: 0, dropped: 0 };
    private readonly sendQueue = new WorkQueue();
    private readonly sentRate = new RateCounter();
    private readonly receivedRate = new RateCounter();
    private readonly roundTrip = new RoundTripMeter();
    private readonly rates = { sent: 0, sentMax: 0, received: 0, receivedMax: 0, rtt: 0, rttMax: 0, lost: 0 };
    private readonly warnings = { rateLimit: 0 };
    private readonly nacks: Record<NackReason, number> = {
        notSubscribed: 0,
        invalid: 0,
        failed: 0,
        busy: 0,
        other: 0
    };

    constructor(context: SceneContext) {
        super(context, { title: 'Pixel Map' });
        if (!context.streamHub) throw new Error('Pixel Map requires a streamHub in the scene config.');
        this.hub = context.streamHub;

        const ortho = new OrthoCamera(context.container);
        this.ortho = ortho;
        this.orthoSystem = new OrthoCameraSystem(ortho, this.cameraInput);

        this.ui = new PixelMapUi(context.container);
        this.addDebugControls();
        this.subscription = this.hub.createSubscription(DEFAULT_STREAM_ID, (userId) => {
            const stream = new PixelMapStream(DEFAULT_STREAM_ID, userId);
            this.stream = stream;
            this.view = new PixelMapView(this.scene, stream.width(), stream.height());
            this.cameraInput.requestFit(stream.width(), stream.height());
            return {
                connected: () => {
                    this.connectionState = 'syncing';
                },
                disconnected: () => {
                    this.clearResubscribeTimer();
                    this.sendQueue.clear();
                    this.connectionState = 'reconnecting';
                },
                warning: (reason) => this.onWarning(reason),
                frame: (frame) => this.onStreamFrame(stream, frame)
            };
        });

        this.inputSystem = inputSystem(new PixelMapInput(this.cameraInput, (pos) => this.paintAtScreen(pos)))
            .schema(pixelMapSchema)
            .build(context.container);
    }

    override setInputEnabled(enabled: boolean): void {
        super.setInputEnabled(enabled);
        this.inputSystem.enabled = enabled;
    }

    init(): void {
        this.context.runtime.spawn(this.subscription.subscribe());
    }

    override frame(dt: number): void {
        this.orthoSystem.update(dt);
        this.onUpdate(dt);
        this.renderContext.render(this.ortho.camera, dt);
    }

    protected override onUpdate(dt: number): void {
        this.time += dt;
        if (!this.stream || !this.view) return;
        const live = this.connectionState === 'live' && this.stream.status() === 'live';
        this.view.update(this.stream, !live, this.time, dt);
        this.status.state = statusText(this.connectionState, this.stream.status(), this.hub.reconnectInMs ?? null);
        this.status.version = this.stream.version();
        this.status.pending = this.stream.pending_count();
        this.sendQueue.drain(SEND_BUDGET_MS);
        this.rates.sent = this.sentRate.rate();
        this.rates.sentMax = this.sentRate.max();
        this.rates.received = this.receivedRate.rate();
        this.rates.receivedMax = this.receivedRate.max();
        this.rates.rtt = Math.round(this.roundTrip.current());
        this.rates.rttMax = Math.round(this.roundTrip.max());
        this.rates.lost = this.roundTrip.lost();
        this.status.queued = this.sendQueue.length;
        this.status.dropped = this.stream.dropped_count();
    }

    override dispose(): void {
        this.inputSystem.dispose();
        this.sendQueue.clear();
        this.roundTrip.clear();
        this.orthoSystem.dispose();
        this.clearResubscribeTimer();
        this.subscription.unsubscribe();
        this.view?.dispose();
        this.ui.dispose();
        this.stream?.free();
        super.dispose();
    }

    private onStreamFrame(stream: PixelMapStream, frame: unknown): void {
        this.receivedRate.record();
        this.recordReturned(frame);
        this.recordNack(frame);
        // A sync drops the pending paints: the ones not sent yet must not go out either.
        if (typeof frame === 'object' && frame !== null && 'type' in frame && frame.type === 'streamSync') {
            this.sendQueue.clear();
        }
        for (const reply of stream.handle_message(JSON.stringify(frame))) this.sendFrame(reply);
        const status = stream.status();
        this.connectionState = status === 'live' ? 'live' : 'syncing';
        if (status === 'desynced' && this.resubscribeTimer === null) {
            this.resubscribeTimer = setTimeout(() => {
                this.resubscribeTimer = null;
                if (stream.status() === 'desynced') void this.subscription.subscribe();
            }, 5000);
        }
    }

    // The server is about to close the socket for sending too much.
    private onWarning(reason: string): void {
        if (reason === 'rateLimit') this.warnings.rateLimit++;
        console.warn(`Pixel map: server warning '${reason}'`);
    }

    // Counts the server's refusals of commands by reason and logs each of them.
    // Commands of this user come back in `streamCommands` or `streamSync`; a refused one in `streamNack`.
    private recordReturned(frame: unknown): void {
        if (typeof frame !== 'object' || frame === null) return;
        if ('commandId' in frame && typeof frame.commandId === 'string') this.roundTrip.returned(frame.commandId);
        if (!('commands' in frame) || !Array.isArray(frame.commands)) return;
        for (const command of frame.commands as unknown[]) {
            if (typeof command === 'object' && command !== null && 'commandId' in command) {
                this.roundTrip.returned(String(command.commandId));
            }
        }
    }

    private recordNack(frame: unknown): void {
        if (typeof frame !== 'object' || frame === null || !('type' in frame) || frame.type !== 'streamNack') return;
        const reason = 'reason' in frame && typeof frame.reason === 'string' ? frame.reason : 'other';
        const known = (NACK_REASONS as readonly string[]).includes(reason) ? (reason as NackReason) : 'other';
        this.nacks[known]++;
        const commandId = 'commandId' in frame ? String(frame.commandId) : '?';
        console.warn(`Pixel map: command '${commandId}' refused (${reason})`);
    }

    private sendFrame(text: string): boolean {
        const frame: unknown = JSON.parse(text);
        if (typeof frame !== 'object' || frame === null || !('type' in frame)) {
            throw new Error('Invalid pixel-map client frame');
        }
        if (frame.type === 'streamSubscribe') {
            void this.subscription.subscribe();
            return this.hub.isConnected;
        }
        if (
            frame.type === 'streamCommand' &&
            'commandId' in frame &&
            typeof frame.commandId === 'string' &&
            'command' in frame &&
            typeof frame.command === 'string'
        ) {
            const sent = this.subscription.sendCommand(frame.commandId, frame.command);
            if (sent) {
                this.sentRate.record();
                this.roundTrip.sent(frame.commandId);
            }
            return sent;
        }
        throw new Error('Unsupported pixel-map client frame');
    }

    private clearResubscribeTimer(): void {
        if (this.resubscribeTimer !== null) clearTimeout(this.resubscribeTimer);
        this.resubscribeTimer = null;
    }

    // Paints the cell under the pointer unless it already shows the selected color.
    private paintAtScreen(pos: Point): void {
        const stream = this.stream;
        if (!stream) return;
        const world = this.ortho.screenToWorld(pos);
        const cell = cellAtPoint(world.x, world.y, stream.width(), stream.height());
        if (!cell) return;
        this.paint(cell.x, cell.y, this.ui.selectedColor);
    }

    private visibleColorAt(stream: PixelMapStream, x: number, y: number): number {
        const revision = stream.revision();
        if (!this.visibleColors || revision !== this.visibleRevision) {
            this.visibleColors = stream.colors();
            this.visibleRevision = revision;
        }
        return this.visibleColors[y * stream.width() + x];
    }

    private addDebugControls(): void {
        const status = this.debugPanel.scope('Status');
        status.add(this.status, 'state').name('State').disable().listen();
        status.add(this.status, 'version').name('Version').disable().listen();
        status.add(this.status, 'pending').name('Unconfirmed').disable().listen();
        status.add(this.status, 'queued').name('Queued').disable().listen();
        status.add(this.status, 'dropped').name('Dropped by sync').disable().listen();
        const rates = this.debugPanel.scope('Rates (msg/s)');
        rates.add(this.rates, 'sent').name('Send').disable().listen();
        rates.add(this.rates, 'sentMax').name('Send max 10s').disable().listen();
        rates.add(this.rates, 'received').name('Receive').disable().listen();
        rates.add(this.rates, 'receivedMax').name('Receive max 10s').disable().listen();
        rates.add(this.rates, 'rtt').name('Round trip ms').disable().listen();
        rates.add(this.rates, 'rttMax').name('Round trip max 10s').disable().listen();
        rates.add(this.rates, 'lost').name('Lost (no answer 10s)').disable().listen();
        const nacks = this.debugPanel.scope('Nacks');
        for (const reason of NACK_REASONS) nacks.add(this.nacks, reason).name(reason).disable().listen();
        nacks.add(this.warnings, 'rateLimit').name('warning: rateLimit').disable().listen();
        const folder = this.debugPanel.scope('Stress test');
        for (const count of [10, 30, 50, 100, 1000]) {
            folder.add({ run: () => this.scatter(count) }, 'run').name(`+${count}`);
        }
        folder.add({ run: () => this.resync() }, 'run').name('Resync');
    }

    // Subscribes again, as after a connect: the server sends the state and the pending paints go out again.
    private resync(): void {
        if (this.stream) this.sendFrame(this.stream.resync());
    }

    // Paints random pixels in random colors (never the erase color), to see many commands at once.
    private scatter(count: number): void {
        const stream = this.stream;
        if (!stream) return;
        for (let i = 0; i < count; i++) {
            const x = Math.floor(Math.random() * stream.width());
            const y = Math.floor(Math.random() * stream.height());
            if (!this.paint(x, y, 1 + Math.floor(Math.random() * (stream.palette_size() - 1)))) return;
        }
    }

    // Paints the cell at once, unless it already shows the color, and queues the command for sending. `false`
    // when the stream cannot take a paint (not live).
    private paint(x: number, y: number, color: number): boolean {
        const stream = this.stream;
        if (!stream) return false;
        if (this.visibleColorAt(stream, x, y) === color) return true;
        let frame: string;
        try {
            frame = stream.paint(x, y, color, crypto.randomUUID());
        } catch {
            // Not live: the status in the debug panel already says why.
            return false;
        }
        // The cache follows the paints made here, so a burst of them does not copy the colors again and again.
        if (this.visibleColors) this.visibleColors[y * stream.width() + x] = color;
        this.visibleRevision = stream.revision();
        // A closed socket keeps the paint pending: the next sync sends it again.
        this.sendQueue.enqueue(() => void this.sendFrame(frame));
        return true;
    }
}
