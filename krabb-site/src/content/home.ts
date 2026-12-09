/** The home page's numbers and lists, kept out of the markup. */

export const install = [
    {
        key: 'unix',
        label: 'Linux and macOS',
        command: 'curl -fsSL https://raw.githubusercontent.com/krabblab/krabb/main/install.sh | sh',
    },
    {
        key: 'win',
        label: 'Windows',
        command: 'irm https://raw.githubusercontent.com/krabblab/krabb/main/install.ps1 | iex',
    },
] as const;

export const stats = [
    { big: '50–70 MiB', small: 'RAM for a minimal Krabb with remote inference' },
    { big: '~0% CPU', small: 'While idle. Small boards welcome.' },
    { big: '6 Targets', small: 'Linux, macOS, Windows on x86_64 and aarch64' },
    { big: '0 Telemetry', small: 'Nothing leaves that you did not configure' },
];

export const plugins = [
    'OpenAI', 'Anthropic', 'Gemini', 'OpenRouter', 'Codex', 'Ollama', 'Local Server', 'Telegram',
    'Discord', 'WhatsApp', 'Signal', 'Slack', 'ACP', 'A2A', 'AG-UI', 'MCP', 'Memory', 'Scheduler',
    'Runner', 'SQLite', 'Whisper', 'API', 'TUI', 'Browser', 'Computer', 'Tools',
];

export const capabilities = [
    { n: '01', name: 'Intelligence', desc: 'Remote APIs or local models on hardware you control.' },
    { n: '02', name: 'Channels', desc: 'Talk to Krabb on Telegram, Discord, WhatsApp, Signal, or Slack.' },
    { n: '03', name: 'Tools', desc: 'Files, Git, shell, browser, and desktop, all under host policy.' },
    { n: '04', name: 'Memory', desc: 'Scoped memories that Krabb saves and searches.' },
    { n: '05', name: 'Scheduling', desc: 'Tasks that run on your schedule, in the background.' },
    { n: '06', name: 'Runner', desc: 'Long-running work handed off to external agents.' },
    { n: '07', name: 'Speech', desc: 'Voice notes transcribed locally with Whisper.' },
    { n: '08', name: 'HTTP API', desc: 'Named agents over HTTP, native or OpenAI-shaped.' },
    { n: '09', name: 'Terminal', desc: 'A TUI with tabs, approvals, and highlighted code.' },
];

export const protocols = [
    { name: 'ACP', desc: 'External agents connect in.' },
    { name: 'A2A', desc: 'Agents work with other agents.' },
    { name: 'AG-UI', desc: 'Interfaces talk to agents.' },
    { name: 'MCP', desc: 'Use MCP servers, or serve agents to MCP clients.' },
];

export const safety = [
    { n: '01', title: 'You Hold the Keys', desc: 'Krabb runs on your machine with your credentials. No telemetry.' },
    { n: '02', title: 'Never Silent', desc: 'Shell is off by default. Anything outside a role’s preset waits for your approval.' },
    { n: '03', title: 'Enforced in Code', desc: 'Files stay in the workspace. Commands can run in a Docker or Podman sandbox.' },
    { n: '04', title: 'Nothing Lost', desc: 'Every update keeps a recovery point and rolls back if a step fails.' },
];

export const thanks = [
    { initials: 'OC', name: 'OpenClaw and Peter', role: 'The spark. Krabb is the light runtime beside it.', url: 'https://openclaw.ai' },
    { initials: 'S', name: 'Simona', role: 'Believed first, gave the most, pushed it through.', url: 'https://github.com/pinnetta' },
    { initials: 'G', name: 'Gabriele', role: 'First stargazer, contributor, user, and maintainer.', url: 'https://github.com/gzigurella' },
    { initials: 'MB', name: 'Mario and Beelzebub', role: 'A year that built the craft and the confidence.', url: 'https://github.com/beelzebub-labs' },
    { initials: '♥', name: 'Our Sponsors', role: 'The best supporters out there. Thank you.', url: 'https://github.com/sponsors/airscripts' },
];

