/** GitHub alert kinds, with the label and icon the design's callout box shows. */
export const callouts = {
    note: { label: 'Note', icon: ['M12 22a10 10 0 1 0 0-20 10 10 0 0 0 0 20z', 'M12 16v-4', 'M12 8h.01'] },
    tip: { label: 'Tip', icon: ['M9 18h6', 'M10 22h4', 'M12 2a7 7 0 0 0-4 12.7V17h8v-2.3A7 7 0 0 0 12 2z'] },
    important: {
        label: 'Important',
        icon: ['M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z', 'M12 7v4', 'M12 14h.01'],
    },
    warning: {
        label: 'Warning',
        icon: ['M10.3 3.9 1.8 18a2 2 0 0 0 1.7 3h17a2 2 0 0 0 1.7-3L13.7 3.9a2 2 0 0 0-3.4 0z', 'M12 9v4', 'M12 17h.01'],
    },
    caution: {
        label: 'Caution',
        icon: ['M7.9 2h8.2L22 7.9v8.2L16.1 22H7.9L2 16.1V7.9z', 'M12 8v4', 'M12 16h.01'],
    },
} as const;

export type CalloutKind = keyof typeof callouts;

export function isCallout(kind: string): kind is CalloutKind {
    return kind in callouts;
}
