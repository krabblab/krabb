/*
 * The Krabb cosmos: channels, named agents, and outside peers orbit one runtime, and
 * messages, context, memories, and data travel between them along the grants you set. It is
 * one standalone SVG built here and served as /cosmos.svg, so the home page loads it lazily
 * as an image and its first download stays small.
 */
const width = 1200;
const height = 720;
const cx = width / 2;
const cy = height / 2;

interface Orbit {
    rx: number;
    ry: number;
}

const orbits: Orbit[] = [
    { rx: 200, ry: 118 },
    { rx: 352, ry: 206 },
    { rx: 520, ry: 300 },
];

export type Kind = 'message' | 'context' | 'memory' | 'data';

interface Body {
    id: string;
    label: string;
    orbit: number;
    angle: number;
}

// Angles in degrees, spread so labels never collide: channels inside, your agents in the
// middle, and peers outside.
const bodies: Body[] = [
    { id: 'telegram', label: 'Telegram', orbit: 0, angle: 190 },
    { id: 'discord', label: 'Discord', orbit: 0, angle: 242 },
    { id: 'slack', label: 'Slack', orbit: 0, angle: 294 },
    { id: 'line', label: 'LINE', orbit: 0, angle: 346 },
    { id: 'whatsapp', label: 'WhatsApp', orbit: 0, angle: 34 },
    { id: 'signal', label: 'Signal', orbit: 0, angle: 86 },
    { id: 'terminal', label: 'Terminal', orbit: 0, angle: 138 },
    { id: 'research', label: 'Research', orbit: 1, angle: 228 },
    { id: 'ops', label: 'Ops', orbit: 1, angle: 292 },
    { id: 'support', label: 'Support', orbit: 1, angle: 345 },
    { id: 'travel', label: 'Travel', orbit: 1, angle: 48 },
    { id: 'coder', label: 'Coder', orbit: 1, angle: 160 },
    { id: 'a2a', label: 'A2A Peer', orbit: 2, angle: 262 },
    { id: 'mcp', label: 'MCP Client', orbit: 2, angle: 322 },
    { id: 'api', label: 'API Service', orbit: 2, angle: 18 },
    { id: 'acp', label: 'ACP Agent', orbit: 2, angle: 128 },
    { id: 'editor', label: 'Editor', orbit: 2, angle: 198 },
];

const at = (body: Body): { x: number; y: number } => {
    const orbit = orbits[body.orbit] as Orbit;
    const radians = (body.angle * Math.PI) / 180;

    return { x: cx + orbit.rx * Math.cos(radians), y: cy + orbit.ry * Math.sin(radians) };
};

const byId = new Map(bodies.map((body) => [body.id, body]));
const point = (id: string): { x: number; y: number } => (id === 'core' ? { x: cx, y: cy } : at(byId.get(id) as Body));

// Each link carries the kinds of traffic that really cross it, both ways where it can.
const links: [string, string, Kind[]][] = [
    ['telegram', 'core', ['message', 'context']],
    ['discord', 'core', ['message']],
    ['slack', 'core', ['message', 'memory']],
    ['whatsapp', 'core', ['message']],
    ['line', 'core', ['message']],
    ['signal', 'core', ['message']],
    ['terminal', 'core', ['message', 'data']],
    ['research', 'core', ['context', 'memory']],
    ['ops', 'core', ['data', 'context']],
    ['support', 'core', ['message', 'memory']],
    ['travel', 'core', ['context']],
    ['coder', 'core', ['data']],
    ['research', 'ops', ['context']],
    ['ops', 'support', ['data']],
    ['support', 'travel', ['memory']],
    ['telegram', 'discord', ['context']],
    ['slack', 'terminal', ['memory']],
    ['a2a', 'research', ['message', 'context']],
    ['mcp', 'ops', ['message']],
    ['api', 'support', ['message', 'data']],
    ['acp', 'coder', ['context', 'data']],
    ['editor', 'research', ['message']],
];

/** A gentle curve between two bodies, bowed away from the core so links never overlap it. */
function curve(from: string, to: string): string {
    const a = point(from);
    const b = point(to);
    const mx = (a.x + b.x) / 2;
    const my = (a.y + b.y) / 2;
    const bow = to === 'core' || from === 'core' ? 0.12 : 0.28;
    const qx = mx + (mx - cx) * bow;
    const qy = my + (my - cy) * bow;

    return `M${a.x.toFixed(0)} ${a.y.toFixed(0)}Q${qx.toFixed(0)} ${qy.toFixed(0)} ${b.x.toFixed(0)} ${b.y.toFixed(0)}`;
}

/** The small mark of one kind of traffic, by class, so the legend and the map share it. */
export function shape(kind: Kind): string {
    switch (kind) {
        case 'message':
            return '<circle r="4.2" class="q-message"/>';
        case 'context':
            return '<circle r="3" class="q-context"/>';
        case 'memory':
            return '<circle r="4.4" class="q-memory"/>';
        case 'data':
            return '<rect x="-3.4" y="-3.4" width="6.8" height="6.8" rx="1" class="q-data"/>';
    }
}

export const legend: { kind: Kind; label: string }[] = [
    { kind: 'message', label: 'Messages' },
    { kind: 'context', label: 'Context' },
    { kind: 'memory', label: 'Memories' },
    { kind: 'data', label: 'Data' },
];

