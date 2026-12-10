/** The element shape Satori reads, without React. */
export interface OgNode {
    type: string;
    props: {
        style?: Record<string, string | number>;
        children?: OgChild | OgChild[];
        src?: string;
        width?: number;
        height?: number;
    };
}

export type OgChild = OgNode | string;

export function h(
    type: string,
    style: Record<string, string | number> = {},
    children: OgChild | OgChild[] = [],
): OgNode {
    return { type, props: { style, children } };
}

/** An SVG drawn as an image, for shapes Satori's layout cannot express. */
export function svgImage(
    svg: string,
    style: Record<string, string | number>,
    width: number,
    height: number,
): OgNode {
    const src = `data:image/svg+xml;base64,${Buffer.from(svg).toString('base64')}`;

    return { type: 'img', props: { src, width, height, style } };
}
