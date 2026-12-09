# Single-Board Computers

Krabb runs on small boards such as a Raspberry Pi. With the model running remotely, the
daemon with one provider and one channel uses about 50 to 70 MiB of RAM. This page says
what a board needs, how to install Krabb on it, and what to expect, with every number
labeled by where it comes from.

## Table Of Contents

- [Requirements](#requirements)
- [Install](#install)
- [Measured](#measured)
- [Estimated For Common Boards](#estimated-for-common-boards)
- [Contribute Your Board](#contribute-your-board)

## Requirements

| Need | Details |
| --- | --- |
| A 64-bit Linux | aarch64, such as 64-bit Raspberry Pi OS. |
| A remote provider on small boards | Boards with 1 GB of RAM or less need a hosted model. A local model needs more memory, on top of Krabb's own. |
| Storage and a network | The home folder stays small for chat. |

> [!NOTE]
> 32-bit boards, such as a Raspberry Pi 2, Zero, or 1, are not supported yet. They are
> planned in the [roadmap](../ROADMAP.md).

## Install

1. Install Krabb.

   ```sh
   curl -fsSL https://raw.githubusercontent.com/krabblab/krabb/main/install.sh | sh
   ```

2. Run the guided setup.

   ```sh
   krabb init
   ```

> [!TIP]
> For the lightest setup, choose a hosted provider and one channel, such as Telegram,
> when `krabb init` asks.

## Measured

Numbers measured on real boards, with one remote provider and one channel, using the
script in [Contribute Your Board](#contribute-your-board). None has been recorded yet.

## Estimated For Common Boards

These estimates come from each board's published specifications and Krabb's measured
footprint of about 50 to 70 MiB for a minimal setup (see [Resources](resources.md)). They
were not measured on the boards themselves.

A small local model here means a quantized model of about one billion parameters, which
needs roughly 1 GB of RAM of its own.

| Board | Processor | RAM | Krabb With A Remote Model | Small Local Model |
| --- | --- | --- | --- | --- |
| Raspberry Pi Zero 2 W | 4× Cortex-A53, 1 GHz | 512 MB | Yes, with little to spare | No |
| Raspberry Pi 3B, 3B+ | 4× Cortex-A53, 1.2–1.4 GHz | 1 GB | Yes | No |
| Raspberry Pi 4B | 4× Cortex-A72, 1.5–1.8 GHz | 1–8 GB | Yes | With 4 GB or more |
| Raspberry Pi 5 | 4× Cortex-A76, 2.4 GHz | 1–16 GB | Yes | With 4 GB or more |
| Orange Pi 5 | Rockchip RK3588S, 8 cores | 4–32 GB | Yes | Yes |
| Radxa ROCK 5B | Rockchip RK3588, 8 cores | 4–16 GB | Yes | Yes |
| NVIDIA Jetson Orin Nano | 6× Cortex-A78AE | 4–8 GB | Yes | Yes |
| Raspberry Pi 2, Zero, 1 | ARM with a 32-bit OS | 256 MB–1 GB | Not yet | No |

## Contribute Your Board

1. Start Krabb and leave it idle.
2. Run the footprint script, from a checkout or straight from the repository. Add
   `-s -- --seconds 30` after `bash` for a shorter window.

   ```sh
   curl -fsSL https://raw.githubusercontent.com/krabblab/krabb/main/krabb-scripts/footprint.sh | bash
   ```

3. Paste the table it prints into a
   [new issue](https://github.com/krabblab/krabb/issues/new), and your board joins
   [Measured](#measured).

The script only reads system files and `krabb version`, and waits a minute to measure idle
CPU. Its table lists the board, RAM, OS, Krabb version, and the memory and idle CPU of the
daemon and its plugins.
