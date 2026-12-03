#!/usr/bin/env python3
"""Drive `krabb api serve` as Krabb does: this script plays the host, answering the plugin's
remote-client calls for one client and one agent, while it calls the server as an OpenAI-style
device that knows only a base URL and a key, and as a native client that answers an approval."""

import http.client
import json
import os
import queue
import re
import subprocess
import tempfile
import threading

plugin = os.environ.get("KRABB_API_PLUGIN")

if not plugin or not os.path.isfile(plugin):
    raise SystemExit(f"No plugin executable at {plugin}. Build it, then set KRABB_API_PLUGIN.")

TOKEN = "partner-token"
home = tempfile.mkdtemp(prefix="krabb-api-serve-")
tasks = {}


def host(method, params):
    """The host's answer to a remote-client call: one client, one agent, and its tasks. A task
    whose text asks to fetch something waits on an approval until it is answered."""

    if params.get("token") != TOKEN:
        return {"error": {"code": -32001, "message": "The remote client token is not valid."}}

    if method == "host/remote.catalog":
        return {"result": {"client": "partner", "operations": []}}

    name, arguments = params["operation"], params.get("arguments") or {}

    if name == "agents_list":
        return {"result": {"client": "partner", "agents": ["assistant"]}}

    if name == "agent_send":
        task = f"task-{len(tasks) + 1}"
        tasks[task] = "blocked" if "fetch" in arguments["text"] else "completed"

        return {"result": {"task": task, "status": "queued", "context": arguments.get("context"),
                           "conversation": "remote-1"}}

    task = arguments.get("task")

    if task not in tasks:
        return {"error": {"code": -32004, "message": "Task not found."}}

    if name in ("task_approve", "task_deny"):
        tasks[task] = "completed" if name == "task_approve" else "failed"

    if tasks[task] == "blocked":
        return {"result": {"task": task, "state": "blocked", "text": None,
                           "approval": {"id": "approval-1", "tool": "web_fetch",
                                        "text": "Fetch the forecast."}}}

    text = "Sunny in Rome." if tasks[task] == "completed" else None

    return {"result": {"task": task, "state": tasks[task], "text": text, "approval": None}}


class Plugin:
    """The plugin process, with the host side of its protocol answered on a thread."""

    def __init__(self):
        self.process = subprocess.Popen([plugin], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                        env={**os.environ, "KRABB_HOME": home,
                                             "KRABB_API_WAIT": "20"},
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


def call(address, method, path, body=None, token=TOKEN):
    connection = http.client.HTTPConnection(address, timeout=60)
    headers = {"Content-Type": "application/json"}

    if token:
        headers["Authorization"] = f"Bearer {token}"

    connection.request(method, path, json.dumps(body) if body is not None else None, headers)

    response = connection.getresponse()

    return response.status, response.read().decode()


server = Plugin()

try:
    server.send({"id": 1, "method": "hello", "params": {}})

    server.send({"id": 2, "method": "command", "params": {
        "name": "api", "args": ["serve", "--listen", "127.0.0.1:0"]}})

    banner = server.events.get(timeout=30)
    address = re.search(r"http://([0-9.:]+)/v1", banner).group(1)

    status, body = call(address, "GET", "/v1/models")

    assert status == 200 and json.loads(body)["data"][0]["id"] == "assistant", body
    assert call(address, "GET", "/v1/models", token=None)[0] == 401
    assert call(address, "GET", "/v1/models", token="guess")[0] == 401

    # A device that sends its own model name and the whole chat every time.
    chat = {"model": "gpt-4o", "messages": [{"role": "user", "content": "Hi."},
                                            {"role": "assistant", "content": "Hello."},
                                            {"role": "user", "content": "Weather in Rome?"}]}

    status, body = call(address, "POST", "/v1/chat/completions", chat)
    reply = json.loads(body)

    assert status == 200 and reply["choices"][0]["message"]["content"] == "Sunny in Rome.", body

    status, body = call(address, "POST", "/v1/chat/completions", {**chat, "stream": True})

    assert status == 200 and '"content": "Sunny in Rome."' in body.replace('":"', '": "'), body
    assert body.rstrip().endswith("data: [DONE]"), body

    # An action that needs approval is never run silently.
    status, body = call(address, "POST", "/v1/messages",
                        {"agent": "assistant", "text": "Please fetch the forecast."})

    waiting = json.loads(body)

    assert status == 202 and waiting["approval"]["text"] == "Fetch the forecast.", body

    status, body = call(address, "POST", f"/v1/tasks/{waiting['task']}/approve",
                        {"approval": waiting["approval"]["id"]})

    assert status == 200 and json.loads(body)["text"] == "Sunny in Rome.", body

    print("API serve: OpenAI-compatible and native routes answered through Krabb's grants.")
finally:
    server.stop()
