#!/usr/bin/env python3
"""Exercise the computer plugin's isolated macOS desktop: a dedicated account's own session,
reached through Screen Sharing on this Mac, whose helper lists its windows and starts the
program KRABB_COMPUTER_STARTUP names."""

import base64
import json
import os
import select
import struct
import subprocess
import time
import zlib


plugin = os.environ.get("KRABB_COMPUTER_PLUGIN")

if not plugin:
    raise SystemExit("Set KRABB_COMPUTER_PLUGIN to the built plugin executable.")

for name in ("KRABB_COMPUTER_DESKTOP_USER", "KRABB_COMPUTER_DESKTOP_PASSWORD"):
    if not os.environ.get(name):
        raise SystemExit(f"Set {name} to the dedicated desktop account.")

environment = {**os.environ, "KRABB_COMPUTER_MODE": "isolated"}

process = subprocess.Popen(
    [plugin], stdin=subprocess.PIPE, stdout=subprocess.PIPE, env=environment, text=True, bufsize=1
)

next_id = 1
session_id = None


def call(method, arguments=None, host=True, allow_error=False, patience=30):
    global next_id

    started = time.monotonic()

    request_id = next_id

    next_id += 1

    params = {"arguments": arguments or {}}

    if host:
        params["host"] = {"session": "computer-macos", "turn": "macos-turn"}

    process.stdin.write(
        json.dumps({"jsonrpc": "2.0", "id": request_id, "method": method, "params": params})
        + "\n"
    )

    process.stdin.flush()

    deadline = time.monotonic() + patience

    while time.monotonic() < deadline:
        ready, _, _ = select.select([process.stdout], [], [], max(0, deadline - time.monotonic()))

        if not ready:
            break

        response = json.loads(process.stdout.readline())

        if response.get("id") != request_id:
            continue

        print(f"{method} answered in {time.monotonic() - started:.1f}s", flush=True)

        if "error" in response:
            if allow_error:
                return response["error"]

            raise RuntimeError(
                f"{method} failed: {response['error'].get('message', response['error'])}"
            )

        return response.get("result", {})

    raise TimeoutError(f"Timed out waiting for {method}.")


def screenshot():
    """Returns the session's screen as rows of RGB pixels, decoded from the plugin's PNG."""

    # The first picture waits for the account's new session to come up.
    result = call("computer_screenshot", {"session_id": session_id}, patience=90)
    image = base64.b64decode(result["content"][1]["uri"].split(",", 1)[1], validate=True)

    assert image.startswith(b"\x89PNG\r\n\x1a\n")

    data, offset, header = b"", 8, None

    while offset < len(image):
        length, kind = struct.unpack(">I4s", image[offset : offset + 8])
        body = image[offset + 8 : offset + 8 + length]

        if kind == b"IHDR":
            header = struct.unpack(">IIBBBBB", body)
        elif kind == b"IDAT":
            data += body

        offset += 12 + length

    width, height, depth, colour = header[:4]

    assert depth == 8 and colour == 6, header

    return unfilter(zlib.decompress(data), width, height, 4)


