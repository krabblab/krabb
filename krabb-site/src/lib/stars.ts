import { site } from '../../site.config.ts';

let cached: Promise<number | undefined> | undefined;

/**
 * The repository's GitHub star count, read once per build so visitors' browsers never call
 * GitHub. A build without network or over the rate limit shows no count instead of failing.
 */
export function stars(): Promise<number | undefined> {
    cached ??= fetchStars();

    return cached;
}

async function fetchStars(): Promise<number | undefined> {
    const name = new URL(site.repo).pathname.replace(/^\/|\/$/g, '');
    const token = process.env['GITHUB_TOKEN'];
    const headers: Record<string, string> = { Accept: 'application/vnd.github+json' };

    if (token) {
        headers['Authorization'] = `Bearer ${token}`;
    }

    try {
        const response = await fetch(`https://api.github.com/repos/${name}`, {
            headers,
            signal: AbortSignal.timeout(5000),
        });

        if (!response.ok) {
            return undefined;
        }

        const body = await response.json() as { stargazers_count?: unknown };

        return typeof body.stargazers_count === 'number' ? body.stargazers_count : undefined;
    } catch {
        return undefined;
    }
}

/** 950 stays 950, 1234 reads 1.2k, 12345 reads 12k. */
export function compact(count: number): string {
    if (count < 1000) {
        return String(count);
    }

    const thousands = count / 1000;

    return `${thousands < 10 ? Math.floor(thousands * 10) / 10 : Math.floor(thousands)}k`;
}
