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
