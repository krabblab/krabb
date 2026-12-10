/** Marks the section being read in "On This Page". */
const links = new Map<string, HTMLAnchorElement>();

for (const link of document.querySelectorAll<HTMLAnchorElement>('[data-toc]')) {
    links.set(link.dataset['toc'] ?? '', link);
}

const headings = [...links.keys()]
    .map((id) => document.getElementById(id))
    .filter((heading): heading is HTMLElement => heading !== null);

const visible = new Set<string>();

function mark(): void {
    const current = headings.find((heading) => visible.has(heading.id));

    if (!current) {
        return;
    }

    for (const [id, link] of links) {
        link.classList.toggle('on', id === current.id);
    }
}

const observer = new IntersectionObserver((entries) => {
    for (const entry of entries) {
        if (entry.isIntersecting) {
            visible.add(entry.target.id);
        } else {
            visible.delete(entry.target.id);
        }
    }

    mark();
}, { rootMargin: '-80px 0px -55% 0px' });

// Observing every heading measures the whole page, so it waits until the first load is done
// and the main thread is free; the mark is not needed before the reader scrolls.
function observe(): void {
    for (const heading of headings) {
        observer.observe(heading);
    }
}

if ('requestIdleCallback' in window) {
    requestIdleCallback(observe, { timeout: 2000 });
} else {
    setTimeout(observe, 200);
}

export {};
