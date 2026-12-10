/** Speaks a short status through the page's one polite live region. */
export function announce(message: string): void {
    const region = document.getElementById('announcer');

    if (!region) {
        return;
    }

    // Clearing first makes a repeated message announce again.
    region.textContent = '';

    requestAnimationFrame(() => {
        region.textContent = message;
    });
}
