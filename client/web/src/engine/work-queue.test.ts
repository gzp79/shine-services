import { describe, expect, it } from 'vitest';
import { WorkQueue } from './work-queue';

describe('WorkQueue', () => {
    it('runs jobs in order and empties the queue', () => {
        const queue = new WorkQueue();
        const ran: number[] = [];
        for (let i = 0; i < 5; i++) queue.enqueue(() => ran.push(i));
        expect(queue.length).toBe(5);
        queue.drain(1000);
        expect(ran).toEqual([0, 1, 2, 3, 4]);
        expect(queue.length).toBe(0);
    });

    it('stops after the budget but always runs one job', () => {
        const queue = new WorkQueue();
        let ran = 0;
        for (let i = 0; i < 3; i++) queue.enqueue(() => ran++);
        queue.drain(-1);
        expect(ran).toBe(1);
        expect(queue.length).toBe(2);
    });

    it('lets a job clear the queue', () => {
        const queue = new WorkQueue();
        let ran = 0;
        queue.enqueue(() => queue.clear());
        queue.enqueue(() => ran++);
        queue.drain(1000);
        expect(ran).toBe(0);
        expect(queue.length).toBe(0);
    });

    it('runs at most the given number of jobs and tells how many ran', () => {
        const queue = new WorkQueue();
        let ran = 0;
        for (let i = 0; i < 5; i++) queue.enqueue(() => ran++);
        expect(queue.drain(1000, 2)).toBe(2);
        expect(queue.drain(1000, 0)).toBe(0);
        expect(ran).toBe(2);
        expect(queue.length).toBe(3);
    });
});
