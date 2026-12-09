function select(tab: HTMLElement, focus: boolean): void {
    const list = tab.closest('[role="tablist"]');
    const box = tab.closest('[data-tabs]');

    if (!list || !box) {
        return;
    }

    for (const other of list.querySelectorAll<HTMLElement>('[role="tab"]')) {
        const on = other === tab;
        const panel = document.getElementById(other.getAttribute('aria-controls') ?? '');

        other.setAttribute('aria-selected', String(on));
        other.tabIndex = on ? 0 : -1;
        panel?.classList.toggle('on', on);
    }

    if (focus) {
        tab.focus();
    }
}

document.addEventListener('click', (event) => {
    const tab = (event.target as Element | null)?.closest<HTMLElement>('[data-tabs] [role="tab"]');

    if (tab) {
        select(tab, false);
    }
});

// Arrow keys, Home and End move between tabs, as the WAI-ARIA tabs pattern describes.
document.addEventListener('keydown', (event) => {
    const tab = (event.target as Element | null)?.closest<HTMLElement>('[data-tabs] [role="tab"]');
    const list = tab?.closest('[role="tablist"]');

    if (!tab || !list) {
        return;
    }

    const tabs = [...list.querySelectorAll<HTMLElement>('[role="tab"]')];
    const index = tabs.indexOf(tab);

    const moves: Record<string, number> = {
        ArrowRight: (index + 1) % tabs.length,
        ArrowLeft: (index - 1 + tabs.length) % tabs.length,
        Home: 0,
        End: tabs.length - 1,
    };

    const next = moves[event.key];

    if (next === undefined) {
        return;
    }

    event.preventDefault();
    select(tabs[next]!, true);
});

// Windows readers start on the Windows side of every platform pair, as the install box does.
const platform = (navigator as Navigator & { userAgentData?: { platform?: string } }).userAgentData?.platform || navigator.platform || '';

if (/^win/i.test(platform)) {
    for (const tab of document.querySelectorAll<HTMLElement>('[data-tabs] [role="tab"][data-os="win"]')) {
        select(tab, false);
    }
}

export {};
