import { announce } from './announce.ts';

type Choice = 'system' | 'light' | 'dark';

const key = 'krabb-theme';
const colors = { light: '#F4F1EC', dark: '#1E2327' } as const;

function stored(): Choice {
    try {
        const value = localStorage.getItem(key);

        return value === 'light' || value === 'dark' ? value : 'system';
    } catch {
        return 'system';
    }
}

function save(choice: Choice): void {
    try {
        if (choice === 'system') {
            localStorage.removeItem(key);
        } else {
            localStorage.setItem(key, choice);
        }
    } catch {
        // Private modes can refuse storage; the choice still applies to this page.
    }
}

function paintMeta(choice: Choice): void {
    for (const meta of document.querySelectorAll<HTMLMetaElement>('meta[name="theme-color"]')) {
        const scheme = meta.media.includes('dark') ? 'dark' : 'light';

        meta.content = choice === 'system' ? colors[scheme] : colors[choice];
    }
}

function show(choice: Choice): void {
    for (const button of document.querySelectorAll<HTMLButtonElement>('[data-theme]')) {
        button.setAttribute('aria-pressed', String(button.dataset['theme'] === choice));
    }
}

function apply(choice: Choice): void {
    const root = document.documentElement;

    root.classList.remove('k-light', 'k-dark');

    if (choice !== 'system') {
        root.classList.add(`k-${choice}`);
    }

    paintMeta(choice);
    show(choice);
}

document.addEventListener('click', (event) => {
    const button = (event.target as Element | null)?.closest<HTMLButtonElement>('[data-theme]');
    const choice = button?.dataset['theme'];

    if (!button || (choice !== 'system' && choice !== 'light' && choice !== 'dark')) {
        return;
    }

    save(choice);
    apply(choice);
    announce(button.dataset['announce'] ?? '');
});

show(stored());
