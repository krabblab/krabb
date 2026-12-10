import type { PoseName } from '../components/pinch/poses.ts';

/** What each mood is for, as the Mascot board lists them. */
export const moods: Record<PoseName, { name: string; use: string }> = {
    resting: { name: 'Resting', use: 'The official still image: avatars, stickers, social cards, print.' },
    hello: { name: 'Hello', use: 'Home, docs home and welcome screens.' },
    happy: { name: 'Happy', use: 'Finished setups and success messages.' },
    celebrating: { name: 'Celebrating', use: 'Releases and milestones.' },
    thinking: { name: 'Thinking', use: 'Loading and long-running tasks.' },
    working: { name: 'Working', use: 'Engineering posts and the terminal demo.' },
    reading: { name: 'Reading', use: 'Docs covers and guides.' },
    searching: { name: 'Searching', use: 'Search loading and no-results states.' },
    asking: { name: 'Asking', use: 'Approvals: it waits for your answer.' },
    guarding: { name: 'Guarding', use: 'Security posts and safety pages.' },
    lost: { name: 'Lost', use: 'The 404 page.' },
    idle: { name: 'Idle', use: 'Empty states. Near-zero CPU, fast asleep.' },
};
