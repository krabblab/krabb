import { h, svgImage, type OgNode } from './node.ts';

/** What the brand card says. */
export interface BrandText {
    kicker: string;
    title: string;
    summary: string;
    foot: string;
}

/*
 * The brand card, after the coral social preview in krabb-assets: coral reads well in both
 * light and dark chat apps, where a dark card can vanish. The page fills in the kicker, title,
 * a line or two of summary and the address, so the card reads at a glance in a feed. The mark, wordmark
 * and the large tone-on-tone K stay fixed.
 */
const width = 1200;
const height = 630;
const coral = '#FF6F2C';
const slate = '#1E2327';
const shade = '#F2621F';
const left = 90;

/** The K mark in its 200-unit drawing box, as the brand assets draw it. */
function mark(fill: string): string {
    const stroke = `fill="none" stroke="${fill}" stroke-width="26" stroke-linecap="round" stroke-linejoin="round"`;

    return `<rect x="40" y="28" width="30" height="144" rx="15" fill="${fill}"/>`
        + `<path d="M78 100 L136 42 L160 70" ${stroke}/>`
        + `<path d="M78 100 L136 158 L160 130" ${stroke}/>`;
}

/** The large K off the right edge, scaled from the 1280 by 640 asset to this card. */
function backdrop(): OgNode {
    const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${height}">`
        + `<g transform="translate(750 -56) scale(4.948) translate(-40 -28)">${mark(shade)}</g></svg>`;

    return svgImage(svg, { position: 'absolute', left: 0, top: 0 }, width, height);
}

function logo(): OgNode {
    const svg = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="40 28 133 144" width="54" height="58">${mark(slate)}</svg>`;

    return h('div', { display: 'flex', alignItems: 'center', gap: 16 }, [
        svgImage(svg, {}, 54, 58),
        h('div', {
            display: 'flex',
            fontFamily: 'Space Grotesk',
            fontWeight: 700,
            fontSize: 64,
            lineHeight: 1,
            letterSpacing: '-0.03em',
            marginTop: -8,
            color: slate,
        }, 'krabb'),
    ]);
}

/** Titles shrink with their longest word and length, so a long guide name still fits. */
function titleSize(title: string): number {
    const longest = Math.max(...title.split(/\s+/).map((word) => word.length));

    return Math.round(Math.max(64, Math.min(100, 1150 / Math.max(longest, title.length / 1.8))));
}

/** One or two lines, as on the GitHub card: the first sentence, cut at a word when longer. */
function lead(summary: string, limit = 76): string {
    const sentence = summary.split(/(?<=\.)\s/)[0] ?? summary;

    if (sentence.length <= limit) {
        return sentence;
    }

    const cut = sentence.slice(0, limit);

    return `${cut.slice(0, cut.lastIndexOf(' ')).replace(/[,.:;]$/, '')}…`;
}

export function brandTree(text: BrandText): OgNode {
    return h('div', {
        width,
        height,
        position: 'relative',
        display: 'flex',
        background: coral,
        color: slate,
    }, [
        backdrop(),
        h('div', {
            position: 'absolute',
            left,
            top: 76,
            bottom: 64,
            width: 640,
            display: 'flex',
            flexDirection: 'column',
            justifyContent: 'space-between',
        }, [
            logo(),
            h('div', { display: 'flex', flexDirection: 'column' }, [
                h('div', {
                    display: 'flex',
                    fontFamily: 'JetBrains Mono',
                    fontWeight: 600,
                    fontSize: 22,
                    letterSpacing: '0.12em',
                    opacity: 0.8,
                }, text.kicker),
                h('div', {
                    display: 'flex',
                    marginTop: 14,
                    fontFamily: 'Space Grotesk',
                    fontWeight: 700,
                    fontSize: titleSize(text.title),
                    lineHeight: 1,
                    letterSpacing: '-0.04em',
                }, text.title),
                h('div', {
                    display: 'flex',
                    marginTop: 18,
                    fontFamily: 'Space Grotesk',
                    fontWeight: 500,
                    fontSize: 30,
                    lineHeight: 1.3,
                }, lead(text.summary)),
            ]),
            h('div', {
                display: 'flex',
                fontFamily: 'Space Grotesk',
                fontWeight: 500,
                fontSize: 26,
            }, text.foot),
        ]),
    ]);
}
