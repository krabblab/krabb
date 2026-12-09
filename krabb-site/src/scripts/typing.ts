import { onSeen } from './seen.ts';

/** Starts a terminal's line-by-line animation once the reader reaches it. */
onSeen(document.querySelectorAll('[data-typing]'), (node) => node.classList.add('on'));

export {};