/**
 * One step of a showreel case: a terminal line (head, line, code, meta, done) or a chat
 * bubble (`krabb` speaks, `you` reply, `voice` is a voice note of the given length).
 */
export type ReelStep =
    | { kind: 'head' | 'line' | 'code' | 'meta' | 'done'; text: string }
    | { kind: 'krabb' | 'you'; text: string }
    | { kind: 'voice'; text: string };

/**
 * The "In Practice" showreel: what a runtime adds on top of a single agent, one capability per
 * case. Every case describes shipped behaviour; keep it that way when adding one.
 */
export const showreel: { key: string; tab: string; title: string; text: string; uses: string[]; steps: ReelStep[] }[] = [
    {
        key: 'intelligence',
        tab: 'Intelligence',
        title: 'Any Model, Local or Remote.',
        text: 'Seven providers ship today: OpenAI, Anthropic, Gemini, OpenRouter, and Codex in the cloud, Ollama and any OpenAI-compatible server on your own hardware. Mix them freely: each channel can use its own, and each conversation can switch.',
        uses: ['Seven providers', 'Local inference', 'Per-channel routing'],
        steps: [
            { kind: 'head', text: 'config.toml' },
            { kind: 'code', text: '[channels.telegram]  provider = "ollama"' },
            { kind: 'code', text: '[channels.slack]  provider = "anthropic"' },
            { kind: 'meta', text: 'Telegram stays on this machine. Slack goes to the cloud.' },
            { kind: 'you', text: '/model list' },
            { kind: 'krabb', text: 'Here are the models your Ollama server offers. Pick one.' },
            { kind: 'done', text: 'Switched this conversation only. No restart.' },
        ],
    },
    {
        key: 'channels',
        tab: 'Channels',
        title: 'One Krabb on Every Channel.',
        text: 'Telegram, Discord, Slack, WhatsApp, Signal, and the terminal run side by side. Each keeps its own conversations until you grant another one a view, in one direction, of exactly the data you name.',
        uses: ['Visibility grants', 'Five channels', 'Terminal'],
        steps: [
            { kind: 'head', text: 'config.toml' },
            { kind: 'code', text: '[[channels.telegram.visibility]]' },
            { kind: 'code', text: 'data = ["context", "files"]' },
            { kind: 'code', text: 'resources = ["channels.discord"]' },
            { kind: 'meta', text: 'Discord can read Telegram. Not the other way round.' },
            { kind: 'you', text: 'On Discord: what did I send you on Telegram this morning?' },
            { kind: 'krabb', text: 'The Q3 budget sheet. It’s in your files, want a summary?' },
        ],
    },
    {
        key: 'memory',
        tab: 'Memory',
        title: 'Memories Your Agents Share.',
        text: 'Krabb remembers facts and preferences per conversation, and a grant shares them with another channel or client. Every memory keeps the conversation it came from, so sharing never merges or overwrites.',
        uses: ['Memory plugin', 'Scoped records', 'Grants'],
        steps: [
            { kind: 'you', text: 'On Slack: I prefer metric units, remember that.' },
            { kind: 'done', text: 'Saved to memory, source: Slack.' },
            { kind: 'head', text: 'Grant' },
            { kind: 'line', text: 'Slack shares memory with the terminal' },
            { kind: 'code', text: '/memory units' },
            { kind: 'line', text: 'Prefers metric units · from Slack' },
        ],
    },
    {
        key: 'data',
        tab: 'Data',
        title: 'Structured Data You Both Use.',
        text: 'Agents keep real databases and tables, not just notes. You read and edit the same records from the terminal, and other channels see them only through a grant, read-only.',
        uses: ['SQLite store', '/data', 'Read-only sources'],
        steps: [
            { kind: 'you', text: 'Track my runs: date, distance, time.' },
            { kind: 'done', text: 'Created table runs in database training.' },
            { kind: 'code', text: '/data training' },
            { kind: 'line', text: 'runs · 3 columns · 12 records' },
            { kind: 'meta', text: 'Telegram reads it through a grant. Changing it there is refused.' },
        ],
    },
    {
        key: 'agents',
        tab: 'Agents',
        title: 'Outside Agents, Under Your Rules.',
        text: 'Hand work to a coding agent over ACP, use any MCP server’s tools, and serve your own named agents to other agents and services over A2A, MCP, or an HTTP API. Every file, command, and tool still goes through your approvals.',
        uses: ['ACP', 'MCP', 'A2A', 'HTTP API'],
        steps: [
            { kind: 'code', text: 'krabb acp --workspace ~/shop "Fix the test"' },
            { kind: 'meta', text: 'Its file edits go through Krabb’s tools and approvals' },
            { kind: 'done', text: 'Patch approved and applied.' },
            { kind: 'code', text: 'krabb mcp add tickets --url …' },
            { kind: 'line', text: 'Tool mcp_tickets_search, asks before each call' },
            { kind: 'head', text: 'Served' },
            { kind: 'line', text: 'research-bot → ops over A2A · grants: read' },
        ],
    },
    {
        key: 'computer',
        tab: 'Computer',
        title: 'It Browses and Uses Apps, Out of Sight.',
        text: 'Krabb drives an isolated Chromium with a clean profile, limited to the sites you allow, and works real desktop apps on a hidden desktop of its own: Linux, macOS, and Windows alike. It sees through screenshots, and every click and keystroke follows your approvals.',
        uses: ['Browser', 'Computer use', 'Hidden desktop', 'Approvals'],
        steps: [
            { kind: 'you', text: 'Export last month’s invoices from the billing app.' },
            { kind: 'head', text: 'Computer' },
            { kind: 'line', text: 'Hidden desktop · screenshot sent to the model' },
            { kind: 'meta', text: 'Click Export · approved' },
            { kind: 'head', text: 'Browser' },
            { kind: 'line', text: 'Chromium · clean profile · allowed: billing.example' },
            { kind: 'done', text: 'Saved 14 invoices to your workspace.' },
        ],
    },
    {
        key: 'roles',
        tab: 'Roles',
        title: 'Many People, Each in Their Own Box.',
        text: 'Every role has its own security preset and its own data. In a group chat a member’s shell stays inside their files, enforced by Landlock, the macOS sandbox, or a Windows AppContainer.',
        uses: ['Roles', 'Presets', 'Sandbox', 'Group chats'],
        steps: [
            { kind: 'you', text: 'Clean up the old logs on the server.' },
            { kind: 'head', text: 'Policy' },
            { kind: 'line', text: 'Role: member · Preset: hardened' },
            { kind: 'code', text: 'rm -r /var/log/old' },
            { kind: 'meta', text: 'Outside this role’s files: the sandbox blocks it' },
            { kind: 'done', text: 'Sent the owner an approval request instead.' },
            { kind: 'krabb', text: 'That needs the owner. I asked them, with my reason.' },
        ],
    },
    {
        key: 'durable',
        tab: 'Durable',
        title: 'Work That Survives a Restart.',
        text: 'Saved tasks are durable. A scheduled run, an approval, or a paused job still waits after a reboot, interrupted requests recover without running twice, and a token cap keeps background work from running away.',
        uses: ['Saved tasks', 'Scheduler', 'Recovery', 'Token caps'],
        steps: [
            { kind: 'head', text: 'Task' },
            { kind: 'line', text: 'Weekly backup report, waiting for your approval' },
            { kind: 'meta', text: 'Token cap: 40k · Used: 12k' },
            { kind: 'line', text: 'Host restarted at 03:12' },
            { kind: 'done', text: 'Task resumed, its approval still pending.' },
            { kind: 'you', text: 'Approve' },
            { kind: 'done', text: 'Report delivered to Slack.' },
        ],
    },
];
