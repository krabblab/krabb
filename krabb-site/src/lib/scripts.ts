import { existsSync, readFileSync } from 'node:fs';
import { resolve } from 'node:path';

import type { APIRoute } from 'astro';

/** The empty line of each installer that takes the checked releases, and how it is filled. */
const LISTS: Record<string, { blank: string; filled: (list: string) => string }> = {
    'install.sh': { blank: "checked=''", filled: (list) => `checked='${list}'` },
    'install.ps1': { blank: '$checked = ""', filled: (list) => `$checked = "${list}"` },
};

/** Written by krabb-scripts/checked.py before a build in CI. */
const CHECKED = resolve(process.cwd(), '.cache/checked');

/** The releases with a valid proof of origin, one `version checksum` line each. */
function releases(): string {
    if (!existsSync(CHECKED)) {
        // Installers without the list install nothing, so such a site must never go out.
        if (process.env.CI) {
            throw new Error('Run krabb-scripts/checked.py into krabb-site/.cache/checked first.');
        }

        return '';
    }

    const list = readFileSync(CHECKED, 'utf8').trim();

    // The list becomes part of a script that people run.
    if (!/^(?:[0-9A-Za-z.-]+ [0-9a-f]{64}(?:\n|$))+$/.test(list)) {
        throw new Error('The list of checked releases is not one version and checksum per line.');
    }

    return list;
}

/**
 * Serves one of the repository's install scripts as built from main, so
 * `curl -fsSL https://krabb.sh/install.sh | sh` runs the same installer as the copy on GitHub,
 * with the releases it may install.
 */
export function script(name: string): APIRoute {
    let body = readFileSync(resolve(process.cwd(), '..', name), 'utf8');
    const list = LISTS[name];

    if (list) {
        const lines = body.split('\n');
        const at = lines.indexOf(list.blank);

        if (at < 0 || lines.lastIndexOf(list.blank) !== at) {
            throw new Error(`${name} needs exactly one line that is ${list.blank}.`);
        }

        lines[at] = list.filled(releases());
        body = lines.join('\n');
    }

    return () => new Response(body, { headers: { 'Content-Type': 'text/plain; charset=utf-8' } });
}
