# Resources

A minimal Krabbling needs only the daemon, one intelligence plugin, and one channel or
client. With remote inference, a whole minimal setup can use roughly **50–70 MiB of RAM**,
with near-zero CPU use while idle.

## Table Of Contents

- [Basic Footprint](#basic-footprint)
- [Measuring](#measuring)
- [Reference Results](#reference-results)

## Basic Footprint

| Component | Approximate RSS |
| --- | ---: |
| Daemon | 21 MiB |
| One intelligence plugin, such as Codex | 22–25 MiB |
| One channel, such as Telegram | 24–25 MiB |
| **Minimal setup estimate** | **About 70 MiB** |

Lighter combinations come closer to 50 MiB. For example, the daemon with OpenRouter and the
TUI totals about 56 MiB.

Memory, scheduling, tools, and extra providers and channels are all optional, so install
only the capabilities you need. For a Raspberry Pi or another small board, see
[Single-Board Computers](single-board-computers.md).

> [!NOTE]
> These are approximate Linux aarch64 process-memory figures, not whole-machine RAM
> requirements or a guaranteed ceiling.
>
> - Usage depends on configuration, conversation history, and workload.
> - Leave room for the operating system and other services.
> - CPU use rises while Krabb processes messages and runs tools.
> - Local model inference and extra provider subprocesses need resources beyond these
>   figures.

## Measuring

### Baseline

`make baseline` measures Krabb itself under a fixed reference load and writes a JSON report
to `target/baseline.json`. Set `BASELINE=` for another path.

A scripted model replies after fixed delays, so the numbers measure the host, not
inference. Each of 3 rounds:

1. Queues 8 background tasks of 2-second steps under the standard concurrency preset.
2. Sends 6 foreground questions with 200 ms answers.
3. Pauses and resumes each running background task once.

Then it kills the daemon mid-task and restarts it.

The report covers startup, idle memory and CPU, control acknowledgement, foreground and
background waits, peak memory, storage growth, and recovery. Memory and CPU are read on
Linux only.

> [!NOTE]
> Every push to `main` records the report in CI as a trend. Shared runners vary, so those
> runs are not resource claims.

### Soak With A Real Model

`make soak` runs the same load against a real local model behind any OpenAI-compatible
endpoint, and writes `target/soak.json`. It never runs in CI.

```sh
make soak SOAK_URL=http://127.0.0.1:11434/v1 SOAK_MODEL=<name>
```

| Setting | Effect |
| --- | --- |
| `SOAK_URL` | The OpenAI-compatible endpoint. |
| `SOAK_MODEL` | The model to call. |
| `SOAK_MINUTES` | How long to repeat the load, 30 by default. |

Each answer and step makes a real model call of up to 64 tokens, while the outcome stays
scripted. The report adds the first (cold) inference, warm inference times, and the least
memory the system had available between rounds.

> [!TIP]
> Each wait stops when its model call starts, so it never includes that call's own
> inference. It does include time queued behind other calls to the same model. Compare the
> waits with the inference times to see how much is Krabb.

## Reference Results

Measured on a 4-core Arm Neoverse-N1 at 2.0 GHz with 8 GiB of RAM, running Ubuntu 26.04
and Krabb 0.1.0.

| Measurement | Result |
| --- | ---: |
| Startup until the daemon answers | 90 ms |
| Idle memory: daemon, scripted model plugin | 22 MiB, 15 MiB |
| Control acknowledgement, p50 and p95 | 12 ms, 87 ms |
| Background wait before a step, p50 and p95 | 894 ms, 4.8 s |
| Foreground wait under that load, p50 and p95 | 986 ms, 1.9 s |
| Daemon memory after each of the 3 rounds | 24, 24, 24 MiB |
| Restart after a crash, then interrupted tasks running again | 113 ms, then 239 ms |
