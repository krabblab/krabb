import { agentPrompt } from '../lib/agents.ts';

import type { APIRoute } from 'astro';

/** The setup prompt for coding agents, which the home page's For Agents tab copies. */
export const GET: APIRoute = () => new Response(agentPrompt(), {
    headers: { 'Content-Type': 'text/plain; charset=utf-8' },
});