def unfilter(data, width, height, size):
    """Undoes PNG's per-row filters and drops alpha, so bytes are real pixel values."""

    stride = width * size
    rows, previous, offset = [], bytearray(stride), 0

    for _ in range(height):
        kind, row = data[offset], bytearray(data[offset + 1 : offset + 1 + stride])

        offset += 1 + stride

        for index in range(stride):
            left = row[index - size] if index >= size else 0
            up = previous[index]
            corner = previous[index - size] if index >= size else 0

            if kind == 1:
                row[index] = (row[index] + left) & 255
            elif kind == 2:
                row[index] = (row[index] + up) & 255
            elif kind == 3:
                row[index] = (row[index] + (left + up) // 2) & 255
            elif kind == 4:
                row[index] = (row[index] + paeth(left, up, corner)) & 255

        rows.append(bytes(byte for index, byte in enumerate(row) if index % size != 3))

        previous = row

    return rows


def paeth(left, up, corner):
    guess = left + up - corner
    to_left, to_up, to_corner = abs(guess - left), abs(guess - up), abs(guess - corner)

    if to_left <= to_up and to_left <= to_corner:
        return left

    return up if to_up <= to_corner else corner


def lit(rows):
    """The share of sampled pixels that are not black."""

    samples = [row[index : index + 3] for row in rows[::16] for index in range(0, len(row), 48)]

    return sum(1 for pixel in samples if max(pixel) > 16) / len(samples)


def middle(rows):
    """The band across the upper middle of the screen, where Spotlight opens."""

    height = len(rows)

    return [row[len(row) // 4 : len(row) * 3 // 4] for row in rows[height // 8 : height // 2]]


def steady():
    """Waits until the screen stops changing on its own, so a later change comes from input."""

    previous = middle(screenshot())

    for _ in range(20):
        time.sleep(2)

        current = middle(screenshot())

        if current == previous:
            return current

        previous = current

    raise AssertionError("The isolated desktop never stopped changing on its own.")


class RunnerProblem(Exception):
    """The runner could not bring up a desktop session, which says nothing about the plugin."""


# Errors the plugin reports when the runner's Screen Sharing session falls over, which it asks
# the caller to answer by opening the desktop again.
REOPEN = "must be opened again"
ATTEMPTS = 3


def open_desktop():
    """Opens the isolated desktop and waits for it to draw, reopening it when the runner's
    session falls over, and returns its dimensions."""

    global session_id

    for attempt in range(1, ATTEMPTS + 1):
        try:
            # Logging a fresh account in through Screen Sharing takes several steps of up to 30
            # seconds each in the plugin, so the default wait would give up while it is in time.
            opened = call("computer_open", patience=120)
            session_id = opened["session_id"]

            assert opened["mode"] == "isolated", opened

            dimensions = call("computer_displays", {"session_id": session_id})

            assert dimensions["width"] > 0 and dimensions["height"] > 0, dimensions

            print(
                f"The isolated desktop is {dimensions['width']}x{dimensions['height']}.", flush=True
            )

            # A fresh account takes one to two minutes to draw its first desktop on CI runners.
            deadline = time.monotonic() + 240

            while (share := lit(screenshot())) < 0.2:
                print(f"The desktop is {share:.0%} lit.", flush=True)

                if time.monotonic() > deadline:
                    raise RunnerProblem("The dedicated account's session never drew its desktop.")

                time.sleep(2)

            return dimensions
        except RuntimeError as error:
            if REOPEN not in str(error):
                raise

            problem = error
        except (RunnerProblem, TimeoutError) as error:
            problem = error

        print(f"Attempt {attempt} of {ATTEMPTS} to open the desktop failed: {problem}", flush=True)

        if session_id:
            try:
                call("computer_close", {"session_id": session_id}, allow_error=True)
            except TimeoutError:
                pass

            session_id = None

        if attempt == ATTEMPTS:
            raise RunnerProblem(str(problem)) from problem

        time.sleep(10)


try:
    call("hello", host=False)

    dimensions = open_desktop()

    if os.environ.get("KRABB_COMPUTER_STARTUP"):
        program = os.path.basename(os.environ["KRABB_COMPUTER_STARTUP"])
        # The helper starts the program in the background once the session runs.
        deadline = time.monotonic() + 120

        while True:
            listed = call("computer_windows", {"session_id": session_id})["windows"]

            if any(window.get("app") == program for window in listed):
                break

            if time.monotonic() > deadline:
                raise AssertionError(f"{program} never listed a window: {listed}")

            time.sleep(2)

        # The windows come from the account's session, never the signed-in person's.
        assert all(window["width"] > 0 for window in listed), listed

        # A window opening later would change the screen during the checks below.
        time.sleep(5)

    before = steady()

    call("computer_keypress", {"session_id": session_id, "key": "cmd+space"})
    time.sleep(3)

    after = middle(screenshot())

    assert after != before, "cmd+space did not open Spotlight on the isolated desktop."

    # Clicking beside Spotlight closes it, which shows that the pointer reaches the session too.
    call("computer_click", {"session_id": session_id, "x": 20, "y": dimensions["height"] // 2})
    time.sleep(3)

    assert middle(screenshot()) != after, "A click did not close Spotlight on the isolated desktop."

    call("computer_close", {"session_id": session_id})

    session_id = None

    print("Isolated macOS desktop integration passed.")
except RunnerProblem as problem:
    # A distinct annotation tells a broken runner apart from a broken plugin at a glance.
    print(f"::error title=Runner problem::{problem}", flush=True)
    raise
finally:
    if session_id:
        try:
            call("computer_close", {"session_id": session_id})
        except Exception:
            pass

    if process.poll() is None:
        try:
            call("shutdown", host=False)
            process.wait(timeout=5)
        except Exception:
            process.terminate()
            process.wait(timeout=5)
