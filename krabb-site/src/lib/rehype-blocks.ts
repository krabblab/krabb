import { toString } from 'hast-util-to-string';
import { visit } from 'unist-util-visit';

import { callouts, isCallout } from './callouts.ts';
import { element, icon, text } from './hast.ts';

import type { Element, ElementContent, Root, RootContent } from 'hast';

const shells = new Set(['sh', 'bash', 'shell', 'zsh', 'console']);
const alertPattern = /^\s*\[!(\w+)\]\s*/;

const languageNames: Record<string, string> = {
    sh: 'Shell',
    bash: 'Shell',
    shell: 'Shell',
    zsh: 'Shell',
    console: 'Shell',
    powershell: 'PowerShell',
    toml: 'TOML',
    json: 'JSON',
    yaml: 'YAML',
    ts: 'TypeScript',
    rust: 'Rust',
    text: 'Text',
};

function isElement(node: RootContent | ElementContent | undefined): node is Element {
    return node?.type === 'element';
}

function language(pre: Element): string {
    const value = pre.properties['dataLanguage'];

    return typeof value === 'string' ? value : 'text';
}

function copyButton(label: string): Element {
    return element(
        'button',
        { type: 'button', className: ['copy'], dataCopy: '', ariaLabel: label },
        [text('Copy')],
    );
}

/** A code block with its language label and a copy button, as the design shows. */
function codeBlock(pre: Element): Element {
    const lang = language(pre);
    const name = languageNames[lang] ?? lang.toUpperCase();

    return element('div', { className: ['code'], dataCode: '' }, [
        element('div', { className: ['code-bar'] }, [
            element('span', { className: ['code-lang', 'mono'] }, [text(name)]),
            copyButton(`Copy ${name} code`),
        ]),
        pre,
    ]);
}

/** Back-to-back shell and PowerShell blocks become the design's platform tabs. */
function platformTabs(unix: Element, windows: Element, id: number): Element {
    const tabs = [
        { key: 'unix', label: 'Linux and macOS', pre: unix },
        { key: 'win', label: 'Windows', pre: windows },
    ];

    const buttons = tabs.map((tab, index) => element(
        'button',
        {
            type: 'button',
            role: 'tab',
            id: `tabs-${id}-${tab.key}`,
            dataOs: tab.key,
            ariaSelected: index === 0 ? 'true' : 'false',
            ariaControls: [`tabs-${id}-${tab.key}-panel`],
            tabIndex: index === 0 ? 0 : -1,
        },
        [text(tab.label)],
    ));

    const panels = tabs.map((tab, index) => element(
        'div',
        {
            role: 'tabpanel',
            id: `tabs-${id}-${tab.key}-panel`,
            ariaLabelledby: `tabs-${id}-${tab.key}`,
            className: index === 0 ? ['tab-panel', 'on'] : ['tab-panel'],
            tabIndex: 0,
        },
        [element('p', { className: ['tab-label'] }, [text(tab.label)]), tab.pre],
    ));

    return element('div', { className: ['tabs', 'term-box'], dataTabs: '', dataCode: '' }, [
        element('div', { className: ['tabs-bar'] }, [
            element('div', { role: 'tablist', ariaLabel: 'Platform', className: ['tab-list'] }, buttons),
            copyButton('Copy code'),
        ]),
        ...panels,
    ]);
}

/** Next element sibling, skipping whitespace text. */
function nextElement(children: RootContent[] | ElementContent[], from: number): number {
    let index = from + 1;

    while (index < children.length) {
        const node = children[index];

        if (node?.type === 'text' && node.value.trim() === '') {
            index += 1;
            continue;
        }

        return isElement(node) ? index : -1;
    }

    return -1;
}

function wrapCode(parent: Root | Element, counter: { value: number }): void {
    const children = parent.children as (RootContent | ElementContent)[];

    for (let index = 0; index < children.length; index += 1) {
        const node = children[index];

        if (!isElement(node) || node.tagName !== 'pre') {
            continue;
        }

        const pair = nextElement(children as RootContent[], index);
        const partner = pair === -1 ? undefined : children[pair];

        if (
            shells.has(language(node))
            && isElement(partner)
            && partner.tagName === 'pre'
            && language(partner) === 'powershell'
        ) {
            counter.value += 1;
            children.splice(index, pair - index + 1, platformTabs(node, partner, counter.value));
            continue;
        }

        children[index] = codeBlock(node);
    }
}

/** Renders `> [!NOTE]` and its siblings with the design's callout box. */
function callout(node: Element): Element | undefined {
    const first = node.children.find(isElement);
    const lead = first?.children[0];

    if (!first || first.tagName !== 'p' || lead?.type !== 'text') {
        return undefined;
    }

    const match = alertPattern.exec(lead.value);
    const kind = match?.[1]?.toLowerCase() ?? '';

    if (!match || !isCallout(kind)) {
        return undefined;
    }

    lead.value = lead.value.slice(match[0].length);

    if (lead.value === '' && first.children[1]?.type === 'element') {
        const br = first.children[1];

        if (br.tagName === 'br') {
            first.children.splice(1, 1);
        }
    }

    const { label, icon: paths } = callouts[kind];

    return element('div', { className: ['callout', `callout-${kind}`], role: 'note' }, [
        icon([...paths]),
        element('div', { className: ['callout-body'] }, [
            element('p', { className: ['callout-title'] }, [text(label)]),
            ...node.children,
        ]),
    ]);
}

/** GFM writes column alignment as the obsolete `align` attribute; classes replace it. */
function alignCells(table: Element): void {
    visit(table, 'element', (cell) => {
        const align = cell.properties['align'];

        if ((cell.tagName === 'td' || cell.tagName === 'th') && typeof align === 'string') {
            delete cell.properties['align'];
            cell.properties['className'] = [`align-${align}`];
        }
    });
}

/** Wide tables scroll inside their own box, named after their columns so each is unique. */
function scrollTable(table: Element, labels: Map<string, number>): Element {
    const headers: string[] = [];

    visit(table, 'element', (cell) => {
        if (cell.tagName === 'th') {
            headers.push(toString(cell).trim());
        }
    });

    const base = `Table: ${headers.join(', ') || 'data'}`;
    const seen = (labels.get(base) ?? 0) + 1;

    labels.set(base, seen);
    alignCells(table);

    return element('section', { className: ['table'], tabIndex: 0, ariaLabel: seen > 1 ? `${base} (${seen})` : base }, [table]);
}

/**
 * Wraps rendered blocks in the design's components: code with a label and copy button,
 * platform tabs for shell and PowerShell pairs, GitHub alerts as callouts, and tables in a
 * scroll box.
 */
export default function rehypeBlocks() {
    return (tree: Root): void => {
        const counter = { value: 0 };
        const labels = new Map<string, number>();

        visit(tree, 'element', (node, index, parent) => {
            if (parent === undefined || index === undefined) {
                return;
            }

            if (node.tagName === 'blockquote') {
                const box = callout(node);

                if (box) {
                    parent.children[index] = box;
                }
            }

            if (node.tagName === 'table') {
                parent.children[index] = scrollTable(node, labels);
                return 'skip';
            }

            return undefined;
        });

        // Collect first, so a block is wrapped once even though wrapping adds new parents.
        const parents = new Set<Root | Element>();

        visit(tree, 'element', (node, _index, parent) => {
            if (node.tagName === 'pre' && parent) {
                parents.add(parent);
            }
        });

        for (const parent of parents) {
            wrapCode(parent, counter);
        }
    };
}
