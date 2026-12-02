#!/usr/bin/env python3
"""Drive the ACP plugin as Krabb does: this script plays the host, answering approvals and
passing tool calls to the real tools plugin, while the ACP plugin runs the scripted agent in
agent.py."""

import json
import os
import shutil
import subprocess
import sys
import tempfile


def executable(variable):
    path = os.environ.get(variable)

    if not path or not os.path.isfile(path):
        raise SystemExit(f"No plugin executable at {path}. Build it, then set {variable}.")

    return path


plugin = executable("KRABB_ACP_PLUGIN")
tools_plugin = executable("KRABB_TOOLS_PLUGIN")

home = os.path.realpath(tempfile.mkdtemp(prefix="krabb-acp-"))
workspace = os.path.join(home, "workspace")

os.makedirs(os.path.join(workspace, "sub"))

with open(os.path.join(workspace, "sub", "marker"), "w") as marker:
    marker.write("")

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

# The terminal needs the shell, which Krabb keeps off unless the owner turns it on.
tools_process = subprocess.Popen(
    [tools_plugin],
    stdin=subprocess.PIPE,
    stdout=subprocess.PIPE,
    env={**os.environ, "KRABB_HOME": home, "KRABB_ROOT": workspace, "KRABB_SHELL": "on"},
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


tool_calls = 0


def call_tools(method, params):
    """One request to the tools plugin and its JSON-RPC reply."""

    global tool_calls
    tool_calls += 1

    request = {"jsonrpc": "2.0", "id": tool_calls, "method": method, "params": params}

    tools_process.stdin.write(json.dumps(request) + "\n")
    tools_process.stdin.flush()

    while True:
        line = tools_process.stdout.readline()

        assert line, "the tools plugin closed stdout before answering"

        response = json.loads(line)

        if response.get("id") == tool_calls and "method" not in response:
            return response


def answer(message):
    """The host's reply to one plugin request. The tools plugin's error stays an error."""

    method = message["method"]
    params = message["params"]

    if method == "host/approve":
        questions.append(params["question"])
        return {"id": message["id"], "result": {"approved": answers.pop(0)}}

    if method == "host/tool":
        tools.append(params["name"])

        # The host has approved the call, as it does after a person or auto mode approves.
        arguments = {**params["args"], "workspace": params["workspace"], "approve": True}

        # A confined Windows command reads only the workspace and system folders, and CI's
        # Python lives in the runner's tool cache, so there the call runs as a host whose
        # policy lets commands reach the whole machine. Other systems keep the confinement.
        if sys.platform == "win32":
            arguments["reach"] = "host"

        response = call_tools(params["name"], arguments)

        answered = {"id": message["id"]}

        for key in ("result", "error"):
            if key in response:
                answered[key] = response[key]

        return answered

    raise AssertionError(f"unexpected host method {method}")


try:
    assert "result" in call_tools("hello", {}), "the tools plugin did not start"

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
            send(answer(message))
            continue

        if message.get("id") == 2:
            break

    assert "error" not in message, message

    result = message["result"]

    assert result["text"] == "Reading notes. Done.", result
    assert result["sessionId"] == "functional" and result["stopReason"] == "end_turn", result

    assert len(questions) == 2 and "Edit notes.txt" in questions[0], questions
    assert tools == ["file_read", "file_write", "shell_run", "shell_run", "shell_run"], tools

    with open(os.path.join(workspace, "notes.txt"), encoding="utf-8") as notes:
        assert notes.read() == "fixed\n"

    print("ACP functional check passed.")
finally:
    for child in (process, tools_process):
        child.terminate()

        try:
            child.wait(timeout=10)
        except subprocess.TimeoutExpired:
            child.kill()

    shutil.rmtree(home, ignore_errors=True)
