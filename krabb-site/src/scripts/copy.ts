import { announce } from './announce.ts';
import './share.ts';

const resetAfter = 1800;

interface Copied {
    text: string;
    node?: Element | undefined;
}

/** The text a copy button copies: a URL's body, a named element, or its block's code. */
async function source(button: HTMLElement): Promise<Copied> {
    const url = button.dataset['copyUrl'];

    if (url) {
        const response = await fetch(url);

        if (!response.ok) {
            throw new Error(`fetch ${url}: ${response.status}`);
        }

        return { text: await response.text() };
    }

    const target = button.dataset['copyTarget'];
    const block = target ? document.querySelector(target) : button.closest('.tab-panel') ?? button.closest('[data-code]');

    // Selectors are tried in turn: a comma list would match the first panel in the page.
    const code = block?.querySelector('.tab-panel.on pre')
        ?? block?.querySelector('.tab-panel.on code')
        ?? block?.querySelector('pre, code')
        ?? block;

    return { text: code?.textContent?.trim() ?? '', node: code ?? undefined };
}

function select(node: Element | undefined): void {
    const selection = window.getSelection();

    if (!node || !selection) {
        return;
    }

    const range = document.createRange();

    range.selectNodeContents(node);
    selection.removeAllRanges();
    selection.addRange(range);
}

function flash(button: HTMLElement, label: string): void {
    // Icon buttons swap to a check instead of changing their text; the label stays announced.
    if (button.dataset['copyIcon'] !== undefined) {
        button.dataset['done'] = '';
        window.setTimeout(() => delete button.dataset['done'], resetAfter);

        return;
    }

    const original = button.dataset['label'] ?? button.textContent ?? '';

    button.dataset['label'] = original;
    button.textContent = label;

    window.setTimeout(() => {
        button.textContent = original;
    }, resetAfter);
}

document.addEventListener('click', async (event) => {
    const button = (event.target as Element | null)?.closest<HTMLElement>('[data-copy]');

    if (!button) {
        return;
    }

    let found: Copied | undefined;

    try {
        if (button.dataset['copyUrl'] && 'ClipboardItem' in window) {
            // Handing the clipboard a pending blob keeps the click's permission while the
            // Markdown downloads, which Safari needs.
            const blob = source(button).then((copied) => new Blob([copied.text], { type: 'text/plain' }));

            await navigator.clipboard.write([new ClipboardItem({ 'text/plain': blob })]);
        } else {
            found = await source(button);
            await navigator.clipboard.writeText(found.text);
        }

        const done = button.dataset['copied'] ?? '';

        flash(button, done);
        announce(done);
    } catch {
        select(found?.node);
        announce(button.dataset['fallback'] ?? '');
    }
});
