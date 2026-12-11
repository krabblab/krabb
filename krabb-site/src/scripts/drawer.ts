/** The docs drawer on small screens: traps focus while open, closes on Escape. */
const drawer = document.querySelector<HTMLElement>('[data-drawer]');
const scrim = document.querySelector<HTMLElement>('[data-drawer-scrim]');
const opener = document.querySelector<HTMLButtonElement>('[data-drawer-open]');
const focusable = 'a[href], button:not([disabled]), [tabindex]:not([tabindex="-1"]), input';

function isOpen(): boolean {
    return drawer?.classList.contains('open') ?? false;
}

function open(): void {
    if (!drawer || !scrim) {
        return;
    }

    drawer.classList.add('open');
    drawer.setAttribute('role', 'dialog');
    drawer.setAttribute('aria-modal', 'true');
    scrim.hidden = false;
    opener?.setAttribute('aria-expanded', 'true');
    drawer.querySelector<HTMLElement>(focusable)?.focus({ preventScroll: true });
}

function close(): void {
    if (!drawer || !scrim || !isOpen()) {
        return;
    }

    drawer.classList.remove('open');
    drawer.removeAttribute('role');
    drawer.removeAttribute('aria-modal');
    scrim.hidden = true;
    opener?.setAttribute('aria-expanded', 'false');
    opener?.focus();
}

opener?.addEventListener('click', open);
scrim?.addEventListener('click', close);
drawer?.querySelector('[data-drawer-close]')?.addEventListener('click', close);

document.addEventListener('keydown', (event) => {
    if (!drawer || !isOpen()) {
        return;
    }

    if (event.key === 'Escape') {
        // The version list inside handles its own Escape first.
        if (!(event.target as Element).closest('[data-ver-list]')) {
            close();
        }

        return;
    }

    if (event.key !== 'Tab') {
        return;
    }

    const items = [...drawer.querySelectorAll<HTMLElement>(focusable)].filter((item) => item.offsetParent !== null);
    const first = items[0];
    const last = items[items.length - 1];

    if (event.shiftKey && document.activeElement === first) {
        event.preventDefault();
        last?.focus();
    } else if (!event.shiftKey && document.activeElement === last) {
        event.preventDefault();
        first?.focus();
    }
});

// Leaving the small layout closes the drawer, so it never stays open on a wide screen.
matchMedia('(min-width: 961px)').addEventListener('change', (event) => {
    if (event.matches) {
        close();
    }
});

export {};
