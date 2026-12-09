import { expect, test } from '@playwright/test';

import { pageTypes, widths } from './pages.ts';

for (const width of widths) {
    for (const [name, path] of Object.entries(pageTypes)) {
        test(`${name} does not scroll sideways at ${width} px`, async ({ page }) => {
            await page.setViewportSize({ width, height: 900 });
            await page.emulateMedia({ reducedMotion: 'reduce' });
            await page.goto(path);

            const overflow = await page.evaluate(() => {
                const root = document.documentElement;
                const limit = root.clientWidth;

                // Code blocks, tables and the marquee scroll inside their own boxes; nothing else may stick out.
                const contained = 'pre, .table, .marquee, .cmd';

                const offenders = [...document.querySelectorAll<HTMLElement>('body *')]
                    .filter((node) => !node.closest(contained) && node.getClientRects().length > 0)
                    .filter((node) => {
                        const box = node.getBoundingClientRect();

                        return box.width > 0 && (box.right > limit + 1 || box.left < -1);
                    })
                    .map((node) => `${node.tagName.toLowerCase()}.${[...node.classList].join('.')}`);

                return { scroll: root.scrollWidth - root.clientWidth, offenders: offenders.slice(0, 5) };
            });

            expect(overflow.scroll).toBeLessThanOrEqual(0);
            expect(overflow.offenders).toEqual([]);
        });
    }
}
