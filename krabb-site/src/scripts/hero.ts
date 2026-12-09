/**
 * Swaps the flat hero mark for the 3D one where the device can afford it, after the page
 * is idle, so it never competes with first paint.
 */
interface Connection {
    saveData?: boolean;
}

interface Device {
    connection?: Connection;
    deviceMemory?: number;
}

function affordable(): boolean {
    const device = navigator as Navigator & Device;
    const memory = device.deviceMemory ?? 4;

    return window.innerWidth >= 1024
        && !matchMedia('(prefers-reduced-motion: reduce)').matches
        && device.connection?.saveData !== true
        && memory >= 4
        && 'WebGL2RenderingContext' in window;
}

function start(): void {
    const host = document.querySelector<HTMLElement>('[data-hero]');

    if (!host || !affordable()) {
        return;
    }

    void import('./k3d/k3d.ts').then(({ mount }) => mount(host)).catch(() => undefined);
}

// Safari has no requestIdleCallback; a short timeout after load is close enough there.
const idle = (task: () => void): void => {
    if ('requestIdleCallback' in window) {
        requestIdleCallback(task, { timeout: 4000 });
    } else {
        setTimeout(task, 200);
    }
};

if (document.readyState === 'complete') {
    idle(start);
} else {
    window.addEventListener('load', () => idle(start), { once: true });
}

export {};
