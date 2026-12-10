import AxeBuilder from '@axe-core/playwright';
import { expect, test } from '@playwright/test';

import { pageTypes, themes } from './pages.ts';

for (const theme of themes) {
    for (const [name, path] of Object.entries(pageTypes)) {
        test(`axe finds nothing on ${name} in ${theme}`, async ({ page }) => {
            await page.emulateMedia({ colorScheme: theme, reducedMotion: 'reduce' });
            await page.goto(path);

            const results = await new AxeBuilder({ page })
                .withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa', 'best-practice'])
                .analyze();

            expect(results.violations.map((violation) => `${violation.id}: ${violation.nodes.map((node) => node.target.join(' ')).join(', ')}`)).toEqual([]);
        });
    }
}

test('every page has one h1 and no skipped heading levels', async ({ page }) => {
    for (const path of Object.values(pageTypes)) {
        await page.goto(path);

        const levels = await page.locator('main :is(h1, h2, h3, h4, h5, h6)').evaluateAll((nodes) =>
            nodes.map((node) => Number(node.tagName.slice(1))));

        expect(levels.filter((level) => level === 1), path).toHaveLength(1);

        for (let index = 1; index < levels.length; index += 1) {
            expect(levels[index]! - levels[index - 1]!, `${path} heading ${index}`).toBeLessThanOrEqual(1);
        }
    }
});

test('the skip link is the first focusable element', async ({ page }) => {
    await page.goto('/');
    await page.keyboard.press('Tab');

    await expect(page.locator(':focus')).toHaveText('Skip to content');
});
