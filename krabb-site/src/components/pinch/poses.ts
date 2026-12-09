export type Eyes = 'open' | 'happy' | 'sleep';
export type Mouth = 'smirk' | 'flat' | 'o' | 'wavy' | 'small' | 'firm' | 'open';
export type Prop = 'laptop' | 'book' | 'shield' | 'magnifier';
export type Extra = 'think' | 'ask' | 'lost' | 'sparkles' | 'confetti' | 'sleep';

/**
 * One mood: the parts it changes and the motion classes from pinch.css. Everything not
 * named keeps the default (open eyes following the pointer, sly smile, claws on the belly).
 */
export interface Pose {
    label: string;
    /** The official still: no bob, no blink, eyes forward. */
    still?: boolean;
    eyes?: Eyes;
    mouth: Mouth;
    dimple?: boolean;
    /** Fixed pupil offset; poses with one do not follow the pointer. */
    look?: [number, number];
    /** Separate offsets for each pupil. */
    lookApart?: { left: [number, number]; right: [number, number] };
    pupil?: number;
    /** A raised claw and its motion class; without one, the claw rests on the belly. */
    left?: string;
    right?: string;
    /** Claws on the belly tap, as on a keyboard. */
    tap?: boolean;
    /** Claws on the belly snap shut now and then. */
    snap?: boolean;
    /** Motion for the whole body, replacing the breathing bob. */
    whole?: string;
    prop?: Prop;
    extra?: Extra;
}

/** The twelve moods of the Pinch board; adding one is one entry here. */
export const poses = {
    resting: { label: 'resting', still: true, mouth: 'smirk', dimple: true },
    hello: { label: 'waving hello', mouth: 'smirk', dimple: true, right: 'pn-wave' },
    happy: { label: 'happy', eyes: 'happy', mouth: 'open', snap: true, extra: 'sparkles' },
    celebrating: {
        label: 'celebrating',
        eyes: 'happy',
        mouth: 'open',
        left: 'pn-cheer-l',
        right: 'pn-cheer-r',
        whole: 'pn-hop',
        extra: 'confetti',
    },
    thinking: { label: 'thinking', look: [-3, -5], mouth: 'flat', extra: 'think' },
    working: { label: 'working on a laptop', look: [0, 5], mouth: 'smirk', dimple: true, tap: true, prop: 'laptop' },
    reading: { label: 'reading a book', look: [0, 5], mouth: 'small', prop: 'book' },
    searching: { label: 'searching with a magnifier', look: [5, -4], mouth: 'o', right: 'pn-sweep', prop: 'magnifier' },
    asking: { label: 'asking a question', mouth: 'o', pupil: 8.5, extra: 'ask' },
    guarding: { label: 'guarding with a shield', mouth: 'firm', prop: 'shield' },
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
