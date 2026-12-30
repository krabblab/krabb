export interface NavGroup {
    group: string;
    slugs: string[];
}

export default [
    { group: 'Getting Started', slugs: ['installation', 'product', 'how-it-works', 'workflows', 'configuration', 'concepts'] },
    { group: 'Using Krabb', slugs: ['providers', 'commands', 'tools', 'krabbfile', 'media', 'openclaw'] },
    { group: 'Security', slugs: ['safety', 'access', 'authentication', 'sharing', 'security'] },
    {
        group: 'Operations',
        slugs: [
            'storage',
            'resources',
            'single-board-computers',
            'containers',
            'webhooks',
            'troubleshooting',
        ],
    },
    { group: 'Reference', slugs: ['reference', 'license'] },
] satisfies NavGroup[];
