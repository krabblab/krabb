import { announce } from './announce.ts';

document.addEventListener('click', (event) => {
    const button = (event.target as Element | null)?.closest<HTMLButtonElement>('[data-marquee-toggle]');
    const marquee = button ? document.getElementById(button.getAttribute('aria-controls') ?? '') : null;

    if (!button || !marquee) {
        return;
    }

    const paused = !marquee.hasAttribute('data-paused');

    marquee.toggleAttribute('data-paused', paused);
    button.setAttribute('aria-pressed', String(paused));
    announce((paused ? button.dataset['paused'] : button.dataset['playing']) ?? '');
});
