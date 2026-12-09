import { brandSvg } from './icons.ts';

/**
 * Builds the hero's 3D K from the logo SVG: every stroke of the mark is a capsule (a
 * segment with round caps), extruded with a soft bevel. The result is a compact buffer:
 * a header with the vertex and index counts, then int16 positions, int8 normals, and
 * uint16 indices.
 */

type Point = [number, number];

interface Capsule {
    a: Point;
    b: Point;
    radius: number;
}

const depth = 34;
const bevel = 7;
const arc = 10;
const bevelSteps = [0, Math.PI / 4, Math.PI / 2];
const unit = 256;
const center: Point = [105, 100];

/** Reads the stem and the stroked arms from the brand mark. */
function capsules(): Capsule[] {
    const svg = brandSvg('krabb-mark-coral');
    const rect = /<rect x="([\d.]+)" y="([\d.]+)" width="([\d.]+)" height="([\d.]+)" rx="([\d.]+)"/.exec(svg);

    if (!rect) {
        throw new Error('k-model: the mark has no stem rectangle.');
    }

    const [x, y, width, height, rx] = rect.slice(1).map(Number) as [number, number, number, number, number];
    const stem: Capsule = { a: [x + width / 2, y + rx], b: [x + width / 2, y + height - rx], radius: width / 2 };
    const arms: Capsule[] = [];

    for (const match of svg.matchAll(/<path d="([^"]+)"[^>]*stroke-width="([\d.]+)"/g)) {
        const points = [...match[1]!.matchAll(/(-?[\d.]+)[ ,](-?[\d.]+)/g)].map((p) => [Number(p[1]), Number(p[2])] as Point);
        const radius = Number(match[2]) / 2;

        for (let index = 1; index < points.length; index += 1) {
            arms.push({ a: points[index - 1]!, b: points[index]!, radius });
        }
    }

    return [stem, ...arms];
}

/** The capsule outline, shrunk by `inset`, with each point's outward normal. */
function outline(capsule: Capsule, inset: number): { point: Point; normal: Point }[] {
    const [ax, ay] = capsule.a;
    const [bx, by] = capsule.b;
    const heading = Math.atan2(by - ay, bx - ax);
    const radius = capsule.radius - inset;
    const ring: { point: Point; normal: Point }[] = [];

    for (const [cx, cy, start] of [[bx, by, heading - Math.PI / 2], [ax, ay, heading + Math.PI / 2]] as const) {
        for (let step = 0; step <= arc; step += 1) {
            const angle = start + (Math.PI * step) / arc;
            const normal: Point = [Math.cos(angle), Math.sin(angle)];

            ring.push({ point: [cx + normal[0] * radius, cy + normal[1] * radius], normal });
        }
    }

    return ring;
}

export function buildModel(): Buffer {
    const positions: number[] = [];
    const normals: number[] = [];
    const indices: number[] = [];

    const vertex = (x: number, y: number, z: number, nx: number, ny: number, nz: number): number => {
        positions.push((x - center[0]) * unit, -(y - center[1]) * unit, z * unit);
        normals.push(nx, -ny, nz);

        return positions.length / 3 - 1;
    };

    for (const capsule of capsules()) {
        // Rings from the back face edge round the bevel, along the side, to the front edge.
        const rings: { z: number; inset: number; side: number; face: number }[] = [
            ...bevelSteps.slice().reverse().map((angle) => ({
                z: -(depth / 2 - bevel + bevel * Math.sin(angle)),
                inset: bevel * (1 - Math.cos(angle)),
                side: Math.cos(angle),
                face: -Math.sin(angle),
            })),
            ...bevelSteps.map((angle) => ({
                z: depth / 2 - bevel + bevel * Math.sin(angle),
                inset: bevel * (1 - Math.cos(angle)),
                side: Math.cos(angle),
                face: Math.sin(angle),
            })),
        ];

        const starts = rings.map((ring) => {
            const first = positions.length / 3;

            for (const { point, normal } of outline(capsule, ring.inset)) {
                vertex(point[0], point[1], ring.z, normal[0] * ring.side, normal[1] * ring.side, ring.face);
            }

            return first;
        });

        const count = (arc + 1) * 2;

        for (let ring = 1; ring < starts.length; ring += 1) {
            for (let step = 0; step < count; step += 1) {
                const next = (step + 1) % count;
                const a = starts[ring - 1]! + step;
                const b = starts[ring - 1]! + next;
                const c = starts[ring]! + step;
                const d = starts[ring]! + next;

                indices.push(a, c, b, b, c, d);
            }
        }

        // Flat faces as fans around the capsule's centre.
        const mid: Point = [(capsule.a[0] + capsule.b[0]) / 2, (capsule.a[1] + capsule.b[1]) / 2];

        for (const [ring, z, nz] of [[starts[0]!, -depth / 2, -1], [starts[starts.length - 1]!, depth / 2, 1]] as const) {
            const hub = vertex(mid[0], mid[1], z, 0, 0, nz);

            for (let step = 0; step < count; step += 1) {
                const next = (step + 1) % count;

                indices.push(...(nz > 0 ? [hub, ring + next, ring + step] : [hub, ring + step, ring + next]));
            }
        }
    }

    const vertices = positions.length / 3;
    const buffer = Buffer.alloc(8 + vertices * 12 + indices.length * 2);

    buffer.writeUInt32LE(vertices, 0);
    buffer.writeUInt32LE(indices.length, 4);

    for (let index = 0; index < vertices; index += 1) {
        const offset = 8 + index * 12;

        for (let axis = 0; axis < 3; axis += 1) {
            buffer.writeInt16LE(Math.round(positions[index * 3 + axis]!), offset + axis * 2);
            buffer.writeInt8(Math.round(normals[index * 3 + axis]! * 127), offset + 8 + axis);
        }
    }

    indices.forEach((value, index) => buffer.writeUInt16LE(value, 8 + vertices * 12 + index * 2));

    return buffer;
}
