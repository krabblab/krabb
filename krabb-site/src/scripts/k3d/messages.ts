/** What the page tells the hero K's worker. */
export type FromPage =
    | { type: 'init'; canvas: OffscreenCanvas; width: number; height: number }
    | { type: 'start' }
    | { type: 'size'; width: number; height: number }
    | { type: 'pointer'; yaw: number; pitch: number }
    | { type: 'scroll'; y: number }
    | { type: 'run'; on: boolean };

/** What the worker tells the page: its first frame is on the canvas, or 3D is not possible. */
export type FromWorker = { type: 'ready' } | { type: 'failed' };
