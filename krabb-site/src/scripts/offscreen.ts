/** Pauses looping animations while they are off screen, so an idle page costs no CPU. */
const observer = new IntersectionObserver((entries) => {
    for (const entry of entries) {
        entry.target.toggleAttribute('data-offscreen', !entry.isIntersecting);
    }
});

for (const node of document.querySelectorAll('[data-animate]')) {
    observer.observe(node);
}

export {};
