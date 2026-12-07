# Single-Board Computers

Krabb runs on small boards such as a Raspberry Pi: the daemon with one provider and
one channel uses about 50 to 70 MiB of RAM when the model runs remotely. This page says
what a board needs, how to install Krabb on it, and what to expect, with every number
labeled by where it comes from.

## Requirements

- A 64-bit (aarch64) Linux, such as 64-bit Raspberry Pi OS. 32-bit boards, such as a
  Raspberry Pi 2, Zero or 1, are not supported yet; they are planned in the
  [roadmap](../ROADMAP.md).
- A remote intelligence provider on boards with 1 GB of RAM or less. A local model
  needs a board with more memory, and its own RAM comes on top of Krabb's.
- Storage for the home folder, which stays small for chat, and a network connection.

## Install

```sh
curl -fsSL https://raw.githubusercontent.com/krabblab/krabb/main/install.sh | sh
krabb init
```

`krabb init` picks a provider and a channel; choose a hosted provider and one
channel, such as Telegram, for the lightest setup.

## Measured

Numbers measured on real boards, with one remote provider and one channel, using the
script under [Contribute Your Board](#contribute-your-board). None has been recorded
yet.

## Estimated For Common Boards

Derived from each board's published specifications and Krabb's measured footprint
of about 50 to 70 MiB for a minimal setup (see [Resources](resources.md)), not
measured on the boards themselves. A small local model means a quantized model of
about one billion parameters, which needs roughly 1 GB of RAM of its own.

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

With Krabb running and idle, run the footprint script from a checkout or straight
from the repository:

```sh
curl -fsSL https://raw.githubusercontent.com/krabblab/krabb/main/krabb-scripts/footprint.sh | bash
```

Add `-s -- --seconds 30` after `bash` for a shorter window. It only reads system files
and `krabb version`, waits a minute to measure idle CPU, and prints a table with the board, RAM, OS, Krabb version, and the memory and idle CPU of
the daemon and its plugins. Paste it into a
[new issue](https://github.com/krabblab/krabb/issues/new) to add your board to
[Measured](#measured).
