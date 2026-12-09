/**
 * Fills the back-to-top ring with reading progress. A CSS scroll timeline on the SVG circle
 * kept the ring full in Chromium, so the page drives it with one frame per scroll instead.
 */
import { page, pageEvents } from './scroller.ts';

const button = document.querySelector<HTMLElement>('.totop');

if (button) {
    let frame = 0;

    const update = (): void => {
        frame = 0;

        const room = page.scrollHeight - page.clientHeight;
        const progress = room > 0 ? Math.min(1, Math.max(0, page.scrollTop / room)) : 1;

        button.style.setProperty('--progress', progress.toFixed(4));
    };

    pageEvents.addEventListener('scroll', () => {
        frame ||= requestAnimationFrame(update);
    }, { passive: true });

    addEventListener('resize', update, { passive: true });
    update();
}

export {};
