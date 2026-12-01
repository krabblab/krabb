#!/usr/bin/env python3
"""Drive the runner plugin as Krabb does: this script plays the host, sending operation requests,
and a local A2A agent that asks a question before it finishes the delegated work."""

import base64
import http.server
import json
import os
import shutil
import subprocess
import tempfile
import threading


plugin = os.environ.get("KRABB_RUNNER_PLUGIN")

if not plugin or not os.path.isfile(plugin):
    raise SystemExit(f"No plugin executable at {plugin}. Build it, then set KRABB_RUNNER_PLUGIN.")

QUESTION = "Which year should the report cover?"
ANSWER = "Use 2025."
REPORT = "The 2025 report is ready."

# The agent issues tokens through OAuth client credentials and accepts only those.
CLIENT = ("krabb", "functional-secret")
ACCESS = "functional-access-token"

# What the remote agent received, and the state of each of its tasks.
answers = []
grants = []
tasks = {}


def task(identifier):
    state, text = tasks[identifier]

    return {"id": identifier, "contextId": "context-1",
            "status": {"state": state, "message": {"parts": [{"text": text}]}}}


class Agent(http.server.BaseHTTPRequestHandler):
    """A local A2A agent: a card, and JSON-RPC that asks one question per task."""

    def log_message(self, *_):
        pass

    def reply(self, body):
        payload = json.dumps(body).encode()

        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)

    def do_GET(self):
        origin = f"http://127.0.0.1:{self.server.server_port}"

        self.reply({"name": "reports", "capabilities": {"streaming": False},
                    "supportedInterfaces": [{"protocolBinding": "JSONRPC",
                                             "url": f"{origin}/rpc"}]})

    def do_POST(self):
        body = self.rfile.read(int(self.headers["Content-Length"]))

        if self.path == "/token":
            expected = "Basic " + base64.b64encode(":".join(CLIENT).encode()).decode()
            granted = self.headers.get("Authorization") == expected

            grants.append(body.decode())

            self.reply({"access_token": ACCESS, "token_type": "Bearer", "expires_in": 3600}
                       if granted else {"error": "invalid_client"})

            return

        if self.headers.get("Authorization") != f"Bearer {ACCESS}":
            self.send_response(401)
            self.send_header("Content-Length", "0")
            self.end_headers()
            return

        request = json.loads(body)
        method = request["method"]
        params = request["params"]

        if method == "SendMessage":
            message = params["message"]
            identifier = message.get("taskId")

            if identifier:
                answers.append((identifier, message["parts"][0]["text"]))

                tasks[identifier] = ("TASK_STATE_WORKING", "Building the report.")
            else:
                identifier = f"remote-{len(tasks) + 1}"
                tasks[identifier] = ("TASK_STATE_INPUT_REQUIRED", QUESTION)

            result = task(identifier)

        elif method == "GetTask":
            identifier = params["id"]

            if tasks[identifier][0] == "TASK_STATE_WORKING":
                tasks[identifier] = ("TASK_STATE_COMPLETED", REPORT)

            result = task(identifier)

        elif method == "CancelTask":
            tasks[params["id"]] = ("TASK_STATE_CANCELED", "Cancelled.")
            result = task(params["id"])

        else:
            self.reply({"jsonrpc": "2.0", "id": request["id"],
                        "error": {"code": -32601, "message": "Method not found."}})

            return

        self.reply({"jsonrpc": "2.0", "id": request["id"], "result": result})


server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Agent)

threading.Thread(target=server.serve_forever, daemon=True).start()

home = tempfile.mkdtemp(prefix="krabb-runner-")

environment = {
    **os.environ,
    "KRABB_HOME": home,
    "KRABB_RUNNER_AGENT_CARD": f"http://127.0.0.1:{server.server_port}/.well-known/agent-card.json",
    "KRABB_RUNNER_TOKEN_URL": f"http://127.0.0.1:{server.server_port}/token",
    "KRABB_RUNNER_CLIENT_ID": CLIENT[0],
    "KRABB_RUNNER_CLIENT_SECRET": CLIENT[1],
}

process = subprocess.Popen([plugin], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                           env=environment, encoding="utf-8", bufsize=1)

calls = 0


def call(method, params):
    """One request to the plugin and its result, which must not be an error."""

    global calls
    calls += 1

    process.stdin.write(json.dumps({"jsonrpc": "2.0", "id": calls, "method": method,
                                    "params": params}) + "\n")

    process.stdin.flush()

    while True:
        line = process.stdout.readline()

        assert line, "the plugin closed stdout before answering"

        reply = json.loads(line)

        if reply.get("id") == calls and "method" not in reply:
            assert "error" not in reply, (method, reply)

            return reply["result"]


def start(identifier):
    return call("operation.start", {"id": identifier, "name": "delegate",
                                    "arguments": {"prompt": "Write the yearly report."}})


try:
    assert call("hello", {})["id"] == "runner"

    operations = call("operation.list", {})["operations"]

    assert [operation["name"] for operation in operations] == ["delegate"], operations

    # The remote agent asks a question, the person answers it, and the same task finishes.
    waiting = start("task-1-operation-1")

    assert waiting["state"] == "waiting" and waiting["detail"] == QUESTION, waiting

    handle = waiting["handle"]

    answered = call("operation.input", {"name": "delegate", "handle": handle, "text": ANSWER})

    assert answered["state"] == "running", answered
    assert answers == [("remote-1", ANSWER)], answers

    done = call("operation.inspect", {"name": "delegate", "handle": handle})

    assert done["state"] == "completed", done

    result = call("operation.result", {"name": "delegate", "handle": handle})

    assert result["result"]["content"][0]["text"] == REPORT, result

    # Another delegated task is cancelled while it waits.
    other = start("task-2-operation-1")
    cancelled = call("operation.cancel", {"name": "delegate", "handle": other["handle"]})

    assert cancelled["state"] == "cancelled", cancelled
    assert len(tasks) == 2 and len(answers) == 1, (tasks, answers)

    # One grant served every request, since the token is kept until it nears expiry.
    assert grants == ["grant_type=client_credentials"], grants

    print("Runner functional check passed.")
finally:
    process.terminate()

    try:
        process.wait(timeout=10)
    except subprocess.TimeoutExpired:
        process.kill()

    server.shutdown()
    shutil.rmtree(home, ignore_errors=True)
