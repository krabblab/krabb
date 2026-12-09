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

/** The "In Practice" showreel: real jobs, each on a different channel and plugin set. */
export const showreel: { key: string; tab: string; title: string; text: string; uses: string[]; steps: ReelStep[] }[] = [
    {
        key: 'briefing',
        tab: 'Briefing',
        title: 'Your Morning Briefing, on Telegram.',
        text: 'One scheduled task reads the sites you follow and sends you a summary. Reply with a voice note, and a local Whisper plugin transcribes it.',
        uses: ['Scheduler', 'Browser', 'Telegram', 'Ollama'],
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
        key: 'approvals',
        tab: 'Approvals',
        title: 'It Asks Before It Acts.',
        text: 'Krabb can run commands, but anything outside its preset waits for you. Allow once, always, or deny, right in the chat you are in.',
        uses: ['Tools', 'Discord', 'Standard preset'],
        steps: [
            { kind: 'you', text: 'Ship the release branch.' },
            { kind: 'head', text: 'Approval' },
            { kind: 'line', text: 'Run a shell command?' },
            { kind: 'code', text: 'git push origin main' },
            { kind: 'meta', text: 'Reason: Publish the release branch.' },
            { kind: 'you', text: 'Allow once' },
            { kind: 'done', text: 'Pushed main to origin.' },
        ],
    },
    {
        key: 'voice',
        tab: 'Voice',
        title: 'Say It, and It Is Scheduled.',
        text: 'Send a voice note from WhatsApp. Whisper transcribes it on your machine, and Krabb turns it into a reminder that comes back on time.',
        uses: ['Whisper', 'Scheduler', 'WhatsApp'],
        steps: [
            { kind: 'voice', text: '0:07' },
            { kind: 'meta', text: 'Transcribed locally with Whisper' },
            { kind: 'line', text: '“Remind me to call the vet tomorrow at nine.”' },
            { kind: 'head', text: 'Task' },
            { kind: 'done', text: 'Reminder set for tomorrow at 09:00.' },
            { kind: 'krabb', text: 'Done. I will ping you here at nine.' },
        ],
    },
    {
        key: 'memory',
        tab: 'Memory',
        title: 'It Remembers What Matters.',
        text: 'Tell Krabb once, and it saves a scoped memory it can search later, on any channel. Ask days after, and the answer is there.',
        uses: ['Memory', 'Signal'],
        steps: [
            { kind: 'you', text: 'Remember: Anna’s birthday is March 14.' },
            { kind: 'done', text: 'Saved to memory.' },
            { kind: 'meta', text: 'Scope: you · Channel: Signal' },
            { kind: 'you', text: 'When is Anna’s birthday?' },
            { kind: 'krabb', text: 'March 14. That is in nine days.' },
        ],
    },
    {
        key: 'handoff',
        tab: 'Hand-off',
        title: 'Big Jobs Run in the Background.',
        text: 'Long work goes to an external agent through the Runner, while you keep chatting. Krabb reports back when it is done.',
        uses: ['Runner', 'Codex', 'Slack'],
        steps: [
            { kind: 'you', text: 'The checkout test keeps failing. Can you fix it?' },
            { kind: 'head', text: 'Hand-off' },
            { kind: 'line', text: 'Runner: Codex, in ~/code/shop' },
            { kind: 'meta', text: 'Running in the background · Channel: Slack' },
            { kind: 'done', text: 'Codex finished: 1 test fixed, 2 files changed.' },
            { kind: 'krabb', text: 'Fixed. The test waited on a timer it never advanced. The diff is in your workspace.' },
        ],
    },
];
