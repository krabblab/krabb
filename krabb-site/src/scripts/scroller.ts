/**
 * Where the page scrolls. With a mouse the layouts scroll a [data-scroller] box below the
 * header, so the scrollbar starts under it; touch screens scroll the page itself.
 */
function find(): HTMLElement {
    const box = document.querySelector<HTMLElement>('[data-scroller]');

    return box && getComputedStyle(box).overflowY === 'auto' ? box : document.documentElement;
}

export const page = find();

/** What fires scroll events for PAGE: the box itself, or the window for the page scroll. */
export const pageEvents: EventTarget = page === document.documentElement ? window : page;

const keys = new Set(['ArrowDown', 'ArrowUp', 'PageDown', 'PageUp', ' ', 'Home', 'End']);

// The scrolling box only takes keys once something in it has focus; until then, the page's
// scroll keys move it as they would move the page.
if (page !== document.documentElement) {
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
