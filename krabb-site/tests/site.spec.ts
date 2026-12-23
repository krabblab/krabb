import { readFileSync } from 'node:fs';

import { expect, test } from '@playwright/test';

test.describe('docs', () => {
    test('the docs home shows the latest stable guides', async ({ page }) => {
        await page.goto('/docs/');

        await expect(page.getByRole('heading', { level: 1 })).toHaveText('Documentation');
        await expect(page.locator('#version-current')).toHaveText(/^v\d+\.\d+$/);
        await expect(page.getByText('You are reading')).toHaveCount(0);
    });

    test('Next shows its banner, is not indexed, and switches back to the latest', async ({ page }) => {
        await page.goto('/docs/next/workflows/');

        await expect(page.getByText('the docs for the coming release')).toBeVisible();
        await expect(page.locator('meta[name="robots"]')).toHaveAttribute('content', 'noindex');
        await page.getByRole('link', { name: /^Switch to v/ }).click();
        await expect(page).toHaveURL(/\/docs\/workflows\/$/);
    });

    test('Get Started opens the installation guide, first after the docs overview', async ({ page }) => {
        await page.setViewportSize({ width: 1440, height: 900 });
        await page.goto('/');
        await page.getByRole('link', { name: 'Get Started' }).first().click();

        await expect(page).toHaveURL(/\/docs\/installation\/$/);
        await expect(page.getByRole('heading', { level: 1 })).toHaveText('Installation');

        const guides = page.getByRole('navigation', { name: 'Guides' }).getByRole('link');

        await expect(guides.nth(0)).toHaveText('Overview');
        await expect(guides.nth(1)).toHaveText('Installation');
    });

    test('the latest version also answers at its own prefix', async ({ page }) => {
        const response = await page.goto('/docs/v0.1/workflows/');

        expect(response?.ok()).toBe(true);
        await expect(page).toHaveURL(/\/docs\/workflows\/$/);
    });

    test('every guide builds as its original Markdown too', async ({ request }) => {
        const response = await request.get('/docs/workflows.md');

        expect(response.ok()).toBe(true);
        expect(await response.text()).toMatch(/^# Workflows/);
    });

    test('a version without the guide opens its home and says so', async ({ page }) => {
        await page.goto('/docs/?missing=nothing');

        await expect(page.locator('[data-missing-notice]')).toBeVisible();
    });
});

test.describe('search', () => {
    test('finds a phrase from a guide', async ({ page }) => {
        await page.goto('/docs/workflows/');
        await page.keyboard.press('Control+K');

        const input = page.locator('[data-palette] [data-search-input]');

        await input.fill('checksum');
        await expect(page.locator('[data-search-hits] a').first()).toBeVisible();
        expect(await page.locator('[data-search-hits] a').first().getAttribute('href')).toMatch(/^\/docs\//);
    });

    test('searches the docs only, never the blog', async ({ page }) => {
        await page.goto('/docs/workflows/');
        await page.keyboard.press('Control+K');
        await page.locator('[data-palette] [data-search-input]').fill('Soft Shell');
        await expect(page.locator('[data-palette] [data-search-hits] a, [data-palette] [data-search-none-text]').first()).toBeVisible();

        const hrefs = await page.locator('[data-palette] [data-search-hits] a').evaluateAll((links) =>
            links.map((link) => link.getAttribute('href') ?? ''));

        expect(hrefs.filter((href) => !href.startsWith('/docs/'))).toEqual([]);
    });

    test('clears the search with its button, then Escape clears and closes', async ({ page }) => {
        await page.goto('/docs/');
        await page.keyboard.press('Control+K');

        const palette = page.locator('[data-palette]');
        const input = palette.locator('[data-search-input]');
        const clear = palette.locator('[data-search-clear]');

        await expect(clear).toBeHidden();
        await input.fill('checksum');
        await clear.click();
        await expect(input).toHaveValue('');
        await expect(input).toBeFocused();
        await expect(clear).toBeHidden();

        await input.fill('checksum');
        await page.keyboard.press('Escape');
        await expect(input).toHaveValue('');
        await expect(palette).toBeVisible();

        await page.keyboard.press('Escape');
        await expect(palette).toBeHidden();
    });

    test('keeps results to the page version', async ({ page }) => {
        await page.goto('/docs/next/workflows/');
        await page.keyboard.press('Control+K');
        await page.locator('[data-palette] [data-search-input]').fill('checksum');
        await expect(page.locator('[data-search-hits] a').first()).toBeVisible();

        const hrefs = await page.locator('[data-search-hits] a').evaluateAll((links) =>
            links.map((link) => link.getAttribute('href') ?? ''));

        expect(hrefs.length).toBeGreaterThan(0);
        expect(hrefs.filter((href) => href.startsWith('/docs/') && !href.startsWith('/docs/next/'))).toEqual([]);
    });

    test('shows the empty state', async ({ page }) => {
        await page.goto('/docs/');
        await page.keyboard.press('Control+K');
        await page.locator('[data-palette] [data-search-input]').fill('zzqxjv');

        await expect(page.getByText('No results for “zzqxjv”.')).toBeVisible();
    });

    test('shows an error when the index cannot load', async ({ page }) => {
        await page.route('**/pagefind/**', (route) => route.abort());
        await page.goto('/docs/');
        await page.keyboard.press('Control+K');
        await page.locator('[data-palette] [data-search-input]').fill('krabb');

        await expect(page.getByText('Search could not load.')).toBeVisible();
    });

    test('the docs open search as a palette with the platform shortcut', async ({ page }) => {
        await page.addInitScript(() => Object.defineProperty(navigator, 'userAgentData', { get: () => ({ platform: 'macOS' }) }));
        await page.goto('/docs/');

        const opener = page.locator('[data-palette-open]');
        const palette = page.locator('[data-palette]');

        await expect(opener.locator('[data-modifier]')).toHaveText('⌘');
        await expect(palette).toBeHidden();

        await page.keyboard.press('Meta+K');
        await expect(palette).toBeVisible();
        await expect(palette.locator('[data-search-input]')).toBeFocused();

        await page.keyboard.press('Escape');
        await expect(palette).toBeHidden();

        await opener.click();
        await expect(palette).toBeVisible();
        await palette.locator('[data-palette-close]').click();
        await expect(palette).toBeHidden();
    });

    test('shows Ctrl K outside the Mac', async ({ page }) => {
        await page.addInitScript(() => Object.defineProperty(navigator, 'userAgentData', { get: () => ({ platform: 'Windows' }) }));
        await page.goto('/docs/');

        await expect(page.locator('[data-palette-open] [data-modifier]')).toHaveText('Ctrl');
    });

    test('loads nothing until someone searches', async ({ page }) => {
        const requests: string[] = [];

        page.on('request', (request) => requests.push(request.url()));
        await page.goto('/docs/');

        expect(requests.filter((url) => url.includes('/pagefind/'))).toEqual([]);
    });
});

test.describe('external links', () => {
    test('open other sites in a new tab and keep this site in the same tab', async ({ page }) => {
        await page.goto('/');

        const github = page.locator('header a[href^="https://github.com/"]').first();

        await expect(github).toHaveAttribute('target', '_blank');
        await expect(github).toHaveAttribute('rel', /noopener/);
        await expect(github).toHaveAccessibleDescription('Opens in a new tab');
        await expect(page.locator('header a[href="/blog/"]').first()).not.toHaveAttribute('target', /.*/);
    });
});

test.describe('hero mark', () => {
    test('leaves the mark out of one-column heroes and loads no 3D there', async ({ page }) => {
        for (const width of [390, 800]) {
            await page.setViewportSize({ width, height: 800 });
            await page.goto('/');
            await page.waitForTimeout(1500);

            await expect(page.locator('canvas.hero-3d')).toHaveCount(0);
            await expect(page.locator('.hero-mark')).toBeHidden();
        }
    });

    test('stays flat with reduced motion', async ({ page }) => {
        await page.emulateMedia({ reducedMotion: 'reduce' });
        await page.goto('/');
        await page.waitForTimeout(1500);

        await expect(page.locator('canvas.hero-3d')).toHaveCount(0);
        await expect(page.locator('.hero-mark')).toBeVisible();
    });

    test('never shifts the layout when the 3D mark arrives', async ({ browser }) => {
        const context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
        const page = await context.newPage();

        await page.addInitScript(() => {
            (window as unknown as { shift: number }).shift = 0;

            new PerformanceObserver((list) => {
                for (const entry of list.getEntries() as (PerformanceEntry & { value: number })[]) {
                    (window as unknown as { shift: number }).shift += entry.value;
                }
            }).observe({ type: 'layout-shift', buffered: true });
        });

        await page.goto('/');
        await page.waitForTimeout(3000);

        const webgl = await page.evaluate(() => Boolean(document.createElement('canvas').getContext('webgl2')));

        if (webgl) {
            await expect(page.locator('canvas.hero-3d')).toHaveCount(1);
        }

        expect(await page.evaluate(() => (window as unknown as { shift: number }).shift)).toBe(0);
        await context.close();
    });
});

test.describe('compatibility', () => {
    test('the page shows every row of COMPATIBILITY.md, and ticks only checked ones', async ({ page }) => {
        const source = readFileSync(new URL('../../COMPATIBILITY.md', import.meta.url), 'utf8');
        const ticks = source.split('\n').filter((line) => line.startsWith('|')).join('\n');

        await page.goto('/compatibility/');

        await expect(page.getByRole('heading', { level: 1 })).toHaveText('Compatibility');
        await expect(page.getByRole('cell', { name: 'Yes' })).toHaveCount(ticks.split('[x]').length - 1);
        await expect(page.getByRole('cell', { name: 'Not yet' })).toHaveCount(ticks.split('[ ]').length - 1);
        await expect(page.getByText('[x]')).toHaveCount(0);
    });
});
