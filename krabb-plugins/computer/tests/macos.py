#!/usr/bin/env python3
"""Exercise the computer plugin's isolated macOS desktop: a dedicated account's own session,
reached through Screen Sharing on this Mac."""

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


def call(method, arguments=None, host=True, allow_error=False):
    global next_id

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

    deadline = time.monotonic() + 30

    while time.monotonic() < deadline:
        ready, _, _ = select.select([process.stdout], [], [], max(0, deadline - time.monotonic()))

        if not ready:
            break

        response = json.loads(process.stdout.readline())

        if response.get("id") != request_id:
            continue

        if "error" in response:
            if allow_error:
                return response["error"]

            raise RuntimeError(
                f"{method} failed: {response['error'].get('message', response['error'])}"
            )

        return response.get("result", {})

    raise TimeoutError(f"Timed out waiting for {method}.")


def screenshot():
    """Returns the session's screen as raw PNG scanlines, so two pictures can be compared."""
    result = call("computer_screenshot", {"session_id": session_id})
    image = base64.b64decode(result["content"][1]["uri"].split(",", 1)[1], validate=True)

    assert image.startswith(b"\x89PNG\r\n\x1a\n")

    data, offset = b"", 8

    while offset < len(image):
        length, kind = struct.unpack(">I4s", image[offset : offset + 8])

        if kind == b"IDAT":
            data += image[offset + 8 : offset + 8 + length]

        offset += 12 + length

    return zlib.decompress(data)


def lit(scanlines):
    return sum(1 for byte in scanlines[::97] if byte > 16)


def steady():
    """Waits until the screen stops changing on its own, so a later change comes from input."""
    previous = screenshot()

    for _ in range(20):
        time.sleep(2)
        current = screenshot()

        if current == previous:
            return current

        previous = current

    raise AssertionError("The isolated desktop never stopped changing on its own.")


try:
    call("hello", host=False)

    opened = call("computer_open")
    session_id = opened["session_id"]

    assert opened["mode"] == "isolated", opened

    dimensions = call("computer_displays", {"session_id": session_id})

    assert dimensions["width"] > 0 and dimensions["height"] > 0, dimensions

    deadline = time.monotonic() + 90

    while lit(screenshot()) < 1000:
        if time.monotonic() > deadline:
            raise AssertionError("The dedicated account's session never drew its desktop.")

        time.sleep(2)

    refused = call("computer_windows", {"session_id": session_id}, allow_error=True)

    assert "screenshot" in refused.get("message", ""), refused

    before = steady()

    call("computer_keypress", {"session_id": session_id, "key": "cmd+space"})
    time.sleep(3)

    after = screenshot()

    assert after != before, "cmd+space did not change the isolated desktop."

    call("computer_keypress", {"session_id": session_id, "key": "escape"})
    call("computer_close", {"session_id": session_id})

    session_id = None

    print("Isolated macOS desktop integration passed.")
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
