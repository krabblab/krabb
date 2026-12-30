#!/usr/bin/env python3
"""Exercise the computer plugin's isolated desktop: a disposable Xvfb display on Linux, and a
hidden desktop Krabb owns on Windows."""

import base64
import json
import os
import queue
import subprocess
import sys
import tempfile
import threading
import time


plugin = os.environ.get("KRABB_COMPUTER_PLUGIN")

if not plugin:
    raise SystemExit("Set KRABB_COMPUTER_PLUGIN to the built plugin executable.")

# The application writes down its own process and one that it starts, so the test can see both end.
# Both also end by themselves after two minutes, so a failed test leaves nothing on the machine.
started = tempfile.NamedTemporaryFile(prefix="krabb-computer-", suffix=".txt", delete=False)

started.close()

# Tk invokes a button only once the real cursor is over it, which a hidden desktop never
# moves, so the window reacts to the press itself; posted characters bring no key release.
application = """
import os, subprocess, sys
import tkinter as tk

helper = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(120)"])

with open(PLACE, "a") as file:
    file.write(f"{os.getpid()} {helper.pid}\\n")

root = tk.Tk()
root.title("ready")

# No title bar, so a point means the same spot on every desktop, with or without a window manager.
root.overrideredirect(True)
root.geometry("640x400+0+0")
button = tk.Button(root, text="Click")
button.place(x=20, y=20, width=120, height=40)
button.bind("<ButtonPress-1>", lambda _event: root.title("clicked"))
entry = tk.Entry(root)
entry.place(x=20, y=100, width=400, height=40)
entry.bind("<KeyPress>", lambda _event: root.title("typed"))
root.after(120_000, root.destroy)
root.mainloop()
""".replace("PLACE", repr(started.name))

display = f":{100 + os.getpid() % 30000}"

environment = {
    **os.environ,
    "KRABB_COMPUTER_MODE": "isolated",
    "KRABB_COMPUTER_DISPLAY": display,
    "KRABB_COMPUTER_STARTUP": sys.executable,
    "KRABB_COMPUTER_STARTUP_ARGS": json.dumps(["-c", application]),
}

process = subprocess.Popen(
    [plugin], stdin=subprocess.PIPE, stdout=subprocess.PIPE, env=environment, text=True, bufsize=1
)

next_id = 1
session_id = None
replies = queue.Queue()


# Pipes cannot be polled on Windows, so a thread hands each reply line to the caller.
def read():
    for line in process.stdout:
        replies.put(line)


threading.Thread(target=read, daemon=True).start()


def call(method, arguments=None, host=True):
    global next_id

    request_id = next_id

    next_id += 1

    params = {"arguments": arguments or {}}

    if host:
        params["host"] = {"session": "computer-integration", "turn": "integration-turn"}

    process.stdin.write(
        json.dumps({"jsonrpc": "2.0", "id": request_id, "method": method, "params": params})
        + "\n"
    )

    process.stdin.flush()

    deadline = time.monotonic() + 10

    while time.monotonic() < deadline:
        try:
            line = replies.get(timeout=max(0, deadline - time.monotonic()))
        except queue.Empty:
            break

        response = json.loads(line)

        if response.get("id") != request_id:
            continue

        if "error" in response:
            raise RuntimeError(
                f"{method} failed: {response['error'].get('message', response['error'])}"
            )

        return response.get("result", {})

    raise TimeoutError(f"Timed out waiting for {method}.")


def wait_for_title(title):
    # Starting the application on a hidden desktop can take several seconds on a busy runner;
    # the title is its own signal that it is ready, so the wait only bounds a hang.
    deadline = time.monotonic() + 30

    while time.monotonic() < deadline:
        windows = call("computer_windows", {"session_id": session_id}).get("windows", [])

        if any(window["title"] == title for window in windows):
            return

        time.sleep(0.1)

    raise AssertionError(f"The isolated application did not reach window title {title!r}.")


def is_running(pid):
    if sys.platform == "win32":
        import ctypes

        kernel = ctypes.WinDLL("kernel32", use_last_error=True)

        kernel.OpenProcess.restype = ctypes.c_void_p
        kernel.WaitForSingleObject.argtypes = [ctypes.c_void_p, ctypes.c_uint32]
        kernel.CloseHandle.argtypes = [ctypes.c_void_p]

        synchronize = 0x00100000
        timed_out = 0x102
        handle = kernel.OpenProcess(synchronize, False, pid)

        if not handle:
            return False

        try:
            return kernel.WaitForSingleObject(handle, 0) == timed_out
        finally:
            kernel.CloseHandle(handle)

    # A process that ended but was not collected yet has no command line.
    try:
        with open(f"/proc/{pid}/cmdline", "rb") as file:
            return bool(file.read())
    except OSError:
        return False


def expect_nothing_left():
    with open(started.name) as file:
        pids = [int(pid) for pid in file.read().split()]

    assert pids, "The isolated application did not write down its processes."

    deadline = time.monotonic() + 10

    while any(is_running(pid) for pid in pids):
        left = [pid for pid in pids if is_running(pid)]

        assert time.monotonic() < deadline, f"The closed desktop left processes behind: {left}"

        time.sleep(0.1)


try:
    call("hello", host=False)

    opened = call("computer_open")
    session_id = opened["session_id"]
    dimensions = call("computer_displays", {"session_id": session_id})

    # Xvfb has the size the plugin chose; a hidden desktop has the screen's.
    if sys.platform.startswith("linux"):
        assert (dimensions["width"], dimensions["height"]) == (1280, 720)
    else:
        assert dimensions["width"] > 0 and dimensions["height"] > 0, dimensions

    wait_for_title("ready")

    screenshot = call("computer_screenshot", {"session_id": session_id})
    image_uri = screenshot["content"][1]["uri"]

    assert image_uri.startswith("data:image/png;base64,")

    image = base64.b64decode(image_uri.split(",", 1)[1], validate=True)

    assert image.startswith(b"\x89PNG\r\n\x1a\n")
    assert screenshot["metadata"]["width"] == dimensions["width"]

    call("computer_click", {"session_id": session_id, "x": 60, "y": 40})
    wait_for_title("clicked")
    call("computer_click", {"session_id": session_id, "x": 80, "y": 120})
    call("computer_type", {"session_id": session_id, "text": "Krabb desktop fixture"})
    wait_for_title("typed")

    call("computer_close", {"session_id": session_id})

    session_id = None

    expect_nothing_left()

    # Windows ends them for a plugin that crashed, too.
    if sys.platform == "win32":
        session_id = call("computer_open")["session_id"]

        wait_for_title("ready")

        session_id = None

        process.kill()
        process.wait(timeout=5)
        expect_nothing_left()

    print("Isolated desktop computer integration passed.")
finally:
    try:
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
    finally:
        os.unlink(started.name)
