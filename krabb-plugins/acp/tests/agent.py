#!/usr/bin/env python3
"""A scripted ACP v1 agent: it asks its client, the Krabb ACP plugin, for everything a coding
agent needs, and exits with an error as soon as an answer is not the expected one."""

import json
import os
import sys


requests = 100


def send(message):
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", **message}) + "\n")
    sys.stdout.flush()


def receive():
    line = sys.stdin.readline()

    if not line:
        sys.exit(0)

    return json.loads(line)


def ask(method, params):
    """Sends a request to the client and returns its whole reply."""

    global requests
    requests += 1

    send({"id": requests, "method": method, "params": params})

    reply = receive()

    expect(reply.get("id") == requests, f"{method} got a reply for another request: {reply}")

    return reply


def expect(condition, failure):
    if not condition:
        sys.stderr.write(f"ACP agent check failed: {failure}\n")
        sys.exit(3)


def say(session, text):
    send({"method": "session/update", "params": {"sessionId": session, "update": {
        "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": text}}}})


def permission(session, title):
    reply = ask("session/request_permission", {
        "sessionId": session,
        "toolCall": {"toolCallId": title, "title": title, "kind": "edit"},
        "options": [
            {"optionId": "allow", "name": "Allow", "kind": "allow_once"},
            {"optionId": "always", "name": "Always allow", "kind": "allow_always"},
            {"optionId": "reject", "name": "Reject", "kind": "reject_once"},
        ],
    })

    return reply["result"]["outcome"]


def run(session, directory, code):
    """Runs Python code in a terminal at DIRECTORY and returns its finished output."""

    created = ask("terminal/create", {"sessionId": session, "command": sys.executable,
                                      "args": ["-c", code], "cwd": directory})

    expect("result" in created, f"terminal/create: {created}")

    terminal = created["result"]["terminalId"]
    output = ask("terminal/output", {"sessionId": session, "terminalId": terminal})["result"]

    ask("terminal/release", {"sessionId": session, "terminalId": terminal})

    return output


def prompt(session, cwd):
    notes = os.path.join(cwd, "notes.txt")

    say(session, "Reading notes.")

    read = ask("fs/read_text_file", {"sessionId": session, "path": notes, "line": 2, "limit": 1})

    expect(read.get("result") == {"content": "second\n"}, f"read: {read}")

    outside = ask("fs/read_text_file", {"sessionId": session,
                                        "path": os.path.join(os.path.dirname(cwd), "x")})

    expect("error" in outside, f"a read outside the workspace was answered: {outside}")

    approved = permission(session, "Edit notes.txt")

    expect(approved == {"outcome": "selected", "optionId": "allow"}, f"approval: {approved}")

    write = ask("fs/write_text_file", {"sessionId": session, "path": notes, "content": "fixed\n"})

    expect(write.get("result") == {}, f"write: {write}")

    denied = permission(session, "Delete notes.txt")

    expect(denied == {"outcome": "selected", "optionId": "reject"}, f"denial: {denied}")

    created = ask("terminal/create", {
        "sessionId": session,
        "command": sys.executable,
        "args": ["-c", "import sys; print(sys.argv[1])", "it's quoted & safe"],
        "cwd": cwd,
        "outputByteLimit": 1000,
    })

    terminal = created["result"]["terminalId"]

    output = ask("terminal/output", {"sessionId": session, "terminalId": terminal})["result"]

    expect(output["output"].strip() == "it's quoted & safe", f"terminal output: {output}")
    expect(output["exitStatus"]["exitCode"] == 0, f"terminal status: {output}")

    exited = ask("terminal/wait_for_exit", {"sessionId": session, "terminalId": terminal})

    expect(exited["result"]["exitCode"] == 0, f"wait_for_exit: {exited}")

    released = ask("terminal/release", {"sessionId": session, "terminalId": terminal})

    expect(released.get("result") == {}, f"release: {released}")

    gone = ask("terminal/output", {"sessionId": session, "terminalId": terminal})

    expect("error" in gone, f"a released terminal still answered: {gone}")

    # The terminal runs where the agent asked, and nothing runs when that directory is missing.
    # A marker only `sub` holds shows the directory, since the macOS sandbox refuses getcwd.
    here = "import os; print('ran in', 'sub' if os.path.exists('marker') else 'another place')"

    inside = run(session, os.path.join(cwd, "sub"), here)

    expect(inside["output"].strip() == "ran in sub", f"terminal directory: {inside}")

    missing = run(session, os.path.join(cwd, "missing"), here)

    expect("ran in" not in missing["output"], f"ran after a failed cd: {missing}")
    expect(missing["exitStatus"]["exitCode"] == 1, f"failed cd status: {missing}")

    with_env = ask("terminal/create", {"sessionId": session, "command": "make",
                                       "env": [{"name": "CI", "value": "1"}]})

    expect("error" in with_env, f"an environment was dropped silently: {with_env}")

    say(session, " Done.")


def main():
    cwd = None

    while True:
        message = receive()
        method = message.get("method")

        if method == "initialize":
            capabilities = message["params"]["clientCapabilities"]

            expect(capabilities.get("terminal") is True, f"no terminals: {capabilities}")

            expect(capabilities["fs"] == {"readTextFile": True, "writeTextFile": True},
                   f"no files: {capabilities}")

            send({"id": message["id"], "result": {"protocolVersion": 1, "agentCapabilities": {}}})

        elif method == "session/new":
            cwd = message["params"]["cwd"]

            send({"id": message["id"], "result": {"sessionId": "functional"}})

        elif method == "session/prompt":
            prompt(message["params"]["sessionId"], cwd)
            send({"id": message["id"], "result": {"stopReason": "end_turn"}})
            return


main()
