/** Pauses looping animations while they are off screen, so an idle page costs no CPU. */
const observer = new IntersectionObserver((entries) => {
    for (const entry of entries) {
        entry.target.toggleAttribute('data-offscreen', !entry.isIntersecting);

        // SVG animations ignore CSS play state, so their clocks are paused directly.
        for (const svg of entry.target.querySelectorAll('svg')) {
            if (entry.isIntersecting) {
                svg.unpauseAnimations();
            } else {
                svg.pauseAnimations();
            }
        }
    }
});

for (const node of document.querySelectorAll('[data-animate]')) {
    observer.observe(node);
}

export {};
