import { onSeen } from './seen.ts';

/*
 * A replay of `krabb init` in the CLI's own words and order (krabb-runtime/src/onboard.rs):
 * home, provider, security preset, personality, conversations, service. It plays by itself
 * until the reader clicks or presses a key in it; from then on every choice is theirs.
 */

type Os = 'linux' | 'macos' | 'windows';

const platforms: Record<Os, { prompt: string; home: string }> = {
    linux: { prompt: '$', home: '/home/you/.config/krabb' },
    macos: { prompt: '$', home: '/Users/you/Library/Application Support/Krabb' },
    windows: { prompt: 'PS>', home: 'C:\\Users\\you\\AppData\\Roaming\\Krabb' },
};

const providers: [string, string][] = [
    ['OpenAI', 'openai'], ['Anthropic', 'anthropic'], ['Gemini', 'gemini'], ['OpenRouter', 'openrouter'],
    ['Codex', 'codex'], ['Ollama Cloud', 'ollama'], ['Ollama Local', 'ollama'], ['Local Server', 'local'],
];

const presets = [
    'Restricted: chats only, no tools',
    'Hardened: reads and browses; asks before any change',
    'Standard: reads, browses, and edits the workspace; asks for the rest',
    'Loose: does almost anything; asks before installs, admin, and settings',
    'Unrestricted: does anything on this machine without asking, at your risk',
];

const places: [string, string][] = [
    ['Terminal', 'tui'], ['Telegram', 'telegram'], ['Discord', 'discord'],
    ['Slack', 'slack'], ['WhatsApp', 'whatsapp'], ['Signal', 'signal'],
];

const hint = '↑/↓ to move, Enter to choose';

/** Thrown into a run that a replay or a platform switch replaced. */
class Stopped extends Error {}

function detect(): Os {
    const data = (navigator as Navigator & { userAgentData?: { platform?: string } }).userAgentData;
    const platform = data?.platform || navigator.platform || '';

    if (/^win/i.test(platform)) {
        return 'windows';
    }

    return /mac/i.test(platform) ? 'macos' : 'linux';
}

function element<K extends keyof HTMLElementTagNameMap>(tag: K, className = '', text = ''): HTMLElementTagNameMap[K] {
    const node = document.createElement(tag);

    node.className = className;
    node.textContent = text;

    return node;
}

