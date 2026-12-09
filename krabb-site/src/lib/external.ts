/** The id of the one hidden note every external link points to for its description. */
export const newTabNote = 'new-tab-note';

const anchor = /<a\b([^>]*?)\bhref="(https?:\/\/[^"]+)"([^>]*)>/g;

/**
 * Opens links to other sites in a new tab: adds target, a rel that keeps the opener away from
 * the other site, and a description that says so. Links to ORIGIN and links that already
 * choose a target stay as they are.
 */
export function openExternalLinks(html: string, origin: string): string {
    const own = new URL(origin).host;

    return html.replace(anchor, (tag: string, before: string, href: string, after: string) => {
        const attributes = `${before}${after}`;

        if (/\btarget=/.test(attributes) || hostOf(href) === own) {
            return tag;
        }

        const rel = /\brel="([^"]*)"/.exec(attributes);
        const merged = rel ? tag.replace(rel[0], `rel="${rel[1]} noopener noreferrer"`) : tag;
        const added = `${rel ? '' : ' rel="noopener noreferrer"'} target="_blank" aria-describedby="${newTabNote}"`;

        return merged.replace(/>$/, `${added}>`);
    });
}

function hostOf(href: string): string | undefined {
    try {
        return new URL(href).host;
    } catch {
        return undefined;
    }
}
