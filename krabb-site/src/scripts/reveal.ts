import { onSeen } from './seen.ts';

/*
 * Plays each block's entrance once the reader reaches it. Blocks reached together, such as
 * one row of a grid, follow one another in page order instead of landing at once.
 */
let batch = 0;

onSeen(document.querySelectorAll('.reveal'), (node) => {
    if (batch === 0) {
        queueMicrotask(() => {
            batch = 0;
        });
    }

    (node as HTMLElement).style.setProperty('--d', `${(batch * 0.12).toFixed(2)}s`);
    node.classList.add('seen');
    batch += 1;
});

export {};
