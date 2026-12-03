# Copywriting

How Krabb speaks: in the CLI and TUI, in channels, in errors, and in the docs. Follow these
rules for any text a person reads, whether a person or an agent writes it.
[PRODUCT.md](PRODUCT.md) covers what Krabb does and [DESIGN.md](DESIGN.md) how it looks.

## Table Of Contents

- [Voice](#voice)
- [Language](#language)
- [Words](#words)
- [Messages](#messages)
- [Commands](#commands)
- [Docs](#docs)
- [Project Text](#project-text)

## Voice

- **Plain and professional.** Write like a capable colleague: direct, calm, and exact. No
  hype, jokes at the reader's expense, or emoji in Krabb's own text.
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
| owner | The person Krabb works for, and the role | user, admin (as the owner) |
| task | Work Krabb saves and runs in the background | job |
| channel | A chat service people talk to Krabb through, such as Telegram | bot, chat app |
| client | A program people use Krabb from, such as the TUI | frontend, app |
| approval | A decision someone makes before an action runs | permission prompt, confirmation |
| plugin | A process that adds a capability | extension, add-on |
| home | Krabb's own folder | config folder, data dir |
| workspace | The folder Krabb's tools work in | project folder, root |

Names in code follow the same rule: one word when it stays clear, no vague names such as
`utils`, `helpers`, `common`, `misc`, or `manager`, and tool names as `radix_action`, such
as `file_read` or `task_cancel`.

## Messages

- **Lead with the outcome.** "Saved the new name." or "Nothing changed." comes first.
- **Errors say what happened and the one fix.** End with a plain sentence that names the
  command or setting to use, such as "Run `krabb doctor` to see why." Do not label it
  "Next:" or "Hint:".
- **Result screens** have a headline, a tree of items and details, and at most one next
  action, as plugin output does.
- **Empty states** say there is nothing and how to add something, in one sentence.
- **Never blame the reader.** "That is not an address." is fine; "You entered an invalid
  address." is not.
- **Show limits with their values and units**, such as "at most 2,000 characters".
- **Krabb's reasons are labelled plainly**, as `Reason:` in an approval, never as quotes
  from Krabb.
- **Secrets never appear** in messages, logs, or examples, not even masked.

## Commands

- List every form of a command on its own row: `/history list` and `/history clear`, never
  `/history list|clear`.
- Show placeholders as `<id>` and optional parts as `[--force]`. A suggestion inserts only
  the text before its first placeholder.
- Name the command in full in messages, in backticks: `krabb service restart`.

## Docs

- Headings use Title Case. Each guide opens with one paragraph saying what it covers.
- Wrap prose at 100 columns. Prefer lists and tables to long paragraphs.
- Describe what ships. Planned work belongs in [ROADMAP.md](ROADMAP.md), never in a guide.
- Link to the one place that explains a topic instead of repeating it.

## Project Text

- Commit messages are lowercase conventional commits, such as `fix: keep the reply's place`.
- Changelog entries cover important, user-facing additions, each in one very short
  sentence that starts with a verb.
- Issue titles are Title Cased user stories; pull requests fill every section of the
  template.
