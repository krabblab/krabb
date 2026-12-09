/** Starts a terminal's typing animation the first time it scrolls into view. */
const observer = new IntersectionObserver((entries) => {
    for (const entry of entries) {
        if (entry.isIntersecting) {
            entry.target.classList.add('on');
            observer.unobserve(entry.target);
        }
    }
}, { threshold: 0.35 });

for (const node of document.querySelectorAll('[data-typing]')) {
    observer.observe(node);
}

export {};
