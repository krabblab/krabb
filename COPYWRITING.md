# Copywriting

How Krabb speaks: in the CLI and TUI, in channels, in errors, and in the docs. Follow these
rules for any text a person reads, whether a person or an agent writes it.
[PRODUCT.md](PRODUCT.md) covers what Krabb does and [DESIGN.md](DESIGN.md) how it looks.

## Table Of Contents

- [Voice](#voice)
- [Language](#language)
- [Words](#words)
- [Messages](#messages)
- [Terminal Text](#terminal-text)
- [Commands](#commands)
- [Docs](#docs)
- [Project Text](#project-text)

## Voice

- **Plain and professional.** Write like a capable colleague: direct, calm, and exact. No
  hype, jokes at the reader's expense, em dashes, middle dots, or emoji in Krabb's own text.
- **Short.** One idea per sentence, and the fewest words that stay clear.
- **Honest.** Say what happened, what did not, and what Krabb could not check. Never
  claim success without evidence.
- **The reader acts.** Address the reader as "you". In a conversation, Krabb speaks as
  "I"; its own name and personality come from KRAB.md.

## Language

- Everything in the repository is English: code, messages, tests, fixtures, and docs.
- In a conversation, Krabb replies in the person's language, or the one KRAB.md sets.
- Use British or American spelling consistently within a file.

## Words

Use one precise word for each thing, and the same word everywhere.

| Say | For | Not |
| --- | --- | --- |
| agent runtime and OS | What Krabb is, both words in that order, wherever Krabb describes itself | agent OS, agent operating system, runtime alone, framework |
| owner | The person Krabb works for, and the role | user, admin (as the owner); "user" names only the OS account |
| task | Work Krabb saves and runs in the background | job |
| channel | A chat service people talk to Krabb through, such as Telegram | bot, chat app |
| client | A program people use Krabb from, such as the TUI | frontend, app |
| approval | A decision someone makes before an action runs | permission prompt, confirmation |
| plugin | A process that adds a capability | extension, add-on |
| home | Krabb's own folder | config folder, data dir |
| workspace | The folder Krabb's tools work in | project folder, root |

Names in code follow the same rule: one word when it stays clear, and no vague names such
as `utils`, `helpers`, `common`, `misc`, or `manager`. Tool names follow
[DESIGN.md](DESIGN.md#tool-names).

## Messages

- **Lead with the outcome.** "Saved the new name." or "Nothing changed." comes first.
- **Errors say what happened and the one fix**, as a plain sentence that names the command
  or setting to use, such as "Run `krabb doctor` to see why." Do not label it "Next:".
- **Result screens** have a headline, a tree of items and details, and at most one next
  action, as plugin output does.
- **Empty states** say there is nothing and how to add something, in one sentence.
- **Never blame the reader.** "That is not an address." is fine; "You entered an invalid
  address." is not.
- **Show limits with their values and units**, such as "at most 2,000 characters".
- **An approval reads like a conversation.** It opens with the model's own sentence, in the
  person's language and without a label, then shows the exact action in a code block, then
  what Krabb itself knows the action does.
- **Secrets never appear** in messages, logs, or examples, not even masked.

## Terminal Text

These rules cover terminal text: CLI output and errors, chat replies to slash commands, and
TUI messages. Model-facing prompts and tool results are exempt.

- Put one sentence on each line. Merge two short sentences into one rather than sharing
  a line.
- Use no semicolons. Join clauses with "and", "so", or "because", or start a new line.
- Group related lines under a short title, with a blank line before the title and none
  after it.
- In a tree, follow every branch that has details with a blank line before the next
  branch, so each group reads as a block. Branches without details stay on consecutive
  lines.
- Put a question directly above its choices or answer, and one blank line between a
  finished step and the next question.
- Leave questions and steps unnumbered, and state each question's limits and an example,
  such as `Up to 40 characters, for example: Pinch`.
- Offer choices as a vertical list with a `›` marker on the selection, moved with the
  arrow keys. Without a terminal, take the choice from a flag instead.
- Say each thing once. Instead of repeating a summary or printing a file's contents,
  print the command that shows them.
- End every error and failure with one next action, so the person always knows how to recover:
  the command to run, or what to change when no command fits.
- End with the next action as a runnable command, and end that sentence with a period
  like any other.
- Mark finished steps with `✓` and a full sentence that names the kind of thing, such as
  `✓ Installed openai provider.`
- Mark a step that is still to do with `○` in a list that also shows finished ones, and put the
  command that completes it on the next line.
- Set titles, `✓` marks, and the selection in bold Coral, questions in the normal text
  color, hints in faint text, examples in faint italics, and values that must stand out,
  such as links, in bold.
- Keep every line readable without color, because `NO_COLOR`, `TERM=dumb`, and pipes
  print plain text.
- Start every line at the left edge. Don't indent hints, choices, or answers to line up
  under a question, and don't justify text into columns. Blank lines and color carry the
  grouping instead.
- Mark where the person types with a bold Coral `› `, the same marker as a selection.
- Open each title with a bold Coral `▌ `, groups of questions inside a step included. Add
  a `krabb init` step's place, such as `(2/6)`, in faint text when the run has several
  steps.

```text
▌ Identity
What should your Krabb be called?
Up to 40 characters, for example: Pinch
› Pinch

▌ Intelligence (2/6)
Which provider should your Krabb think with?
› OpenAI
  Anthropic
  Ollama Local
  Skip

↑/↓ to move, Enter to choose

✓ Installed openai provider.

Your Krabb is ready.
Chat with it in the terminal with `krabb tui`.
```

## Commands

- In command lists, help, suggestions, and usage replies, give every form of a command its
  own row: `/task pause <id>` and `/task resume <id>`, never `/task pause|resume <id>`.
- Show placeholders as `<id>` and optional parts as `[--force]`. A suggestion inserts only
  the text before its first placeholder.
- Name the command in full in messages, in backticks: `krabb service restart`.

## Docs

Guides in `krabb-docs/` and handbook pages in `krabb-handbook/` are read by people scanning
for one answer and by agents parsing every line, so they are built from structure rather
than prose. No walls of text: a reader gets the value of a section at a glance, and an agent
loads only the section it needs.

- **Shape.** Each guide opens with an H1, one lead paragraph saying what it covers, and a
  Table Of Contents of its H2 sections. Headings use Title Case.
- **Short paragraphs.** At most three sentences, one idea each. When a paragraph grows,
  turn it into a list, a table, or steps.
- **Steps** are numbered lists, one action per item, each starting with a verb. Put the
  command an item runs in a code block right under it.
- **Options and facts** with the same parts (setting, default, effect, or platform and path)
  go in a table, not in a run of sentences. Table headers use Title Case, like headings.
- **Lists** hold parallel items: each starts the same way and ends with a period when it is
  a sentence.
- **Callouts** mark what a reader must not miss, as GitHub alerts: `> [!NOTE]` for useful
  context, `> [!TIP]` for a better way, `> [!IMPORTANT]` for what a step needs, and
  `> [!WARNING]` for data loss or security risk. Use them sparingly, at most a few a page.
- **Code.** Every command, path, setting, and value is in `code`. Show Linux and macOS
  commands in a `sh` block followed directly by the Windows `powershell` block, which the
  site shows as platform tabs.
- **Bold** the one phrase a reader scans for in a list item, never whole sentences.
- **No em dashes** and no semicolons in prose. Use a period, a colon, or a list instead.
- Wrap prose at 100 columns.
- Describe what ships. Planned work belongs in [ROADMAP.md](ROADMAP.md), never in a guide.
- Link to the one place that explains a topic instead of repeating it.
- **Indexes.** Each docs folder has a `README.md` index that links every page with a
  one-line summary, grouped by what a reader wants to do.
- **Navigation.** Section links use the heading's anchor, and anchors other pages link to
  stay stable when a section is rewritten.

## Project Text

- Commit messages are lowercase conventional commits, such as `fix: keep the reply's place`.
- Changelog entries cover important, user-facing additions, each in one very short
  sentence that starts with a verb.
- Issue titles are Title Cased user stories; pull requests fill every section of the
  template.
