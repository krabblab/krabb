import type { Element, ElementContent, Properties } from 'hast';

/** Builds a hast element; plugins use it instead of pulling in hastscript. */
export function element(
    tagName: string,
    properties: Properties = {},
    children: ElementContent[] = [],
): Element {
    return { type: 'element', tagName, properties, children };
}

export function text(value: string): ElementContent {
    return { type: 'text', value };
}

/** A stroke icon on a 24-unit grid, hidden from assistive technology. */
export function icon(paths: string[], size = 20): Element {
    return element(
        'svg',
        {
            width: size,
            height: size,
            viewBox: '0 0 24 24',
            fill: 'none',
            stroke: 'currentColor',
            strokeWidth: '2',
            strokeLinecap: 'round',
            strokeLinejoin: 'round',
            ariaHidden: 'true',
        },
        paths.map((d) => element('path', { d })),
    );
}
