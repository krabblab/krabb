# Engineering Loops

The loops are optional helpers for contributors who use a coding agent. They need the Claude
or Codex CLI and run for a long time. CI, the pull request template, and AGENTS.md stay the
gate every change must pass.

> [!NOTE]
> The loops enforce no standards of their own. Their prompts point the agent at AGENTS.md,
> DESIGN.md, and the [test organization](architecture.md#test-organization), so the loops and
> the docs cannot disagree.

## Table Of Contents

- [Review Loops](#review-loops)
- [Scope And Completion](#scope-and-completion)
- [Contribution Loop](#contribution-loop)
- [Requirements And Backends](#requirements-and-backends)
- [Configuration](#configuration)
- [Reports And Recovery](#reports-and-recovery)
- [Validation Evidence](#validation-evidence)

## Review Loops

The review loops alternate a fresh independent reviewer with a worker that investigates,
fixes, and tests findings. Only independent reviews and host verification establish success.

| Loop | Purpose |
| --- | --- |
| `revloop` | Fix material correctness defects and regressions. |
| `secloop` | Fix reachable security weaknesses. |
| `testloop` | Protect important behavior, and fix confirmed flaky tests. |

```bash
make revloop REVLOOP_ARGS="--global,--agent,codex"
make secloop SECLOOP_ARGS="--global,--agent,claude"
make testloop TESTLOOP_ARGS="--agent,codex"
```

- Make arguments are comma-separated. Direct scripts take ordinary shell arguments:
  `bash krabb-loops/testloop.sh --global --agent codex`.
- Review loops support `--global`, `--clean`, `--verbose`, `--fast`, `--no-fast`, `--agent`,
  and `--help`.
- The legacy `krabb-scripts/revloop.sh` delegates to the shared implementation.

## Scope And Completion

### Scope

1. Uncommitted changes.
2. Otherwise, the branch diff against local `main` or `origin/main`.
3. Otherwise, the latest commit.

`--global` reviews the whole repository.

- Workers keep unrelated changes, and establish a defect before changing production code.
- Review loops follow the shared [Rust conventions](../krabb-loops/prompts/rust.md) and
  [test organization](architecture.md#test-organization).

### When A Loop Is Done

A loop runs until three consecutive independent reviews have no blocking findings or
unresolved investigations, and comprehensive verification passes after the last worker.

- Findings, unanswered questions, and product or test failures trigger more worker cycles.
- Read-only reviewers hand reproductions that need writes to workers, and build gates to the
  host. Those restrictions alone are not findings.
- Each review gets the latest evidence. Non-blocking findings stay visible.

### What Counts As A Finding

| Loop | A Report Needs |
| --- | --- |
| Security | A reachable attack path, evidence, impact, and regression checks. |
| Tests | A concrete contract, or a reproducible intermittent failure. |

- Workers investigate synchronization, shared state, ordering, clocks, and external
  dependencies, then repeat the affected tests under the relevant conditions.
- Blind retries, sleeps, ignored tests, weakened assertions, and coverage-only changes never
  establish success.

> [!IMPORTANT]
> Execution failures, missing prerequisites, interruptions, and explicit cycle budgets return
> non-success, and never count as clean convergence. Review loops do not commit, push, or
> publish.

## Contribution Loop

`make contribloop` handles a contribution after implementation:

1. Empty `PLAN.md` and `IMPLEMENTATION.md`.
2. Run `make gate`, and repair failures.
3. Create a branch.
4. Commit with a lowercase conventional title without a scope.
5. Push to `origin`.
6. Create a draft PR.
7. Wait for CI, and repair until it is green.
8. Mark the PR ready for review.

> [!WARNING]
> Running it authorizes staging and committing all uncommitted changes, pushing the feature
> branch, and creating or updating its PR. Run it in a dedicated working tree, without
> concurrent edits. It never force-pushes or merges.

### The Pull Request

- It reads recent merged PRs for writing style, and fills the repository template while
  keeping its guidance comments.
- The PR title summarizes the complete change.
- The authenticated GitHub user becomes its assignee, and the change type selects an existing
  label.
- It does not invent linked issues, milestones, or reviewers. A maintainer can add those.

### Before You Run It

- Move future work to `ROADMAP.md`, and durable implementation details to the relevant
  documentation.
- `PLAN.md` and `IMPLEMENTATION.md` are emptied before each verification attempt, so the
  cleanup is part of the verified commit.

### Branch Names

- New branches get a short, single-word name inferred from the full contribution diff, such
  as `multiprovider`.
- The read-only naming agent considers staged, unstaged, and untracked changes.
- Names hold only lowercase letters. Invalid or occupied names trigger another inference,
  from the shared recovery budget.
- Local and remote branch names are reserved, names used as branch prefixes included.
- An existing open PR on the current branch is resumed.
- To choose a name, use `make contribloop CONTRIBLOOP_ARGS="--branch,rt"`, or
  `bash krabb-loops/contribloop.sh --branch rt`. An existing named branch must already be
  checked out.
- A branch whose tree matches the fetched default branch starts from that branch, which
  avoids duplicate commits after a squash merge.

### Waiting For CI

1. The host waits for the `main.yml` pull-request workflow for the exact pushed commit, and
   every reported PR check. Missing or pending checks never count as success.
2. A failed CI run is saved as evidence for a restricted worker.
3. Local verification, a repair commit, another push, and another CI wait follow.
4. This repeats until green. Only then does the host mark the PR ready and exit successfully.

- Skipped conditional jobs are allowed only inside a successful workflow.
- Merge conflicts, external head changes, missing credentials, and other host-operation
  blockers return nonzero and keep the evidence. They never produce a ready result.
- Green describes the checked commit at completion, not future pushes or later changes to
  the base branch.

### Recovering From Local Failures

- Staging new files keeps their verification fingerprint.
- Content changes during verification, metadata preparation, staging, commit hooks, or the CI
  wait trigger fresh verification before publication.
- Failed commit hooks keep their logs for the repair worker. Hooks that already changed files
  trigger verification of those changes first.
- Invalid PR metadata is regenerated, with validation feedback.
- A worker that makes no changes prints its explanation and retries with that feedback and the
  original evidence, from the same repair budget. No-change responses cannot mark the PR
  ready.
- These recovery cycles share the optional repair budget with local test and CI repairs.
- Branch changes, external commits, and agent index mutations stay blockers. Recovery never
  bypasses verification or publishes stale content.

### The Summary

Every run ends with a summary, runs that stop early included: the PR link, each commit the
loop made with its subject, each recovery with its reason, and the evidence folder. Repair
commits are titled `fix: repair contribution checks`, so review them before merging.

### Agentskill

When Agentskill is installed, local verification first runs
`agentskill validate . --signature auto`.

- Contribution workers may correct factual paths, links, and scope metadata in managed
  guidance files when validation fails.
- Policies, restrictions, and signatures must stay intact.
- CI guidance validation stays required.

### Requirements And Settings

The contribution loop needs the same Linux process supervision and authenticated Codex or
Claude backend as the review loops, plus authenticated `gh` and push access to the GitHub
`origin`. Agents reuse the existing restricted runner, and only the host runs verification
and Git or GitHub mutations.

| Setting | Effect |
| --- | --- |
| `KRABB_CONTRIBLOOP_AGENT` | `codex`, `claude`, or `auto` (default). The shared `KRABB_LOOP_*` model settings also apply. |
| Agent timeout | 60 minutes by default. |
| Local verification | 30 minutes each. |
| `--max-repairs N` | Limits recovery cycles across all phases. Zero means unlimited. |
| `--ci-timeout SECONDS` | Limits each CI wait. Default: 3600. |
| `--ci-interval SECONDS` | How often pending CI is checked after the first, immediate check. Default: 300, so `make contribloop CONTRIBLOOP_ARGS="--ci-interval,180"` checks every three minutes. Sleeps are capped at the remaining CI timeout. |

- The contribution script has its own options, shown by `--help`. Review-loop flags such as
  `--global` do not apply.
- Artifacts live under the ignored `.krabb/loops/contrib/<timestamp>/`.
- Run the command again on the same feature branch to resume after resolving a blocker.
- A per-worktree lock rejects a concurrent contribution loop.

## Requirements And Backends

Use Linux or compatible WSL with `/proc`, Bash 4+, Python 3, Git, GNU coreutils, Cargo, Make,
and an authenticated backend.

- Only Codex and Claude Code are supported.
- Every loop defaults to `auto`, which uses Claude when installed and Codex otherwise.
- Set `KRABB_LOOP_AGENT`, a loop-specific override, or `--agent` to pick one.
- Incompatible CLIs fail explicitly.

| Backend | Containment |
| --- | --- |
| Codex | Fresh ephemeral sessions with native read-only or workspace-write containment. A local sandbox preflight checks repository reads. MCP servers, hooks, apps, plugins, browser tools, subagents, and interactive escalation are off. |
| Claude Code | Fresh restricted sessions without persistence or MCP tools. Reviewers get Read, Glob, and Grep, and workers also get Edit and Write. Shell and subagent tools are off. Reviewers need Landlock ABI 3+, and verification runs on the host. |

### Final Gates

- They need the repository toolchain: cargo-llvm-cov, cargo-deny, cargo-audit, Agentskill, and
  Rust 1.96.
- They run `make gate`, documentation and shell checks, all-target and MSRV builds, release
  smoke tests, and dependency audits.
- Agent calls use your configured provider. Automated product tests must not call paid
  provider APIs.

## Configuration

CLI flags override environment settings. Otherwise `KRABB_REVLOOP_*`, `KRABB_SECLOOP_*`,
`KRABB_TESTLOOP_*`, or `KRABB_CONTRIBLOOP_*` overrides `KRABB_LOOP_*`, then the defaults apply.

| Suffix | Default |
| --- | --- |
| `AGENT` | `auto`: Claude, then Codex. |
| `MODEL` | Claude: `claude-opus-5-5`. Codex: `gpt-6.2-sol`. |
| `REASONING` | `high`. `low`, `medium`, `xhigh`, and `max` are accepted. |
| `MAX_CYCLES` | `0`, unlimited. Positive values set an explicit budget. |
| `CLEAN_PASSES` | `3` |
| `OUTPUT` | `clean`. `verbose` prints transcripts. |
| `FAST` | `false`. Applies only to Codex. |
| `TIMEOUT` | `60m` per agent invocation. |
| `VERIFICATION_TIMEOUT` | `30m` per verification phase. |

- Durations take positive integers with an optional `s`, `m`, `h`, or `d`.
- `KRABB_REVLOOP_CODEX_TIMEOUT` is a legacy alias, below the loop-specific `TIMEOUT` and above
  the shared setting.
- Unsupported explicit options fail.
- Model defaults are pinned. Override `MODEL` to change them.

## Reports And Recovery

### Git Hooks

- Contribution commits run the configured Git hooks, in linked worktrees too.
- Tests that create temporary repositories must clear inherited Git repository and
  configuration variables before running Git. Runtime fixtures do this explicitly.
- The loop still stops if a hook or another process unexpectedly moves the branch or HEAD.

### Artifacts

Private run artifacts live under `.krabb/loops/<rev|sec|test>/<run-id>/`. Start with
`latest-orchestrator.json`, `latest-worker.md`, and `latest-verification.log`.

| Extension | Holds |
| --- | --- |
| `.json` | Validated reports. |
| `.response` | Raw responses. |
| `.jsonl` | Event streams. |
| `.md` | Prompts and summaries. |
| `.log` | Transcripts. |
| `.txt` | Plain-text configuration, scope, outcome, and the `latest-run.txt` pointers. |

- Historical artifacts keep their original names.
- Invalid reports are kept, but cannot replace the latest validated report.

### Exit Codes

| Exit | Meaning |
| --- | --- |
| `0` | Verified clean completion. |
| `2` | Invalid configuration, or an unsupported option. |
| `70` | The agent was unavailable, incompatible, failed, or timed out. |
| `71` | Verification unavailable. |
| `72` | An invalid reviewer report. |
| `73` | The explicit cycle budget is exhausted. |
| `74` | Repository or state initialization failed. |
| `75` | Verification timed out. |
| `130`, `143` | Interrupted, terminated. |

### Failures

- Verification timeouts retry once before bounded recovery, and logs keep every attempt.
- Missing final-gate tools stop the run at once.
- Fix environment, network, or resource failures before starting a new run. Never change
  production code or lower gates to hide them.
- Cleanup stops descendant processes.
- Review and redact diagnostics before sharing them.

## Validation Evidence

| Command | Checks |
| --- | --- |
| `make loops` | Deterministic orchestration tests, without provider calls. |
| `make gate` | Repository checks. |
| `KRABB_TEST_CODEX="$(command -v codex)" make loops` | Installed Codex sandbox reads and denied writes, without a model call. |

- The [loop tests](../krabb-loops/tests/) cover scope, backend controls, report validation,
  flaky-test repair, investigation handoff, clean-streak resets, verification recovery,
  artifact formats, and process cleanup.
- They use fake agents, and do not establish a live model's diagnostic quality.
- Native Codex sandbox checks have passed. Authenticated Claude execution has not been
  verified in this environment.
