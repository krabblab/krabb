/**
 * Swaps the drawn flat K for the 3D one, rendered in a worker so nothing here can stall the
 * mark while it draws. The page only measures, forwards the pointer, scroll and visibility,
 * and flips the two layers once the mark has finished drawing and the worker's first frame,
 * identical to the SVG, is on the canvas.
 */
import type { FromPage, FromWorker } from './messages.ts';

const maxTilt = (15 * Math.PI) / 180;

const isDraw = (animation: Animation): boolean => (animation as CSSAnimation).animationName === 'draw';

/** The flat mark's endless pinch, which only costs frames while the 3D view hides it. */
const pinches = (flat: SVGSVGElement): Animation[] =>
    flat.getAnimations({ subtree: true }).filter((animation) => !isDraw(animation));

/** Resolves once the flat mark has finished drawing itself. */
async function drawn(flat: SVGSVGElement): Promise<void> {
    // The arms' pinch repeats forever, so only the strokes' drawing can finish.
    const strokes = flat.getAnimations({ subtree: true }).filter(isDraw);

    await Promise.all(strokes.map((animation) => animation.finished.catch(() => undefined)));
}

export async function mount(host: HTMLElement): Promise<void> {
    const flat = host.querySelector('svg');

    // Where the canvas cannot move to a worker, the flat mark stays; a worker without WebGL2
    // reports failure and the same happens.
    if (!flat || !('transferControlToOffscreen' in HTMLCanvasElement.prototype)) {
        return;
    }

    const canvas = document.createElement('canvas');

    canvas.className = 'hero-3d';
    canvas.setAttribute('aria-hidden', 'true');
    host.append(canvas);

    const worker = new Worker(new URL('./worker.ts', import.meta.url), { type: 'module' });
    const send = (message: FromPage, transfer: Transferable[] = []): void => worker.postMessage(message, transfer);

    // Client sizes ignore the float animation's transform, unlike bounding boxes.
    const size = (): { width: number; height: number } => {
        const ratio = Math.min(window.devicePixelRatio || 1, 2);

        return { width: Math.round(canvas.clientWidth * ratio), height: Math.round(canvas.clientHeight * ratio) };
    };

    const stop = (): void => {
        worker.terminate();
        canvas.remove();
        flat.style.opacity = '';

        for (const pinch of pinches(flat)) {
            pinch.play();
        }
    };

    const ready = new Promise<boolean>((resolve) => {
        worker.addEventListener('message', (event: MessageEvent<FromWorker>) => {
            if (event.data.type === 'failed') {
                stop();
                resolve(false);
            } else {
                resolve(true);
            }
        });

        worker.addEventListener('error', () => {
            stop();
            resolve(false);
        });
    });

    const offscreen = canvas.transferControlToOffscreen();

    send({ type: 'init', canvas: offscreen, ...size() }, [offscreen]);

    const [ok] = await Promise.all([ready, drawn(flat)]);

    if (!ok) {
        return;
    }

    window.addEventListener('pointermove', (event) => {
        const box = canvas.getBoundingClientRect();
        const dx = (event.clientX - (box.left + box.width / 2)) / window.innerWidth;
        const dy = (event.clientY - (box.top + box.height / 2)) / window.innerHeight;

        send({
            type: 'pointer',
            yaw: Math.max(-maxTilt, Math.min(maxTilt, dx * 2 * maxTilt)),
            pitch: Math.max(-maxTilt, Math.min(maxTilt, dy * 2 * maxTilt)),
        });
    }, { passive: true });

    window.addEventListener('scroll', () => send({ type: 'scroll', y: window.scrollY }), { passive: true });
    window.addEventListener('resize', () => send({ type: 'size', ...size() }));

    let visible = true;
    const run = (): void => send({ type: 'run', on: visible && !document.hidden });

    new IntersectionObserver(([entry]) => {
        visible = entry?.isIntersecting ?? false;
        run();
    }).observe(host);

    document.addEventListener('visibilitychange', run);

    // The canvas already shows the flat K, so revealing it and hiding the SVG changes nothing.
    send({ type: 'scroll', y: window.scrollY });
    canvas.classList.add('on');
    flat.style.opacity = '0';

    for (const pinch of pinches(flat)) {
        pinch.pause();
    }

    send({ type: 'start' });
}
