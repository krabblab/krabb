import { readdirSync, readFileSync, statSync, writeFileSync } from 'node:fs';
import { extname, join, resolve } from 'node:path';
import { brotliCompressSync, constants, gzipSync } from 'node:zlib';

/** Text files get .br and .gz twins, so a host that serves them skips compressing. */
const textTypes = new Set(['.html', '.css', '.js', '.json', '.xml', '.txt', '.svg', '.md', '.webmanifest', '.bin']);
const smallest = 1024;

function* files(dir: string): Generator<string> {
    for (const name of readdirSync(dir)) {
        const path = join(dir, name);

        if (statSync(path).isDirectory()) {
            yield* files(path);
        } else {
            yield path;
        }
    }
}

const dist = resolve(import.meta.dirname, '..', 'dist');
let count = 0;

for (const path of files(dist)) {
    if (!textTypes.has(extname(path))) {
        continue;
    }

    const body = readFileSync(path);

    if (body.length < smallest) {
        continue;
    }

    writeFileSync(`${path}.br`, brotliCompressSync(body, { params: { [constants.BROTLI_PARAM_QUALITY]: 11 } }));
    writeFileSync(`${path}.gz`, gzipSync(body, { level: 9 }));
    count += 1;
}

console.log(`compress: ${count} files.`);
