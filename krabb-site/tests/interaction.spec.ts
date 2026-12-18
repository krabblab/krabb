import { expect, test } from '@playwright/test';

test.describe('keyboard', () => {
    test('tabs through the header in order', async ({ page }) => {
        await page.setViewportSize({ width: 1440, height: 900 });
        await page.goto('/');

        const names: string[] = [];

        for (let step = 0; step < 9; step += 1) {
            await page.keyboard.press('Tab');
            names.push(await page.evaluate(() => {
                const node = document.activeElement as HTMLElement;

                return node.getAttribute('aria-label') ?? node.textContent?.trim() ?? '';
            }));
        }

        expect(names).toEqual([
            'Skip to content', 'Krabb home', 'Docs', 'Blog', 'Plugins', 'Roadmap',
            'System theme', 'Light theme', 'Dark theme',
        ]);
    });

    test('opens and closes the docs drawer, trapping focus', async ({ page }) => {
        await page.setViewportSize({ width: 390, height: 800 });
        await page.goto('/docs/workflows/');

        const menu = page.locator('[data-drawer-open]');
        const drawer = page.locator('[data-drawer]');

        await menu.focus();
        await page.keyboard.press('Enter');
        await expect(drawer).toBeVisible();
        await expect(drawer).toHaveAttribute('aria-modal', 'true');

        for (let step = 0; step < 40; step += 1) {
            await page.keyboard.press('Tab');

            const inside = await page.evaluate(() => Boolean(document.activeElement?.closest('[data-drawer]')));

            expect(inside).toBe(true);
        }

        await page.keyboard.press('Escape');
        await expect(drawer).toBeHidden();
        await expect(menu).toBeFocused();
    });

    test('closes the menu sheet when a link to this page is tapped', async ({ page }) => {
        await page.setViewportSize({ width: 390, height: 800 });
        await page.goto('/');

        const sheet = page.locator('#site-menu');

        await page.locator('.burger').click();
        await expect(sheet).toBeVisible();

        await sheet.getByRole('link', { name: 'Plugins' }).click();
        await expect(sheet).toBeHidden();
        await expect(page).toHaveURL(/#capabilities$/);
    });

    test('holds the page still while the menu sheet or docs drawer is open', async ({ page }) => {
        await page.setViewportSize({ width: 390, height: 800 });

        const overflow = () => page.evaluate(() => getComputedStyle(document.documentElement).overflowY);

        await page.goto('/');
        await page.locator('.burger').click();
        await expect(page.locator('#site-menu')).toBeVisible();
        expect(await overflow()).toBe('hidden');
        await expect(page.locator('.scrollbar')).toBeHidden();

        await page.keyboard.press('Escape');
        await expect(page.locator('#site-menu')).toBeHidden();
        expect(await overflow()).not.toBe('hidden');
        await expect(page.locator('.scrollbar')).toBeVisible();

        await page.goto('/docs/workflows/');
        await page.locator('[data-drawer-open]').click();
        await expect(page.locator('[data-drawer]')).toBeVisible();
        expect(await overflow()).toBe('hidden');
    });

    test('switches the docs version with the keyboard', async ({ page }) => {
        await page.goto('/docs/workflows/');

        const button = page.locator('[data-ver-button]');

        await button.focus();
        await page.keyboard.press('ArrowDown');
        await expect(page.locator('[data-ver-list]')).toBeFocused();
        await page.keyboard.press('End');
        await page.keyboard.press('Enter');

        await expect(page).toHaveURL(/\/docs\/next\/workflows\/$/);
        await expect(page.getByText('You are reading')).toBeVisible();
    });

    test('copies the install command and announces it', async ({ page, context }) => {
        await context.grantPermissions(['clipboard-read', 'clipboard-write']);
        await page.goto('/');
        await page.locator('#hero-install-unix').click();

        const copy = page.locator('#hero-install-unix-panel button[data-copy]');

        await copy.focus();
        await page.keyboard.press('Enter');

        await expect(copy).toHaveAttribute('data-done');
        await expect(copy.locator('.icon-done')).toBeVisible();
        await expect(page.locator('#announcer')).toHaveText('Copied');
        expect(await page.evaluate(() => navigator.clipboard.readText())).toContain('install.sh | sh');
    });

    test('copies the Windows command from the Windows tab', async ({ page, context }) => {
        await context.grantPermissions(['clipboard-read', 'clipboard-write']);
        await page.goto('/');
        await page.locator('#hero-install-win').click();
        await page.locator('#hero-install-win-panel button[data-copy]').click();

        await expect.poll(() => page.evaluate(() => navigator.clipboard.readText())).toContain('install.ps1 | iex');
    });

    test('the package managers tab offers Homebrew outside Windows', async ({ page }) => {
        await page.addInitScript(() => {
            Object.defineProperty(navigator, 'platform', { get: () => 'Linux x86_64' });
            Object.defineProperty(navigator, 'userAgentData', { get: () => ({ platform: 'Linux' }) });
        });
        await page.goto('/');
        await page.locator('#hero-install-packages').click();

        await expect(page.locator('#hero-install-packages-panel .cmd')).toContainText('brew install krabblab/krabb/krabb');
    });

    test('the package managers tab offers winget on Windows', async ({ page }) => {
        await page.addInitScript(() => {
            Object.defineProperty(navigator, 'platform', { get: () => 'Win32' });
            Object.defineProperty(navigator, 'userAgentData', { get: () => ({ platform: 'Windows' }) });
        });
        await page.goto('/');
        await page.locator('#hero-install-packages').click();

        await expect(page.locator('#hero-install-packages-panel .cmd')).toHaveText('winget install Krabblab.Krabb');
    });

    test('copies the command that fetches the agent setup prompt', async ({ page, context, request }) => {
        await context.grantPermissions(['clipboard-read', 'clipboard-write']);
        await page.addInitScript(() => {
            Object.defineProperty(navigator, 'platform', { get: () => 'Linux x86_64' });
            Object.defineProperty(navigator, 'userAgentData', { get: () => ({ platform: 'Linux' }) });
        });
        await page.goto('/');
        await page.locator('#hero-install-agent').click();
        await page.locator('#hero-install-agent-panel button[data-copy]').click();

        await expect.poll(() => page.evaluate(() => navigator.clipboard.readText())).toBe('curl -fsSL https://krabb.sh/agents.txt');

        const prompt = await request.get('/agents.txt');

        expect(await prompt.text()).toContain('Install and set up Krabb');
    });

    test('copies the PowerShell block from a docs Windows tab', async ({ page, context }) => {
        await context.grantPermissions(['clipboard-read', 'clipboard-write']);
        await page.goto('/docs/workflows/');

        const tabs = page.locator('[data-tabs]').first();

        await tabs.getByRole('tab', { name: 'Windows' }).click();
        await tabs.locator('button[data-copy]').click();

        await expect.poll(() => page.evaluate(() => navigator.clipboard.readText())).toContain('irm ');
    });

    test('Windows visitors land on the Windows tab', async ({ page }) => {
        await page.addInitScript(() => {
            Object.defineProperty(navigator, 'platform', { get: () => 'Win32' });
            Object.defineProperty(navigator, 'userAgentData', { get: () => ({ platform: 'Windows' }) });
        });
        await page.goto('/');

        await expect(page.locator('#hero-install-win')).toHaveAttribute('aria-selected', 'true');
        await expect(page.locator('#hero-install-win-panel')).toBeVisible();
        await expect(page.locator('#hero-install-unix-panel')).toBeHidden();
        await expect(page.locator('#hero-install-agent-panel .cmd')).toHaveText('irm https://krabb.sh/agents.txt');
    });

    test('macOS and Linux visitors land on the Linux / macOS tab', async ({ page }) => {
        await page.addInitScript(() => {
            Object.defineProperty(navigator, 'platform', { get: () => 'MacIntel' });
            Object.defineProperty(navigator, 'userAgentData', { get: () => ({ platform: 'macOS' }) });
        });
        await page.goto('/');

        await expect(page.locator('#hero-install-unix')).toHaveAttribute('aria-selected', 'true');
        await expect(page.locator('#hero-install-unix-panel')).toBeVisible();
    });

    test('install commands wrap instead of scrolling sideways', async ({ page }) => {
        for (const width of [320, 1440]) {
            await page.setViewportSize({ width, height: 900 });
            await page.goto('/');

            const command = page.locator('#hero-install-unix-panel .cmd');
            const overflow = await command.evaluate((node) => node.scrollWidth - node.clientWidth);

            expect(overflow).toBeLessThanOrEqual(0);
        }
    });

    test('the init demo plays once reached and hands the choices to the reader', async ({ page }) => {
        await page.goto('/');

        const demo = page.locator('[data-init-demo]');
        const log = demo.locator('.init-log');

        await demo.scrollIntoViewIfNeeded();
        await expect(log.locator('.opt').first()).toBeVisible({ timeout: 10_000 });

        await log.click({ position: { x: 5, y: 5 } });
        await page.keyboard.press('ArrowDown');
        await page.keyboard.press('ArrowDown');
        await page.keyboard.press('Enter');

        await expect(log).toContainText('› Gemini');
        await expect(log).toContainText('Installed gemini provider.');
        await expect(log).toContainText('How much may Krabb do without asking?', { timeout: 10_000 });

        // Taken over, it waits for the reader instead of choosing for them.
        await page.waitForTimeout(3000);
        await expect(log.locator('.opt')).toHaveCount(5);
    });

    test('the showreel plays its cases and lets the reader pick one', async ({ page }) => {
        test.setTimeout(60_000);
        await page.goto('/');

        const reel = page.locator('[data-reel]');

        await reel.scrollIntoViewIfNeeded();
        await page.mouse.move(1, 1);
        await expect(reel.getByRole('tab', { name: 'Intelligence' })).toHaveAttribute('aria-selected', 'true');

        // Left alone, it moves on to the next case by itself.
        await expect(reel.getByRole('tab', { name: 'Channels' })).toHaveAttribute('aria-selected', 'true', { timeout: 15_000 });

        // A clicked tab and a pointer resting on the stage do not stop it: only the pause does.
        await reel.getByRole('tab', { name: 'Roles' }).click();
        await reel.getByRole('tabpanel', { name: 'Roles' }).hover();
        await expect(reel.getByRole('tab', { name: 'Durable' })).toHaveAttribute('aria-selected', 'true', { timeout: 15_000 });
        await expect(reel.getByRole('tabpanel', { name: 'Durable' })).toContainText('Task resumed');

        await reel.getByRole('tab', { name: 'Durable' }).focus();
        await page.keyboard.press('ArrowRight');
        await expect(reel.getByRole('tab', { name: 'Intelligence' })).toBeFocused();
        await expect(reel.getByRole('tab', { name: 'Intelligence' })).toHaveAttribute('aria-selected', 'true');

        // Paused, it stays on its case even with the pointer and focus elsewhere.
        await reel.getByRole('button', { name: 'Pause the showcase' }).click();
        await expect(reel.getByRole('button', { name: 'Play the showcase' })).toBeVisible();
        await page.mouse.move(1, 1);
        await page.locator('body').focus();
        await page.waitForTimeout(12_000);
        await expect(reel.getByRole('tab', { name: 'Intelligence' })).toHaveAttribute('aria-selected', 'true');
    });

    test('platform tabs follow the WAI-ARIA tabs pattern', async ({ page }) => {
        await page.goto('/');

        const unix = page.locator('#hero-install-unix');
        const windows = page.locator('#hero-install-win');

        await unix.focus();
        await page.keyboard.press('ArrowRight');

        await expect(windows).toBeFocused();
        await expect(windows).toHaveAttribute('aria-selected', 'true');
        await expect(page.locator('#hero-install-win-panel')).toBeVisible();
        await expect(page.locator('#hero-install-unix-panel')).toBeHidden();
    });
});

test.describe('theme', () => {
    test('applies a stored choice before first paint', async ({ page }) => {
        await page.addInitScript(() => localStorage.setItem('krabb-theme', 'dark'));
        await page.emulateMedia({ colorScheme: 'light' });

        // The class must already be set when the first stylesheet could paint.
        await page.addInitScript(() => {
            document.addEventListener('readystatechange', () => {
                (window as unknown as { early: string }).early ??= document.documentElement.className;
            }, { once: true });
        });

        await page.goto('/');

        expect(await page.evaluate(() => (window as unknown as { early: string }).early)).toContain('k-dark');
        await expect(page.locator('[data-theme="dark"]').first()).toHaveAttribute('aria-pressed', 'true');
    });

    test('follows the system in System mode', async ({ page }) => {
        await page.emulateMedia({ colorScheme: 'light' });
        await page.goto('/');

        const background = (): Promise<string> => page.evaluate(() => getComputedStyle(document.body).backgroundColor);

        expect(await background()).toBe('rgb(244, 241, 236)');
        await page.emulateMedia({ colorScheme: 'dark' });
        await expect.poll(background).toBe('rgb(30, 35, 39)');
    });

    test('switches and remembers a theme', async ({ page }) => {
        await page.emulateMedia({ colorScheme: 'dark' });
        await page.goto('/');
        await page.locator('[data-theme="light"]').first().click();

        await expect(page.locator('html')).toHaveClass(/k-light/);
        await page.reload();
        await expect(page.locator('html')).toHaveClass(/k-light/);
    });
});

test.describe('motion', () => {
    for (const path of ['/', '/blog/welcome-krabb/', '/docs/workflows/', '/mascot/']) {
        test(`reduced motion leaves nothing running on ${path}`, async ({ page }) => {
            await page.emulateMedia({ reducedMotion: 'reduce' });
            await page.goto(path);
            await page.mouse.wheel(0, 1200);

            const running = await page.evaluate(() =>
                document.getAnimations().filter((animation) => animation.playState === 'running').length);

            expect(running).toBe(0);
        });
    }
});

test.describe('without JavaScript', () => {
    test.use({ javaScriptEnabled: false });

    test('the home page shows both install commands and its navigation', async ({ page }) => {
        await page.goto('/');

        await expect(page.getByRole('heading', { level: 1 })).toContainText('Own Your');
        await expect(page.getByText('install.sh | sh')).toBeVisible();
        await expect(page.getByText('install.ps1 | iex')).toBeVisible();
        await expect(page.getByRole('navigation', { name: 'Main' })).toBeVisible();
    });

    test('a post renders its content', async ({ page }) => {
        await page.goto('/blog/welcome-krabb/');

        await expect(page.getByRole('heading', { name: 'What Ships' })).toBeVisible();
        await expect(page.getByRole('link', { name: 'All Posts' })).toBeVisible();
    });

    test('a docs page keeps its sidebar visible on a phone', async ({ page }) => {
        await page.setViewportSize({ width: 390, height: 800 });
        await page.goto('/docs/workflows/');

        await expect(page.getByRole('navigation', { name: 'Guides', exact: true })).toBeVisible();
        await expect(page.getByRole('heading', { level: 1 })).toHaveText('Workflows');
    });
});
