import { test } from '@playwright/test';

import { pageTypes, themes } from './pages.ts';

/** Screenshots of every page type for review; they are artifacts, never committed. */
for (const width of [390, 1440]) {
    for (const theme of themes) {
        for (const [name, path] of Object.entries(pageTypes)) {
            test(`screenshot ${name} at ${width} in ${theme}`, async ({ page }, info) => {
                await page.setViewportSize({ width, height: 900 });
                await page.emulateMedia({ colorScheme: theme, reducedMotion: 'reduce' });
                await page.goto(path);

                const shot = await page.screenshot({ fullPage: true });

                await info.attach(`${name}-${width}-${theme}`, { body: shot, contentType: 'image/png' });
            });
        }
    }
}
