import { defineConfig, devices } from '@playwright/test';

const port = 4322;

export default defineConfig({
    testDir: 'tests',
    fullyParallel: true,
    forbidOnly: Boolean(process.env['CI']),
    retries: process.env['CI'] ? 1 : 0,
    workers: process.env['CI'] ? 2 : 3,
    reporter: process.env['CI'] ? [['github'], ['html', { open: 'never' }]] : 'list',

    use: {
        baseURL: `http://localhost:${port}`,
        trace: 'retain-on-failure',
        // Local runs may point at an installed Chromium instead of downloading one.
        ...(process.env['CHROME_PATH'] ? { launchOptions: { executablePath: process.env['CHROME_PATH'] } } : {}),
    },

    projects: [{ name: 'chromium', use: { ...devices['Desktop Chrome'] } }],

    webServer: {
        command: `node tests/server.ts ${port}`,
        url: `http://localhost:${port}/`,
        reuseExistingServer: !process.env['CI'],
    },
});
