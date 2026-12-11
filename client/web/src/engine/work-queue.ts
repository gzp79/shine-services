// A FIFO of small jobs worked off in time slices, so a burst of work (thousands of network sends) never
// blocks the frame: between two slices the browser handles incoming messages, input and rendering.
export class WorkQueue {
    private jobs: (() => void)[] = [];
    private head = 0;

    get length(): number {
        return this.jobs.length - this.head;
    }

    enqueue(job: () => void): void {
        this.jobs.push(job);
    }

    // Runs jobs in order until the queue is empty, `budgetMs` has elapsed or `maxJobs` ran; returns how many ran.
    drain(budgetMs: number, maxJobs = Number.POSITIVE_INFINITY): number {
        const end = performance.now() + budgetMs;
        let ran = 0;
        while (ran < maxJobs) {
            const job = this.jobs[this.head];
            if (!job) break;
            this.head++;
            ran++;
            job();
            if (performance.now() >= end) break;
        }
        this.compact();
        return ran;
    }

    clear(): void {
        this.jobs = [];
        this.head = 0;
    }

    private compact(): void {
        if (this.head === this.jobs.length) {
            this.clear();
        } else if (this.head > 1024 && this.head * 2 > this.jobs.length) {
            this.jobs = this.jobs.slice(this.head);
            this.head = 0;
        }
    }
}