const style = '<style>'
    + '.q-message{fill:#FF6F2C}.q-context{fill:#F4F1EC}.q-memory{fill:none;stroke:#FF8A52;stroke-width:1.8}.q-data{fill:#C9C4BC}'
    + '.orbit{fill:none;stroke:#F4F1EC;stroke-opacity:.12;stroke-dasharray:2 7;animation:drift 60s linear infinite}'
    + '.o1{animation-duration:90s;animation-direction:reverse}.o2{animation-duration:120s}'
    + '.links path{fill:none;stroke:#FF6F2C;stroke-opacity:.2}'
    + '.flow g{filter:drop-shadow(0 0 4px rgb(255 111 44 / .8))}'
    + '.halo{transform-box:fill-box;transform-origin:center;animation:breathe 5s ease-in-out infinite alternate}'
    + '.ring{fill:#1E2327;stroke:#FF6F2C;stroke-width:2}.core{fill:#FF6F2C;stroke:#FF6F2C}'
    + '.b circle:first-child{fill:#12161A;stroke:#F4F1EC;stroke-opacity:.35;stroke-width:1.2}'
    + '.b1 circle:first-child{stroke:#FF6F2C;stroke-opacity:1;stroke-width:1.6}'
    + '.b2 circle:first-child{stroke-dasharray:3 3}'
    + '.b circle+circle{fill:#F4F1EC}.b1 circle+circle{fill:#FF6F2C}'
    + 'text{fill:#C9C4BC;font:15px ui-monospace,"JetBrains Mono",Menlo,Consolas,monospace;letter-spacing:.04em;text-anchor:middle}'
    // Drawn small on a phone, the names give way and the page's legend tells the story.
    + '@media (max-width:700px){text{display:none}}'
    // The core K pinches on the same beat as the page's marks, which this document cannot reach.
    + '.pinch-upper,.pinch-lower{animation:pinch-upper 4s ease-in-out 1.2s infinite}.pinch-lower{animation-name:pinch-lower}'
    + '@media (prefers-reduced-motion:reduce){.flow{display:none}.orbit,.halo,.pinch-upper,.pinch-lower{animation:none}}'
    + '@keyframes drift{to{stroke-dashoffset:-180}}'
    + '@keyframes breathe{from{transform:scale(.92);opacity:.8}to{transform:scale(1.08);opacity:1}}'
    + '@keyframes pinch-upper{0%,78%,100%{transform:rotate(0)}86%{transform:rotate(-9deg)}92%{transform:rotate(2deg)}}'
    + '@keyframes pinch-lower{0%,78%,100%{transform:rotate(0)}86%{transform:rotate(9deg)}92%{transform:rotate(-2deg)}}'
    + '</style>';

const kmark = '<rect x="40" y="28" width="30" height="144" rx="15"/>'
    + '<g transform="translate(78 100)"><g class="pinch-upper"><path transform="translate(-78 -100)" d="M78 100 L136 42 L160 70" fill="none" stroke-width="26" stroke-linecap="round" stroke-linejoin="round"/></g></g>'
    + '<g transform="translate(78 100)"><g class="pinch-lower"><path transform="translate(-78 -100)" d="M78 100 L136 158 L160 130" fill="none" stroke-width="26" stroke-linecap="round" stroke-linejoin="round"/></g></g>';

/** The whole map as one standalone SVG document. */
export function cosmosSvg(): string {
    const orbitMarks = orbits
        .map((orbit, index) => `<ellipse class="orbit o${index}" cx="${cx}" cy="${cy}" rx="${orbit.rx}" ry="${orbit.ry}"/>`)
        .join('');

    const linkMarks = links
        .map(([from, to], index) => `<path id="l${index}" d="${curve(from, to)}"/>`)
        .join('');

    // Deterministic timing, so every build draws the same sky. Each mark follows its link by
    // reference, so no path is written twice.
    const flow = links.flatMap(([, , kinds], index) => kinds.map((kind, k) => {
        const duration = 4.5 + ((index * 7 + k * 3) % 9) * 0.55;
        const begin = -(((index * 13 + k * 5) % 17) * 0.45);
        const reverse = (index + k) % 2 === 1 ? ' keyPoints="1;0" keyTimes="0;1" calcMode="linear"' : '';

        return `<g>${shape(kind)}<animateMotion dur="${duration.toFixed(2)}s" begin="${begin.toFixed(2)}s" repeatCount="indefinite"${reverse}>`
            + `<mpath href="#l${index}"/></animateMotion></g>`;
    })).join('');

    const bodyMarks = bodies.map((body) => {
        const { x, y } = at(body);
        const big = body.orbit === 1;
        const ty = y >= cy ? y + 34 : y - 24;

        return `<g class="b b${body.orbit}"><circle cx="${x.toFixed(0)}" cy="${y.toFixed(0)}" r="${big ? 15 : 11}"/>`
            + `<circle cx="${x.toFixed(0)}" cy="${y.toFixed(0)}" r="${big ? 6 : 4}"/>`
            + `<text x="${x.toFixed(0)}" y="${ty.toFixed(0)}">${body.label}</text></g>`;
    }).join('');

    return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${width} ${height}">${style}`
        + '<defs><radialGradient id="glow"><stop offset="0" stop-color="#FF6F2C" stop-opacity=".55"/>'
        + '<stop offset=".45" stop-color="#FF6F2C" stop-opacity=".14"/><stop offset="1" stop-color="#FF6F2C" stop-opacity="0"/></radialGradient></defs>'
        + orbitMarks
        + `<g class="links">${linkMarks}</g>`
        + `<g class="flow">${flow}</g>`
        + `<circle class="halo" cx="${cx}" cy="${cy}" r="150" fill="url(#glow)"/>`
        + `<circle class="ring" cx="${cx}" cy="${cy}" r="54"/>`
        + `<g class="core" transform="translate(${cx - 18} ${cy - 19.4}) scale(.27) translate(-40 -28)">${kmark}</g>`
        + bodyMarks
        + '</svg>';
}
