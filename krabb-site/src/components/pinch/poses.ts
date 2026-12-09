export type Eyes = 'open' | 'happy' | 'sleep';
export type Mouth = 'smile' | 'flat' | 'o' | 'wavy' | 'small' | 'firm' | 'open';
export type Prop = 'laptop' | 'book' | 'shield' | 'magnifier';
export type Extra = 'think' | 'ask' | 'lost' | 'sparkles' | 'confetti' | 'sleep';

/**
 * One mood: the parts it changes and the motion classes from pinch.css. Everything not
 * named keeps the default (open eyes following the pointer, smile, still pincers).
 */
export interface Pose {
    label: string;
    eyes?: Eyes;
    mouth: Mouth;
    /** Fixed pupil offset; poses with one do not follow the pointer. */
    look?: [number, number];
    /** Separate offsets for each pupil. */
    lookApart?: { left: [number, number]; right: [number, number] };
    pupil?: number;
    left?: string;
    right?: string;
    /** Motion for the whole body, replacing the breathing bob. */
    whole?: string;
    prop?: Prop;
    extra?: Extra;
}

/** The eleven moods of the Pinch board; adding one is one entry here. */
export const poses = {
    hello: { label: 'waving hello', mouth: 'smile', left: 'pn-wave' },
    happy: { label: 'happy', eyes: 'happy', mouth: 'open', left: 'pn-cheer-l', extra: 'sparkles' },
    celebrating: {
        label: 'celebrating',
        eyes: 'happy',
        mouth: 'open',
        left: 'pn-cheer-l',
        right: 'pn-cheer-r',
        whole: 'pn-hop',
        extra: 'confetti',
    },
    thinking: { label: 'thinking', look: [-3, -5], mouth: 'flat', right: 'pn-lift-r', extra: 'think' },
    working: {
        label: 'working on a laptop',
        look: [0, 6],
        mouth: 'smile',
        left: 'pn-tap-l',
        right: 'pn-tap-r',
        prop: 'laptop',
    },
    reading: { label: 'reading a book', look: [-4, -2], mouth: 'small', prop: 'book' },
    searching: { label: 'searching with a magnifier', look: [-5, -2], mouth: 'o', prop: 'magnifier' },
    asking: { label: 'asking a question', mouth: 'o', pupil: 8.5, extra: 'ask' },
    guarding: { label: 'guarding with a shield', look: [3, -1], mouth: 'firm', prop: 'shield' },
    lost: {
        label: 'lost',
        lookApart: { left: [-5, 3], right: [4, -4] },
        pupil: 6,
        mouth: 'wavy',
        whole: 'pn-tilt',
        extra: 'lost',
    },
    idle: { label: 'asleep', eyes: 'sleep', mouth: 'small', extra: 'sleep' },
} satisfies Record<string, Pose>;

export type PoseName = keyof typeof poses;

export const poseNames = Object.keys(poses) as PoseName[];
