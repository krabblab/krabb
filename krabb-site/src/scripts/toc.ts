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

for (const heading of headings) {
    observer.observe(heading);
}

export {};
