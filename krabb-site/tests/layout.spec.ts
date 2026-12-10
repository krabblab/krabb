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

                // Code blocks, tables, the marquee and the showreel tabs scroll inside their own boxes; nothing else may stick out.
                const contained = 'pre, .table, .marquee, .cmd, .reel-tabs';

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

test('even grids end on whole rows at every width', async ({ page }) => {
    for (const path of ['/', '/mascot/', '/covers/']) {
        await page.goto(path);

        for (let width = 320; width <= 1600; width += 40) {
            await page.setViewportSize({ width, height: 900 });

            const uneven = await page.evaluate(() => [...document.querySelectorAll('.grid-4, .grid-3')].flatMap((grid) => {
                const rows = new Map<number, number>();

                // offsetTop ignores the entrance transforms that move items while they animate.
                for (const item of grid.children as HTMLCollectionOf<HTMLElement>) {
                    const top = item.offsetTop;

                    rows.set(top, (rows.get(top) ?? 0) + 1);
                }

                const counts = [...rows.values()];

                return counts.at(-1) === counts[0] ? [] : [`${grid.className}: ${counts.join('+')}`];
            }));

            expect(uneven, `${path} at ${width}px`).toEqual([]);
        }
    }
});

test('capability descriptions sit on their card, not on a block of their own', async ({ page }) => {
    await page.goto('/');

    // A selector list that loses one member can glue its neighbour onto another rule's background.
    const backgrounds = await page.locator('.cap-desc').evaluateAll((nodes) => nodes.map((node) => getComputedStyle(node).backgroundColor));

    expect(backgrounds.length).toBeGreaterThan(0);
    expect(new Set(backgrounds)).toEqual(new Set(['rgba(0, 0, 0, 0)']));
});
