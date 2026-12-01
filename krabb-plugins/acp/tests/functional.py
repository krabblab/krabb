#!/usr/bin/env python3
"""Drive the ACP plugin as Krabb does: this script plays the host, answering approvals and
the confined file and shell tools, while the plugin runs the scripted agent in agent.py."""

import json
import os
import shutil
import subprocess
import sys
import tempfile


plugin = os.environ.get("KRABB_ACP_PLUGIN")

if not plugin:
    raise SystemExit("Set KRABB_ACP_PLUGIN to the built plugin executable.")

if not os.path.isfile(plugin):
    raise SystemExit(f"No plugin executable at {plugin}. Build it, then set KRABB_ACP_PLUGIN.")

home = tempfile.mkdtemp(prefix="krabb-acp-")
workspace = os.path.join(home, "workspace")

os.makedirs(workspace)

with open(os.path.join(workspace, "notes.txt"), "w", newline="\n") as notes:
    notes.write("first\nsecond\nthird\n")

agent = os.path.join(os.path.dirname(os.path.abspath(__file__)), "agent.py")

environment = {
    **os.environ,
    "KRABB_HOME": home,
    "KRABB_ACP_COMMAND": sys.executable,
    "KRABB_ACP_ARGS": json.dumps([agent]),
}

process = subprocess.Popen(
    [plugin],
    stdin=subprocess.PIPE,
    stdout=subprocess.PIPE,
    env=environment,
    encoding="utf-8",
    bufsize=1,
)

# The person's answers to the agent's permission requests, in order.
answers = [True, False]
questions = []
tools = []
text = []


def send(message):
    process.stdin.write(json.dumps({"jsonrpc": "2.0", **message}) + "\n")
    process.stdin.flush()


def tool(name, args):
    """Plays Krabb's tools plugin inside the workspace the plugin selected."""

    root = args["workspace"]

    tools.append(name)

    if name == "file_read":
        with open(os.path.join(root, args["path"]), encoding="utf-8", newline="") as file:
            return {"text": file.read()}

    if name == "file_write":
        with open(os.path.join(root, args["path"]), "w", encoding="utf-8", newline="") as file:
            file.write(args["text"])

        return {"ok": True}

    if name == "shell_run":
        ran = subprocess.run(args["command"], shell=True, cwd=root, capture_output=True,
                             text=True, timeout=60)

        return {"status": ran.returncode, "stdout": ran.stdout, "stderr": ran.stderr,
                "truncated": False}

    raise AssertionError(f"unexpected tool {name}")


def answer(message):
    method = message["method"]
    params = message["params"]

    if method == "host/approve":
        questions.append(params["question"])
        return {"approved": answers.pop(0)}

    if method == "host/tool":
        return tool(params["name"], {**params["args"], "workspace": params["workspace"]})

    raise AssertionError(f"unexpected host method {method}")


try:
    send({"id": 1, "method": "hello", "params": {}})

    send({"id": 2, "method": "command", "params": {
        "name": "acp", "args": ["--workspace", workspace, "Fix the notes."], "json": True}})

    while True:
        line = process.stdout.readline()

        assert line, "the plugin closed stdout before answering"

        message = json.loads(line)

        if message.get("method") == "event":
            text.append(message["params"]["event"].get("text", ""))
            continue

        if "method" in message:
            send({"id": message["id"], "result": answer(message)})
            continue

        if message.get("id") == 2:
            break

    assert "error" not in message, message

    result = message["result"]

    assert result["text"] == "Reading notes. Done.", result
    assert result["sessionId"] == "functional" and result["stopReason"] == "end_turn", result

    assert len(questions) == 2 and "Edit notes.txt" in questions[0], questions
    assert tools == ["file_read", "file_write", "shell_run"], tools

    with open(os.path.join(workspace, "notes.txt"), encoding="utf-8") as notes:
        assert notes.read() == "fixed\n"

    print("ACP functional check passed.")
finally:
    process.terminate()

    try:
        process.wait(timeout=10)
    except subprocess.TimeoutExpired:
        process.kill()

    shutil.rmtree(home, ignore_errors=True)
