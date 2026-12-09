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
 * The "In Practice" showreel: one everyday job, then what a runtime adds on top of an agent.
 * Every case describes shipped behaviour; keep it that way when adding one.
 */
export const showreel: { key: string; tab: string; title: string; text: string; uses: string[]; steps: ReelStep[] }[] = [
    {
        key: 'briefing',
        tab: 'Briefing',
        title: 'A Morning Briefing, or Anything Else.',
        text: 'One job out of endless ones, on whichever channel you live in: Telegram, Discord, Slack, WhatsApp, Signal, or the terminal. Here, a scheduled task reads the sites you follow and sends a summary, and a voice reply is transcribed locally.',
        uses: ['Any channel', 'Scheduler', 'Browser', 'Whisper'],
        steps: [
            { kind: 'head', text: 'Task' },
            { kind: 'line', text: 'Morning briefing, every day at 07:30' },
            { kind: 'meta', text: 'Channel: Telegram · Intelligence: Ollama' },
            { kind: 'done', text: 'Sent the summary to Telegram.' },
            { kind: 'krabb', text: 'Good morning. Three stories from your sites today, starting with the one you starred.' },
            { kind: 'voice', text: '0:12' },
        ],
    },
    {
        key: 'agents',
        tab: 'Agents',
        title: 'Agents Call Your Agents.',
        text: 'Name agents on one Krabb and let other agents and editors reach them over A2A or MCP. Each client gets its own token and grants, and every call runs under the same policy.',
        uses: ['A2A', 'MCP', 'Named agents', 'Per-client grants'],
        steps: [
            { kind: 'head', text: 'A2A' },
            { kind: 'line', text: 'research-bot → ops: “Is the staging disk healthy?”' },
            { kind: 'meta', text: 'Client: research-bot · Grants: read' },
            { kind: 'done', text: 'ops answered over A2A.' },
            { kind: 'head', text: 'MCP' },
            { kind: 'line', text: 'Your editor calls the docs agent as a tool' },
            { kind: 'done', text: 'Returned the four guides that match.' },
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
        text: 'Saved tasks are durable. An approval still waits after a reboot, interrupted requests recover, and a token cap keeps background work from running away.',
        uses: ['Saved tasks', 'Recovery', 'Token caps'],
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
    {
        key: 'updates',
        tab: 'Updates',
        title: 'Updates Without Downtime.',
        text: 'krabb update hands each busy plugin over live while other channels keep talking, previews state migrations first, and rolls back by itself if a step fails.',
        uses: ['krabb update', 'Live handover', 'Rollback'],
        steps: [
            { kind: 'code', text: 'krabb update' },
            { kind: 'line', text: 'telegram: handed over live, no pause' },
            { kind: 'line', text: 'memory: state migration previewed' },
            { kind: 'meta', text: 'Discord and Slack kept answering meanwhile' },
            { kind: 'done', text: 'Updated Krabb and 2 plugins. Recovery point kept.' },
        ],
    },
    {
        key: 'api',
        tab: 'API',
        title: 'Your Agents, Behind One API.',
        text: 'Call named agents from any service or device over HTTP, natively or through OpenAI-compatible routes. Approvals, pauses, and steering are calls too.',
        uses: ['HTTP API', 'OpenAI-compatible', 'Task control'],
        steps: [
            { kind: 'code', text: 'POST /v1/messages  agent: support' },
            { kind: 'meta', text: 'Client: shop-backend · Preset: restricted' },
            { kind: 'line', text: '“Where is order 4417?”' },
            { kind: 'done', text: 'Task done, reply ready.' },
            { kind: 'krabb', text: 'It shipped on Tuesday and arrives on Thursday.' },
        ],
    },
];
