/**
 * Calls back once for each node when the reader has really reached it: most of it on screen,
 * or half the screen for a node taller than that. Starting earlier would play an animation
 * while it is still at the bottom edge, where nobody watches it.
 */
export function onSeen(nodes: Iterable<Element>, callback: (node: Element) => void): void {
    const observer = new IntersectionObserver((entries) => {
        for (const entry of entries) {
            const most = entry.intersectionRatio >= 0.6;
            const fills = entry.intersectionRect.height >= innerHeight * 0.5;

            if (entry.isIntersecting && (most || fills)) {
                observer.unobserve(entry.target);
                callback(entry.target);
            }
        }
    }, { threshold: [0, 0.2, 0.4, 0.6, 0.8, 1] });

    for (const node of nodes) {
        observer.observe(node);
    }
}
