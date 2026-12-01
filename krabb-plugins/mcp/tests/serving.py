#!/usr/bin/env python3
"""Drive `krabb mcp serve` as Krabb does: this script plays the host, answering the plugin's
remote-client calls for one client and one agent, while it talks to the server as an MCP client,
first over Streamable HTTP and then over stdio."""

import http.client
import json
import os
import queue
import re
import shutil
import subprocess
import tempfile
import threading

plugin = os.environ.get("KRABB_MCP_PLUGIN")

if not plugin or not os.path.isfile(plugin):
    raise SystemExit(f"No plugin executable at {plugin}. Build it, then set KRABB_MCP_PLUGIN.")

TOKEN = "partner-token"
READER = "reader-token"
home = tempfile.mkdtemp(prefix="krabb-mcp-serve-")
tasks = {}


def operation(name, mutates):
    return {"name": name, "description": f"Run {name}.", "mutates": mutates,
            "input": {"type": "object", "properties": {}}}


def host(method, params):
    """The host's answer to a remote-client call: one client, one agent, and its tasks. The
    reader token is granted only `read`."""

    if params.get("token") not in (TOKEN, READER):
        return {"error": {"code": -32001, "message": "The remote client token is not valid."}}

    if method == "host/remote.catalog":
        operations = [operation("agents_list", False), operation("task_read", False)]

        if params["token"] == TOKEN:
            operations += [operation("agent_send", True), operation("task_cancel", True)]

        return {"result": {"client": "partner", "agents": ["travel"], "operations": operations}}

    if method != "host/remote.call":
        return {"error": {"code": -32601, "message": "Unexpected."}}

    name, arguments = params["operation"], params.get("arguments") or {}

    if name in ("agent_send", "task_cancel") and params["token"] == READER:
        return {"error": {"code": -32005, "message": "This client is not granted that operation."}}

    if name == "agents_list":
        return {"result": {"client": "partner", "agents": ["travel"]}}

    if name == "agent_send":
        if arguments["agent"] != "travel":
            return {"error": {"code": -32003, "message": "This client may not reach that agent."}}

        task = f"task-{len(tasks) + 1}"
        tasks[task] = "completed"

        return {"result": {"task": task, "status": "queued", "context": arguments.get("context")}}

    if name in ("task_read", "task_cancel"):
        if arguments["task"] not in tasks:
            return {"error": {"code": -32004, "message": "Task not found."}}

        if name == "task_cancel":
            return {"error": {"code": -32002, "message": "The task has already ended."}}

        return {"result": {"task": arguments["task"], "state": "completed",
                           "text": "Take the train.", "context": "holiday"}}

    return {"error": {"code": -32602, "message": "This operation does not exist."}}


class Plugin:
    """The plugin process, with the host side of its protocol answered on a thread."""

    def __init__(self):
        self.process = subprocess.Popen([plugin], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                        env={**os.environ, "KRABB_HOME": home},
                                        encoding="utf-8", bufsize=1)

        self.events = queue.Queue()
        self.lock = threading.Lock()

        threading.Thread(target=self.read, daemon=True).start()

    def send(self, message):
        with self.lock:
            self.process.stdin.write(json.dumps({"jsonrpc": "2.0", **message}) + "\n")
            self.process.stdin.flush()

    def read(self):
        for line in self.process.stdout:
            message = json.loads(line)

            if message.get("method") == "event":
                self.events.put(message["params"]["event"].get("text", ""))
            elif str(message.get("method", "")).startswith("host/"):
                self.send({"id": message["id"], **host(message["method"], message["params"])})

    def stop(self):
        self.process.terminate()

        try:
            self.process.wait(timeout=10)
        except subprocess.TimeoutExpired:
            self.process.kill()


def tool(name, arguments, id):
    return {"jsonrpc": "2.0", "id": id, "method": "tools/call",
            "params": {"name": name, "arguments": arguments}}


