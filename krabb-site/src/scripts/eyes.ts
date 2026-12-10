/** Pupils that follow the pointer, on devices with a fine pointer and motion allowed. */
const fine = matchMedia('(pointer: fine)').matches;
const calm = matchMedia('(prefers-reduced-motion: reduce)').matches;
const reach = 4;

if (fine && !calm) {
    let frame = 0;
    let x = 0;
    let y = 0;

    const update = (): void => {
        frame = 0;

        for (const pinch of document.querySelectorAll<HTMLElement>('.pinch:not([data-offscreen])')) {
            const box = pinch.getBoundingClientRect();
            const dx = x - (box.left + box.width / 2);
            const dy = y - (box.top + box.height * 0.3);
            const distance = Math.hypot(dx, dy) || 1;
            const pull = Math.min(1, distance / 280) * reach;

            pinch.style.setProperty('--ex', `${((dx / distance) * pull).toFixed(2)}px`);
            pinch.style.setProperty('--ey', `${((dy / distance) * pull).toFixed(2)}px`);
        }
    };

    window.addEventListener('pointermove', (event) => {
        x = event.clientX;
        y = event.clientY;
        frame ||= requestAnimationFrame(update);
    }, { passive: true });
}

export {};
