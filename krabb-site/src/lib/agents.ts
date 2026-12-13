import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';

/** Where the setup prompt for coding agents is written out, by file and heading. */
const copies = [
    { file: 'README.md', heading: 'For Agents' },
    { file: 'krabb-docs/installation.md', heading: 'Set Up With An Agent' },
] as const;

function promptIn(file: string, heading: string): string {
    const text = readFileSync(resolve(process.cwd(), '..', file), 'utf8').replaceAll('\r\n', '\n');
    const section = text.split(`\n## ${heading}\n`)[1]?.split('\n## ')[0] ?? '';
    const prompt = /```text\n([\s\S]*?)\n```/.exec(section)?.[1];

    if (!prompt) {
        throw new Error(`${file} has no text block under "## ${heading}".`);
    }

    return prompt;
}

/**
 * The setup prompt for coding agents, as the README shows it. The build fails when the
 * installation guide's copy differs, so a reader never gets two versions of it.
 */
export function agentPrompt(): string {
    const [readme, guide] = copies.map(({ file, heading }) => promptIn(file, heading));

    if (guide !== readme) {
        throw new Error(`The agent setup prompt in ${copies[1].file} differs from the README's.`);
    }

    return `${readme}\n`;
}
