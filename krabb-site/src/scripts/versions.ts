import { announce } from './announce.ts';

/** The docs version selector: a listbox with arrow keys, Home, End and type-ahead. */
for (const box of document.querySelectorAll<HTMLElement>('[data-version-select]')) {
    const button = box.querySelector<HTMLButtonElement>('[data-ver-button]')!;
    const pop = box.querySelector<HTMLElement>('[data-ver-pop]')!;
    const list = box.querySelector<HTMLElement>('[data-ver-list]')!;
    const options = [...list.querySelectorAll<HTMLElement>('[role="option"]')];
    let active = Math.max(0, options.findIndex((option) => option.getAttribute('aria-selected') === 'true'));
    let typed = '';
    let typedAt = 0;

    const highlight = (index: number): void => {
        active = (index + options.length) % options.length;

        options.forEach((option, position) => option.classList.toggle('active', position === active));
        list.setAttribute('aria-activedescendant', options[active]!.id);

        // Below 320 px the drawer scrolls sideways; showing an option must not move it.
        const drawer = list.closest<HTMLElement>('[data-drawer]');
        const left = drawer?.scrollLeft ?? 0;

        options[active]!.scrollIntoView({ block: 'nearest' });

        if (drawer) {
            drawer.scrollLeft = left;
        }
    };

    const open = (): void => {
        pop.hidden = false;
        button.setAttribute('aria-expanded', 'true');
        highlight(active);
        list.focus({ preventScroll: true });
    };

    const close = (focus: boolean): void => {
        pop.hidden = true;
        button.setAttribute('aria-expanded', 'false');

        if (focus) {
            button.focus();
        }
    };

    const choose = (option: HTMLElement): void => {
        announce(option.dataset['announce'] ?? '');
        close(false);

        if (option.getAttribute('aria-selected') !== 'true') {
            window.location.assign(option.dataset['href'] ?? '/docs/');
        }
    };

    button.addEventListener('click', () => (pop.hidden ? open() : close(true)));

    button.addEventListener('keydown', (event) => {
        if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
            event.preventDefault();
            open();
        }
    });

    list.addEventListener('click', (event) => {
        const option = (event.target as Element).closest<HTMLElement>('[role="option"]');

        if (option) {
            choose(option);
        }
    });

    list.addEventListener('keydown', (event) => {
        const moves: Record<string, () => number> = {
            ArrowDown: () => active + 1,
            ArrowUp: () => active - 1,
            Home: () => 0,
            End: () => options.length - 1,
        };

        const move = moves[event.key];

        if (move) {
            event.preventDefault();
            highlight(move());
            return;
        }

        if (event.key === 'Enter' || event.key === ' ') {
            event.preventDefault();
            choose(options[active]!);
            return;
        }

        if (event.key === 'Escape' || event.key === 'Tab') {
            close(event.key === 'Escape');
            return;
        }

        if (event.key.length === 1) {
            // Type-ahead: letters typed within half a second build one search.
            typed = Date.now() - typedAt > 500 ? event.key : typed + event.key;
            typedAt = Date.now();

            const match = options.findIndex((option) =>
                (option.dataset['label'] ?? '').toLowerCase().startsWith(typed.toLowerCase()));

            if (match !== -1) {
                highlight(match);
            }
        }
    });

    document.addEventListener('click', (event) => {
        if (!box.contains(event.target as Node)) {
            close(false);
        }
    });
}

// A version without the guide opened its home; say so once.
const missing = new URLSearchParams(window.location.search).get('missing');
const notice = document.querySelector<HTMLElement>('[data-missing-notice]');

if (missing && notice) {
    notice.hidden = false;
}
