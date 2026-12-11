/**
 * Everything that follows the page scroll, from one listener that runs once a frame: the
 * back-to-top button, the reading bar, the header's glass, and, with a mouse, the drawn
 * scrollbar that starts under the sticky header.
 */
const root = document.documentElement;
const gauges = document.querySelectorAll<HTMLElement>('.totop, .readbar');
const track = document.querySelector<HTMLElement>('.scrollbar');
const thumb = track?.querySelector<HTMLElement>('.scrollbar-thumb');
const header = document.querySelector<HTMLElement>('.site-header, .docs-header');
let frame = 0;

/** The thumb's height and its travel along the track, in pixels. */
function thumbSize(): { height: number; travel: number } {
    const length = track?.clientHeight ?? 0;
    const height = Math.max(32, length * (root.clientHeight / root.scrollHeight));

    return { height, travel: length - height };
}

// --progress fills the back-to-top ring and the reading bar, set on them alone so a scroll
// restyles a few elements, not the page; data-moved turns the header to glass; data-far
// shows the back-to-top button once going back is worth a click.
function update(): void {
    frame = 0;

    const room = root.scrollHeight - root.clientHeight;
    const top = root.scrollTop;
    const progress = room > 0 ? Math.min(1, top / room) : 0;

    for (const gauge of gauges) {
        gauge.style.setProperty('--progress', progress.toFixed(4));
    }

    root.toggleAttribute('data-moved', top > 4);
    root.toggleAttribute('data-far', top > 380);

    if (track && thumb) {
        const { height, travel } = thumbSize();

        track.hidden = room <= 0;
        thumb.style.height = `${height}px`;
        thumb.style.transform = `translateY(${travel * progress}px)`;
    }
}

const schedule = (): void => {
    frame ||= requestAnimationFrame(update);
};

/** The track starts where the sticky header ends. */
function place(): void {
    track?.style.setProperty('--track-top', `${(header?.getBoundingClientRect().height ?? 0) + 4}px`);
    schedule();
}

addEventListener('scroll', schedule, { passive: true });
addEventListener('resize', place, { passive: true });
place();

// Dragging the thumb scrolls the page in step; a press on the bare track moves a screen.
thumb?.addEventListener('pointerdown', (event) => {
    event.preventDefault();
    thumb.setPointerCapture(event.pointerId);
    track?.setAttribute('data-dragging', '');

    const startY = event.clientY;
    const startTop = root.scrollTop;
    const { travel } = thumbSize();
    const room = root.scrollHeight - root.clientHeight;

    const move = (moved: PointerEvent): void => {
        const ratio = travel > 0 ? room / travel : 0;

        root.scrollTo({ top: startTop + (moved.clientY - startY) * ratio, behavior: 'instant' });
    };

    const end = (): void => {
        track?.removeAttribute('data-dragging');
        thumb.removeEventListener('pointermove', move);
    };

    thumb.addEventListener('pointermove', move);
    thumb.addEventListener('pointerup', end, { once: true });
    thumb.addEventListener('pointercancel', end, { once: true });
});

track?.addEventListener('pointerdown', (event) => {
    if (event.target !== track || !thumb) {
        return;
    }

    const below = event.clientY > thumb.getBoundingClientRect().bottom;

    root.scrollBy({ top: (below ? 1 : -1) * root.clientHeight * 0.9 });
});

export {};
