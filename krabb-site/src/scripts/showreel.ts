import { onSeen } from './seen.ts';

/*
 * The "In Practice" showreel. It starts once the reader reaches it; each case plays its lines,
 * and the progress bar on its tab turns the reel when it ends, so pausing the bar (the pause
 * button, keyboard focus, offscreen through offscreen.ts, reduced motion) pauses the reel with no timers.
 */
for (const reel of document.querySelectorAll<HTMLElement>('[data-reel]')) {
    const tabs = [...reel.querySelectorAll<HTMLButtonElement>('[role="tab"]')];
    const panels = tabs.map((tab) => document.getElementById(tab.getAttribute('aria-controls') ?? ''));
    let current = 0;

    const show = (index: number, focus = false): void => {
        current = (index + tabs.length) % tabs.length;

        tabs.forEach((tab, at) => {
            const on = at === current;

            tab.setAttribute('aria-selected', String(on));
            tab.tabIndex = on ? 0 : -1;
            panels[at]?.classList.toggle('on', on);
            panels[at]?.toggleAttribute('inert', !on);
        });

        // Restarting the class replays the case's lines from the top.
        const panel = panels[current];

        panel?.classList.remove('play');
        void panel?.offsetWidth;
        panel?.classList.add('play');

        // A tab row that scrolls sideways keeps the playing case in view, without moving the page.
        const tab = tabs[current];
        const list = tab?.parentElement;

        if (tab && list && list.scrollWidth > list.clientWidth) {
            list.scrollTo({ left: tab.offsetLeft - (list.clientWidth - tab.offsetWidth) / 2, behavior: 'smooth' });
        }

        if (focus) {
            tab?.focus({ preventScroll: true });
        }
    };

    reel.addEventListener('animationend', (event) => {
        if ((event.target as Element).matches('.reel-progress')) {
            show(current + 1);
        }
    });

    tabs.forEach((tab, index) => tab.addEventListener('click', () => show(index)));

    // The reader can stop the reel for good, and start it again.
    const pause = reel.querySelector<HTMLButtonElement>('[data-reel-pause]');

    pause?.addEventListener('click', () => {
        const paused = !reel.hasAttribute('data-paused');

        reel.toggleAttribute('data-paused', paused);
        pause.setAttribute('aria-label', paused ? 'Play the showcase' : 'Pause the showcase');
    });

    // Arrow keys, Home and End move between cases, as the WAI-ARIA tabs pattern describes.
    reel.querySelector('[role="tablist"]')?.addEventListener('keydown', (event) => {
        const key = (event as KeyboardEvent).key;
        const moves: Record<string, number> = { ArrowRight: current + 1, ArrowLeft: current - 1, Home: 0, End: tabs.length - 1 };

        if (moves[key] !== undefined) {
            event.preventDefault();
            show(moves[key], true);
        }
    });

    for (const panel of panels.slice(1)) {
        panel?.setAttribute('inert', '');
    }

    onSeen([reel], () => {
        reel.classList.add('on');
        show(0);
    });
}

export {};
