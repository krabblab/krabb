/*
 * The device's own share sheet, offered only where the browser has one: phones and some
 * desktops. Elsewhere the copy button and the plain links cover sharing.
 */
const share = document.querySelector<HTMLElement>('.share');
const native = share?.querySelector<HTMLElement>('.share-native');
const data = { url: share?.dataset['shareUrl'] ?? '', title: share?.dataset['shareTitle'] ?? '' };

if (native && navigator.canShare?.(data)) {
    native.hidden = false;

    // Closing the sheet rejects the promise; that is the reader's choice, not an error.
    native.onclick = () => navigator.share(data).catch(() => undefined);
}