def check(answer):
    """The same MCP conversation over either transport."""

    initialized = answer({"jsonrpc": "2.0", "id": 1, "method": "initialize",
                          "params": {"protocolVersion": "2025-06-18", "capabilities": {}}})

    assert initialized["result"]["protocolVersion"] == "2025-06-18", initialized

    listed = answer({"jsonrpc": "2.0", "id": 2, "method": "tools/list"})
    names = sorted(item["name"] for item in listed["result"]["tools"])

    assert names == ["agent_send", "agents_list", "task_cancel", "task_read"], names

    agents = answer(tool("agents_list", {}, 3))["result"]

    assert agents["structuredContent"]["agents"] == ["travel"], agents

    sent = answer(tool("agent_send", {"agent": "travel", "text": "To Lyon?",
                                      "context": "holiday"}, 4))["result"]

    task = sent["structuredContent"]["task"]

    read = answer(tool("task_read", {"task": task}, 5))["result"]

    assert read["structuredContent"]["text"] == "Take the train.", read

    for name, arguments, text in [
        ("agent_send", {"agent": "private", "text": "x"}, "may not reach"),
        ("task_read", {"task": "task-99"}, "not found"),
        ("task_cancel", {"task": task}, "already ended"),
    ]:
        refused = answer(tool(name, arguments, 6))["result"]

        assert refused["isError"] is True and text in refused["content"][0]["text"], refused

    unknown = answer({"jsonrpc": "2.0", "id": 7, "method": "resources/list"})

    assert unknown["error"]["code"] == -32601, unknown


def post(address, body, token=TOKEN, origin=None, method="POST"):
    connection = http.client.HTTPConnection(address, timeout=30)
    headers = {"Content-Type": "application/json"}

    if token:
        headers["Authorization"] = f"Bearer {token}"

    if origin:
        headers["Origin"] = origin

    connection.request(method, "/mcp", json.dumps(body) if body is not None else None, headers)

    response = connection.getresponse()
    text = response.read().decode()

    return response.status, json.loads(text) if text else None


try:
    # Streamable HTTP.
    server = Plugin()

    server.send({"id": 1, "method": "hello", "params": {}})

    server.send({"id": 2, "method": "command", "params": {
        "name": "mcp", "args": ["serve", "--listen", "127.0.0.1:0"]}})

    banner = server.events.get(timeout=30)
    address = re.search(r"http://([0-9.:]+)/mcp", banner).group(1)

    check(lambda body: post(address, body)[1])

    note = {"jsonrpc": "2.0", "method": "notifications/initialized"}

    assert post(address, note)[0] == 202
    assert post(address, note, token=None)[0] == 401
    assert post(address, tool("agents_list", {}, 1), token="guess")[0] == 401
    assert post(address, note, origin="https://evil.example")[0] == 403
    assert post(address, note, origin="http://localhost:3000")[0] == 202
    assert post(address, None, method="GET")[0] == 405

    # A client granted only `read` sees and runs only the read-only tools.
    listed = post(address, {"jsonrpc": "2.0", "id": 1, "method": "tools/list"}, token=READER)[1]
    reading = sorted(item["name"] for item in listed["result"]["tools"])

    assert reading == ["agents_list", "task_read"], reading

    refused = post(address, tool("agent_send", {"agent": "travel", "text": "x"}, 2),
                   token=READER)[1]["result"]

    assert refused["isError"] is True and "not granted" in refused["content"][0]["text"], refused

    server.stop()

    # stdio: the CLI relays its input as notes, and output comes back as events.
    server = Plugin()

    server.send({"id": 1, "method": "hello", "params": {}})

    server.send({"id": 2, "method": "command", "params": {
        "name": "mcp", "args": ["serve", "--stdio"], "token": TOKEN}})

    def stdio(body):
        server.send({"method": "stdin", "params": {"line": json.dumps(body)}})

        return json.loads(server.events.get(timeout=30))

    check(stdio)

    # A client may send many lines at once, and each gets its reply, in order.
    for n in range(300):
        server.send({"method": "stdin", "params": {
            "line": json.dumps({"jsonrpc": "2.0", "id": 100 + n, "method": "ping"})}})

    # More than the 256 events a command may emit, since a session's replies are not counted.
    burst = [json.loads(server.events.get(timeout=30))["id"] for _ in range(300)]

    assert burst == list(range(100, 400)), burst

    server.send({"method": "stdin", "params": {"line": "not json"}})

    assert json.loads(server.events.get(timeout=30))["error"]["code"] == -32700

    server.stop()

    print("MCP server functional check passed.")
finally:
    shutil.rmtree(home, ignore_errors=True)