function demo(card: HTMLElement): void {
    const log = card.querySelector<HTMLElement>('.init-log');
    const buttons = [...card.querySelectorAll<HTMLButtonElement>('[data-os]')];

    if (!log) {
        return;
    }

    let os = detect();
    let run = 0;
    let manual = false;

    // A pending question's way to hand control to the reader mid-animation.
    let takeOver: (() => void) | undefined;

    const alive = (id: number): void => {
        if (id !== run) {
            throw new Stopped();
        }
    };

    const wait = async (ms: number, id: number): Promise<void> => {
        await new Promise((resolve) => setTimeout(resolve, ms));
        alive(id);
    };

    const add = (node: HTMLElement): HTMLElement => {
        log.append(node);
        log.scrollTop = log.scrollHeight;

        return node;
    };

    const say = async (id: number, text: string, className = '', pause = 260): Promise<void> => {
        add(element('p', className, text));
        await wait(pause, id);
    };

    const done = async (id: number, text: string): Promise<void> => {
        const line = element('p');

        line.append(element('span', 'accent', '✓'), ` ${text}`);
        add(line);
        await wait(420, id);
    };

    const heading = async (id: number, title: string, place?: number): Promise<void> => {
        const line = element('p', 'head');

        line.append(element('span', 'accent', `▌ ${title}`));

        if (place) {
            line.append(' ', element('span', 'faint', `(${place}/6)`));
        }

        add(line);
        await wait(380, id);
    };

    const choose = async (id: number, question: string, options: string[], pick: number): Promise<number> => {
        await say(id, question, '', 200);

        const group = add(element('div', 'choice'));
        const tip = add(element('p', 'faint', hint));
        let selected = 0;
        let finish: (index: number) => void = () => {};

        group.setAttribute('role', 'group');
        group.setAttribute('aria-label', question);

        const items = options.map((label, index) => {
            const button = group.appendChild(element('button', 'opt', label));

            button.type = 'button';
            button.addEventListener('click', () => finish(index));

            return button;
        });

        const show = (focus: boolean): void => {
            items.forEach((item, index) => {
                item.classList.toggle('on', index === selected);
                item.tabIndex = index === selected ? 0 : -1;
            });

            if (focus) {
                items[selected]?.focus({ preventScroll: true });
            }
        };

        group.addEventListener('keydown', (event) => {
            const moves: Record<string, number> = {
                ArrowDown: (selected + 1) % items.length,
                ArrowUp: (selected - 1 + items.length) % items.length,
                Home: 0,
                End: items.length - 1,
            };

            const next = moves[event.key];

            if (next !== undefined) {
                event.preventDefault();
                selected = next;
                show(true);
            }
        });

        const chosen = new Promise<number>((resolve) => {
            finish = (index) => {
                takeOver = undefined;
                group.remove();
                tip.remove();
                add(element('p', 'accent', `› ${options[index]}`));
                resolve(index);
            };
        });

        show(manual);
        log.scrollTop = log.scrollHeight;
        takeOver = () => show(true);

        // Played by itself: walk the cursor down to the pick, then press Enter.
        if (!manual) {
            void (async () => {
                await wait(700, id);

                while (selected !== pick) {
                    if (manual) {
                        return;
                    }

                    selected += 1;
                    show(false);
                    await wait(300, id);
                }

                await wait(450, id);

                if (!manual) {
                    finish(pick);
                }
            })().catch(() => {});
        }

        const index = await chosen;

        alive(id);
        await wait(300, id);

        return index;
    };

    const name = async (id: number): Promise<string> => {
        await say(id, 'What should your Krabb be called?', '', 160);
        await say(id, 'Up to 40 characters, for example: Pinch', 'faint', 200);

        const row = add(element('label', 'answer'));
        const input = element('input');

        input.maxLength = 40;
        input.autocomplete = 'off';
        input.spellcheck = false;
        input.setAttribute('aria-label', 'What should your Krabb be called?');
        row.append('›', input);

        const answered = new Promise<string>((resolve) => {
            const submit = (): void => {
                takeOver = undefined;

                const value = input.value.trim() || 'Pinch';

                row.remove();
                add(element('p', 'accent', `› ${value}`));
                resolve(value);
            };

            input.addEventListener('keydown', (event) => {
                if (event.key === 'Enter') {
                    event.preventDefault();
                    submit();
                }
            });

            takeOver = () => input.focus({ preventScroll: true });

            if (manual) {
                takeOver();
                return;
            }

            void (async () => {
                await wait(600, id);

                for (const char of 'Pinch') {
                    if (manual) {
                        return;
                    }

                    input.value += char;
                    await wait(130, id);
                }

                await wait(450, id);

                if (!manual) {
                    submit();
                }
            })().catch(() => {});
        });

        const value = await answered;

        alive(id);
        await wait(300, id);

        return value;
    };

    const play = async (id: number): Promise<void> => {
        const platform = platforms[os];

        log.replaceChildren();

        const command = add(element('p', 'faint caret', `${platform.prompt} `));

        for (const char of 'krabb init') {
            await wait(70, id);
            command.textContent += char;
        }

        await wait(500, id);
        command.classList.remove('caret');
        await say(id, 'Let\'s set up your Krabb.');

        await heading(id, 'Home', 1);
        await done(id, `Created home at ${platform.home}.`);

        await heading(id, 'Intelligence', 2);

        const provider = providers[await choose(id, 'Which provider should your Krabb think with?', providers.map(([label]) => label), 6)]!;

        await done(id, `Installed ${provider[1]} provider.`);
        await say(id, `Looking up the ${provider[1]} models.`, 'faint', 700);
        await done(id, `Your Krabb thinks with the ${provider[1]} provider and its default model.`);

        await heading(id, 'Security', 3);

        const preset = await choose(id, 'How much may Krabb do without asking?', presets, 2);

        await done(id, `Security preset: ${presets[preset]!.split(':')[0]!.toLowerCase()}.`);

        await heading(id, 'Personality', 4);

        if (await choose(id, 'Give your Krabb a personality now?', ['Yes', 'Skip'], 0) === 0) {
            await heading(id, 'Identity');
            await name(id);
            await done(id, 'Your Krabb has a personality.');
        } else {
            await say(id, 'Give it one later with `krabb hatch`.', 'faint');
        }

        await heading(id, 'Conversations', 5);

        const place = places[await choose(id, 'Where will you talk to your Krabb?', places.map(([label]) => label), 1)]!;
        const tui = place[1] === 'tui';

        await done(id, `Installed ${place[1]} ${tui ? 'client' : 'channel'}.`);

        await heading(id, 'Service', 6);
        await done(id, 'Your Krabb runs as a background service.');

        await say(id, 'Your Krabb is ready.', 'head');
        await say(id, tui ? 'Chat with it in the terminal with `krabb tui`.' : 'Check every part with `krabb status`.', 'faint caret');
    };

    const start = (): void => {
        run += 1;

        for (const button of buttons) {
            button.setAttribute('aria-pressed', String(button.dataset['os'] === os));
        }

        play(run).catch((error: unknown) => {
            if (!(error instanceof Stopped)) {
                throw error;
            }
        });
    };

    // Any click or key in the terminal hands the choices to the reader. A click elsewhere in
    // it focuses the pending question, since the terminal itself would take the focus.
    log.addEventListener('pointerdown', () => {
        manual = true;
    });

    log.addEventListener('click', (event) => {
        if (!(event.target as Element | null)?.closest('button, input')) {
            takeOver?.();
        }
    });

    log.addEventListener('keydown', (event) => {
        if (!manual || event.target === log) {
            manual = true;
            takeOver?.();
        }
    });

    for (const button of buttons) {
        button.addEventListener('click', () => {
            os = button.dataset['os'] as Os;
            start();
        });
    }

    card.querySelector('[data-replay]')?.addEventListener('click', start);

    for (const button of buttons) {
        button.setAttribute('aria-pressed', String(button.dataset['os'] === os));
    }

    onSeen([card], start);
}

for (const card of document.querySelectorAll<HTMLElement>('[data-init-demo]')) {
    demo(card);
}

export {};
