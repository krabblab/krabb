# Tools

These are the tools a model can call in Krabb, grouped by where they come from. A tool
appears only when its source is installed and the conversation's policy allows it.

## Table Of Contents

- [Names](#names)
- [Host](#host)
- [Tools Plugin](#tools-plugin)
- [Memory](#memory)
- [Scheduler](#scheduler)
- [SQLite](#sqlite)
- [AG-UI Plugin](#ag-ui-plugin)
- [Browser Plugin](#browser-plugin)
- [MCP Plugin](#mcp-plugin)
- [Runner Plugin](#runner-plugin)
- [Computer Plugin](#computer-plugin)

## Names

Each tool is named `radix_action`, in snake case.

| Part | Meaning | Example |
| --- | --- | --- |
| `radix` | The area or plugin. | `file`, `browser` |
| `action` | A verb. | `read`, `navigate` |

## Host

Krabb itself owns these tools, and plugins cannot register their names.

| Tool | Purpose |
| --- | --- |
| `task_classify` | Classify a request as fast, thoughtful, or background, and start a background task. |
| `task_list` | List the tasks in this conversation. |
| `task_pause` | Pause a task after its active step settles. |
| `task_resume` | Resume a paused or blocked task. |
| `task_cancel` | Cancel a task and keep its completed effects. |
| `task_steer` | Replace a task's instruction. |
| `task_defer` | Pause a task until an exact time. |
| `task_extend` | Add minutes to a task's inference allowance. |
| `task_checkpoint` | Save a background task's progress and end its step. |
| `task_read` | Read part of a task's saved original request when it was too long to include, or of an earlier result that Krabb shortened. |
| `conversation_command` | Run a conversation command the person asked for in their own words. |
| `settings_change` | Change tools, shell, or approval in this conversation's settings section. |
| `personality_change` | Rewrite KRAB.md or KLAW.md when the person asks Krabb to change itself. |
| `message_send` | Send a message to the schedule's authorized destination during a schedule run. |

## Tools Plugin

| Tool | Purpose |
| --- | --- |
| `file_read` | Read a text file in the workspace. |
| `file_write` | Write a text file in the workspace, with approval. |
| `file_list` | List workspace entries. |
| `file_search` | Search workspace text. |
| `file_patch` | Apply a Git patch to regular files, with approval and shell access. Presets gate it like a Git command. |
| `web_fetch` | Fetch bounded text from a public HTTPS URL. |
| `git_run` | Run an approved Git operation, with shell access. |
| `shell_run` | Run an approved shell command, with shell access. |

## Memory

| Tool | Purpose |
| --- | --- |
| `memory_search` | Search memories visible in this conversation. |
| `memory_remember` | Save a memory in this conversation's scope. |

## Scheduler

| Tool | Purpose |
| --- | --- |
| `schedule_propose` | Schedule a one-time or recurring task the person asked for. |
| `schedule_list` | List schedules with their status, from local administrators only. |
| `schedule_update` | Replace a schedule's destinations. |
| `schedule_pause` | Pause an active schedule. |
| `schedule_resume` | Resume a paused schedule. |
| `schedule_cancel` | Cancel a schedule's future runs. |
| `schedule_run` | Run a schedule now, or rerun a finished one-time task. |
| `schedule_retry` | Retry a task paused after failure or skipped while offline. |

The tools that change one schedule accept its name, such as `squishy-ferret`, or its ID.

## SQLite

| Tool | Purpose |
| --- | --- |
| `data_query` | Create, explore, and change structured databases, tables, and records. |

## AG-UI Plugin

| Tool | Purpose |
| --- | --- |
| `state_update` | Change the shared state of an AG-UI frontend with JSON Patch operations. |

## Browser Plugin

| Tool | Purpose |
| --- | --- |
| `browser_open` | Start an isolated browser session. |
| `browser_close` | Close an owned browser session. |
| `browser_navigate` | Navigate an owned tab to an allowed URL. |
| `browser_tabs` | List tabs in an owned session. |
| `browser_new_tab` | Create a tab in an owned session. |
| `browser_close_tab` | Close a tab in an owned session. |
| `browser_snapshot` | Return visible text and interactive controls. |
| `browser_screenshot` | Capture a viewport, page, or element image. |
| `browser_click` | Click a locator or a point from the latest screenshot. |
| `browser_fill` | Fill an editable locator. |
| `browser_select` | Select an option from a locator. |
| `browser_press` | Press a key or key combination. |
| `browser_scroll` | Scroll an owned tab. |
| `browser_wait` | Wait for a locator. |

## MCP Plugin

The MCP plugin offers each connected server's tools as `mcp_<server>_<tool>`.

> [!NOTE]
> Krabb cannot verify what a server's tool does, so every MCP tool asks for approval unless
> the approval mode is `auto`.

### As A Server

`krabb mcp serve` offers MCP clients these tools. Each reaches only the named agents, tasks,
and conversations of the client's token.

| Tool | Purpose |
| --- | --- |
| `agents_list` | List the agents the client may reach. |
| `agent_send` | Send a message to an agent. |
| `task_read` | Read a task. |
| `task_cancel` | Cancel a task. |
| `task_approve` | Approve the action a task waits on. |
| `task_deny` | Deny it. |
| `approvals_list` | List pending approvals. |
| `conversations_list` | List conversations. |
| `conversation_read` | Read a conversation. |

## Runner Plugin

| Tool | Purpose |
| --- | --- |
| `runner_delegate` | Start an external A2A agent task that the host monitors and resumes. |
| `runner_<operation>` | Run an operation the Runner configuration declares. |

## Computer Plugin

| Tool | Purpose |
| --- | --- |
| `computer_open` | Claim the configured display for this session, after approval. |
| `computer_close` | Release the owned display. |
| `computer_displays` | Read the owned display's dimensions. |
| `computer_windows` | List visible window titles and bounds. |
| `computer_screenshot` | Capture the owned display as an image. |
| `computer_move` | Move the pointer. |
| `computer_click` | Click a mouse button. |
| `computer_double_click` | Double click. |
| `computer_drag` | Drag between two points. |
| `computer_scroll` | Scroll by display steps. |
| `computer_keypress` | Press a key or key combination. |
| `computer_type` | Type text. |
