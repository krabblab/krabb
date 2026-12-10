/**
 * Swaps the flat hero mark for the 3D one where the device can afford it. Everything else
 * keeps the flat SVG: phones, reduced motion, Save-Data, small memory, and no WebGL2.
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

// Right after the first paint, so the 3D is ready by the time the mark finishes drawing.
requestAnimationFrame(() => setTimeout(start));

export {};
