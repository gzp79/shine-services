// Tells listeners that something changed; they read the new value themselves. Reactive UIs hook in here.
export class ChangeEmitter {
    private readonly listeners = new Set<() => void>();

    // Returns the function that removes the listener.
    on(listener: () => void): () => void {
        this.listeners.add(listener);
        return () => this.listeners.delete(listener);
    }

    emit(): void {
        for (const listener of [...this.listeners]) listener();
    }

    clear(): void {
        this.listeners.clear();
    }
}
