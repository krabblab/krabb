import { writeFileSync } from 'node:fs';
import { resolve } from 'node:path';

import { domainSet, site } from '../site.config.ts';

/** GitHub Pages reads the custom domain from a CNAME file at the site root. */
if (domainSet) {
    writeFileSync(resolve(import.meta.dirname, '..', 'dist', 'CNAME'), `${new URL(site.url).host}\n`);
    console.log(`cname: ${new URL(site.url).host}.`);
} else {
    console.warn('cname: site.url is still https://[DOMAIN], so no CNAME was written.');
}
