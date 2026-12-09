/**
 * Where the page scrolls, and what follows it. With a mouse the layouts scroll a
 * [data-scroller] box below the header, so the scrollbar starts under it; touch screens
 * scroll the page itself. One listener, once a frame, tells the CSS how far the reader is.
 */
function find(): HTMLElement {
    const box = document.querySelector<HTMLElement>('[data-scroller]');

    return box && getComputedStyle(box).overflowY === 'auto' ? box : document.documentElement;
}

export const page = find();

/** What fires scroll events for PAGE: the box itself, or the window for the page scroll. */
export const pageEvents: EventTarget = page === document.documentElement ? window : page;

const root = document.documentElement;
const gauges = document.querySelectorAll<HTMLElement>('.totop, .readbar');
let frame = 0;

// --progress fills the back-to-top ring and the reading bar, set on them alone so a scroll
// restyles two elements, not the page; data-moved turns the header to glass; data-far shows
// the back-to-top button once going back is worth a click.
function update(): void {
    frame = 0;

    const room = page.scrollHeight - page.clientHeight;
    const top = page.scrollTop;
    const progress = (room > 0 ? Math.min(1, top / room) : 0).toFixed(4);

    for (const gauge of gauges) {
        gauge.style.setProperty('--progress', progress);
    }

    root.toggleAttribute('data-moved', top > 4);
    root.toggleAttribute('data-far', top > 380);
}

const schedule = (): void => {
    frame ||= requestAnimationFrame(update);
};

pageEvents.addEventListener('scroll', schedule, { passive: true });
addEventListener('resize', schedule, { passive: true });
schedule();

const keys = new Set(['ArrowDown', 'ArrowUp', 'PageDown', 'PageUp', ' ', 'Home', 'End']);

// The scrolling box only takes keys once something in it has focus; until then, the page's
// scroll keys move it as they would move the page.
if (page !== root) {
    document.addEventListener('keydown', (event) => {
        const idle = document.activeElement === document.body || document.activeElement === null;

        if (!idle || event.defaultPrevented || event.ctrlKey || event.metaKey || event.altKey || !keys.has(event.key)) {
            return;
        }

        const screen = page.clientHeight * 0.875;

        const moves: Record<string, number> = {
            ArrowDown: 40,
            ArrowUp: -40,
            PageDown: screen,
            PageUp: -screen,
            ' ': event.shiftKey ? -screen : screen,
            Home: -page.scrollHeight,
            End: page.scrollHeight,
        };

        event.preventDefault();
        page.scrollBy({ top: moves[event.key] ?? 0 });
    });
}
