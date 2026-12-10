import { test } from '@playwright/test';

import { pageTypes, themes } from './pages.ts';

/**
 * Reports how much of each page's CSS goes unused, across page types, widths and themes.
 * Hover, print and reduced-motion rules never apply here, so this is a report to review,
 * not a gate.
 */
test('CSS coverage report', async ({ browser }, info) => {
    test.setTimeout(180_000);

    const used = new Map<string, { text: string; ranges: Set<string> }>();

    for (const theme of themes) {
        for (const width of [390, 1440]) {
            const context = await browser.newContext({ viewport: { width, height: 900 }, colorScheme: theme });
            const page = await context.newPage();

            for (const path of Object.values(pageTypes)) {
                await page.coverage.startCSSCoverage();
                await page.goto(path);
                await page.mouse.wheel(0, 4000);

                for (const entry of await page.coverage.stopCSSCoverage()) {
                    const key = entry.text ?? entry.url;
                    const record = used.get(key) ?? { text: entry.text ?? '', ranges: new Set<string>() };

                    entry.ranges.forEach((range) => record.ranges.add(`${range.start}:${range.end}`));
                    used.set(key, record);
                }
            }

            await context.close();
        }
    }

    let total = 0;
    let covered = 0;

    for (const { text, ranges } of used.values()) {
        const hit = new Uint8Array(text.length);

        for (const range of ranges) {
            const [start, end] = range.split(':').map(Number) as [number, number];

            hit.fill(1, start, end);
        }

        total += text.length;
        covered += hit.reduce((sum, value) => sum + value, 0);
    }

    const report = `CSS used across page types, widths and themes: ${((covered / Math.max(total, 1)) * 100).toFixed(1)}% of ${total} bytes in ${used.size} sheets.`;

    console.log(report);
    await info.attach('css-coverage', { body: report, contentType: 'text/plain' });
});
