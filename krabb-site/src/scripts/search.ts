/** Pagefind search, loaded on first focus or ⌘K so pages that never search load nothing. */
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

    try {
        const engine = await pagefind();
        const version = box.dataset['version'] ?? '';
        const filters = { any: [{ version }, { type: 'post' }] };
        const found = await engine.search(query, { filters });

        // A newer query replaced this one while it ran.
        if (found === null || part<HTMLInputElement>(box, 'input').value !== query) {
            return;
        }

        const hits = await Promise.all(found.results.slice(0, limit).map((result) => result.data()));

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
    let timer = 0;

    input.addEventListener('focus', () => {
        void pagefind().catch(() => show(box, 'error'));
    }, { once: true });

    input.addEventListener('input', () => {
        window.clearTimeout(timer);
        timer = window.setTimeout(() => void run(box, input.value), delay);
    });

    box.addEventListener('keydown', (event) => {
        if (event.key === 'Escape') {
            show(box, 'closed');
            box.classList.remove('open');
            input.focus();
        }

        if (event.key === 'ArrowDown' && document.activeElement === input) {
            event.preventDefault();
            box.querySelector<HTMLAnchorElement>('[data-search-hits] a')?.focus();
        }
    });

    document.addEventListener('click', (event) => {
        if (!box.contains(event.target as Node)) {
            show(box, 'closed');
        }
    });
}

document.addEventListener('keydown', (event) => {
    if (event.key.toLowerCase() !== 'k' || !(event.metaKey || event.ctrlKey)) {
        return;
    }

    const box = document.querySelector<HTMLElement>('[data-search]');

    if (!box) {
        return;
    }

    event.preventDefault();
    box.classList.add('open');
    part<HTMLInputElement>(box, 'input').focus();
});

document.addEventListener('click', (event) => {
    const opener = (event.target as Element | null)?.closest('[data-search-open]');
    const box = document.querySelector<HTMLElement>('[data-search]');

    if (!opener || !box) {
        return;
    }

    box.classList.toggle('open');

    if (box.classList.contains('open')) {
        part<HTMLInputElement>(box, 'input').focus();
    }
});

export {};
