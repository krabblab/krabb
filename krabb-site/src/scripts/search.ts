/** Pagefind search, loaded on first focus or ⌘K / Ctrl K so pages that never search load nothing. */
interface Hit {
    url: string;
    excerpt: string;
    meta: { title?: string };
}

interface Result {
    data: () => Promise<Hit>;
}

interface Pagefind {
    options: (options: Record<string, unknown>) => Promise<void>;
    init: () => Promise<void>;
    search: (query: string, options: Record<string, unknown>) => Promise<{ results: Result[] } | null>;
}

const limit = 8;
const delay = 150;

// Pinch searches for at least this long, so a fast answer doesn't flash it away unseen.
const searching = 700;

let loading: Promise<Pagefind> | undefined;

function pagefind(): Promise<Pagefind> {
    loading ??= (async () => {
        const url = '/pagefind/pagefind.js';
        const module = (await import(/* @vite-ignore */ url)) as Pagefind;

        await module.options({ excerptLength: 18 });
        await module.init();

        return module;
    })();

    return loading;
}

function part<T extends HTMLElement>(box: HTMLElement, name: string): T {
    return box.querySelector<T>(`[data-search-${name}]`)!;
}

function show(box: HTMLElement, state: 'loading' | 'hits' | 'none' | 'error' | 'closed'): void {
    part(box, 'results').hidden = state === 'closed';
    part(box, 'loading').hidden = state !== 'loading';
    part(box, 'hits').hidden = state !== 'hits';
    part(box, 'none').hidden = state !== 'none';
    part(box, 'error').hidden = state !== 'error';
}

function fill(template: string | undefined, values: Record<string, string>): string {
    return (template ?? '').replace(/\{(\w+)\}/g, (_match, key: string) => values[key] ?? '');
}

function render(box: HTMLElement, hits: Hit[]): void {
    const list = part<HTMLOListElement>(box, 'hits');

    list.replaceChildren(...hits.map((hit) => {
        const item = document.createElement('li');
        const link = document.createElement('a');
        const title = document.createElement('span');
        const text = document.createElement('span');

        link.href = hit.url;
        title.className = 'hit-title';
        title.textContent = hit.meta.title ?? hit.url;
        text.className = 'hit-text';

        // Pagefind escapes the excerpt and only adds <mark> around matches.
        text.innerHTML = hit.excerpt;

        link.append(title, text);
        item.append(link);

        return item;
    }));
}

async function run(box: HTMLElement, query: string): Promise<void> {
    const status = part(box, 'status');

    if (query.trim() === '') {
        show(box, 'closed');
        return;
    }

    show(box, 'loading');

    const started = performance.now();

    try {
        const engine = await pagefind();
        const version = box.dataset['version'] ?? '';
        // Only the docs are indexed, so the page's version is the one filter needed.
        const found = await engine.search(query, { filters: { version } });

        // A newer query replaced this one while it ran.
        if (found === null || part<HTMLInputElement>(box, 'input').value !== query) {
            return;
        }

        const hits = await Promise.all(found.results.slice(0, limit).map((result) => result.data()));

        await new Promise((resolve) => setTimeout(resolve, searching - (performance.now() - started)));

        if (part<HTMLInputElement>(box, 'input').value !== query) {
            return;
        }

        if (hits.length === 0) {
            part(box, 'none-text').textContent = fill(part(box, 'none-text').dataset['template'], { query });
            show(box, 'none');
        } else {
            render(box, hits);
            show(box, 'hits');
        }

        status.textContent = fill(status.dataset['template'], { count: String(hits.length) });
    } catch {
        show(box, 'error');
    }
}

for (const box of document.querySelectorAll<HTMLElement>('[data-search]')) {
    const input = part<HTMLInputElement>(box, 'input');
    const clearButton = part<HTMLButtonElement>(box, 'clear');
    let timer = 0;

    const clear = (): void => {
        window.clearTimeout(timer);
        input.value = '';
        clearButton.hidden = true;
        part(box, 'status').textContent = '';
        show(box, 'closed');
        input.focus();
    };

    clearButton.addEventListener('click', clear);

    input.addEventListener('input', () => {
        clearButton.hidden = input.value === '';
        window.clearTimeout(timer);
        timer = window.setTimeout(() => void run(box, input.value), delay);
    });

    box.addEventListener('keydown', (event) => {
        // As on GitHub: Escape clears the search first, and closes the palette once it is empty.
        if (event.key === 'Escape' && input.value !== '') {
            event.preventDefault();
            event.stopPropagation();
            clear();
        } else if (event.key === 'Escape' && !box.closest('dialog')) {
            show(box, 'closed');
        }

        if (event.key === 'ArrowDown' && document.activeElement === input) {
            event.preventDefault();
            box.querySelector<HTMLAnchorElement>('[data-search-hits] a')?.focus();
        }
    });

    document.addEventListener('click', (event) => {
        if (!box.contains(event.target as Node) && !box.closest('dialog')) {
            show(box, 'closed');
        }
    });

    input.addEventListener('focus', () => {
        void pagefind().catch(() => show(box, 'error'));
    }, { once: true });
}

const palette = document.querySelector<HTMLDialogElement>('[data-palette]');

/** Opens the docs command palette, or focuses the page's own search box where there is none. */
function openSearch(): void {
    const box = (palette ?? document).querySelector<HTMLElement>('[data-search]');

    if (!box) {
        return;
    }

    if (palette && !palette.open) {
        palette.showModal();
    }

    const input = box.querySelector<HTMLInputElement>('[data-search-input]');

    input?.focus();
    input?.select();
}

// ⌘K on a Mac and Ctrl K elsewhere; both work everywhere, so a habit from either carries over.
document.addEventListener('keydown', (event) => {
    if (event.key.toLowerCase() === 'k' && (event.metaKey || event.ctrlKey) && !event.altKey && !event.shiftKey) {
        event.preventDefault();
        openSearch();
    }
});

document.addEventListener('click', (event) => {
    if ((event.target as Element | null)?.closest('[data-palette-open]')) {
        openSearch();
    }
});

palette?.addEventListener('click', (event) => {
    // A click on the backdrop lands on the dialog itself, outside its padding box.
    const box = palette.getBoundingClientRect();
    const outside = event.clientX < box.left || event.clientX > box.right || event.clientY < box.top || event.clientY > box.bottom;

    if (event.target === palette && outside) {
        palette.close();
    }

    if ((event.target as Element | null)?.closest('[data-palette-close]')) {
        palette.close();
    }
});

export {};
