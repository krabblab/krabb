#!/usr/bin/env python3
"""Drive the AG-UI plugin as Krabb does: this script plays the host, answering the plugin's
model calls with scripted replies, while it talks to the endpoint as a frontend would."""

import http.client
import json
import os
import queue
import re
import secrets
import shutil
import subprocess
import tempfile
import threading


plugin = os.environ.get("KRABB_AG_UI_PLUGIN")

if not plugin:
    raise SystemExit("Set KRABB_AG_UI_PLUGIN to the built plugin executable.")

if not os.path.isfile(plugin):
    raise SystemExit(f"No plugin executable at {plugin}. Build it, then set KRABB_AG_UI_PLUGIN.")

home = tempfile.mkdtemp(prefix="krabb-ag-ui-")
token = secrets.token_hex(24)

environment = {
    **os.environ,
    "KRABB_HOME": home,
    "KRABB_AG_UI_TOKEN": token,
    "KRABB_AG_UI_LISTEN": "127.0.0.1:0",
}

process = subprocess.Popen(
    [plugin],
    stdin=subprocess.PIPE,
    stdout=subprocess.PIPE,
    env=environment,
    encoding="utf-8",
    bufsize=1,
)

# The replies the model gives, one per generation, in order.
replies = queue.Queue()
address = queue.Queue()
writing = threading.Lock()


def send(message):
    with writing:
        process.stdin.write(json.dumps(message) + "\n")
        process.stdin.flush()


def host():
    """Answers the plugin: its listening address, and each model call with the next reply."""

    for line in process.stdout:
        message = json.loads(line)

        found = re.search(r"Serving AG-UI on http://([0-9.:\[\]]+)\.", line)

        if found:
            address.put(found.group(1))

        if message.get("method") != "host/model_stream":
            continue

        reply = replies.get(timeout=30)

        for event in reply.get("stream", []):
            send({"jsonrpc": "2.0", "method": "event",
                  "params": {"callId": message["id"], "event": event}})

        result = {"text": reply.get("text", ""), "stop": "stop", "input": None, "output": None,
                  "events": reply.get("events", [])}

        send({"jsonrpc": "2.0", "id": message["id"], "result": result})


def run(method, path, body=None):
    """The endpoint's answer: its status, and the events of a streamed run."""

    host_name, port = endpoint.rsplit(":", 1)
    connection = http.client.HTTPConnection(host_name, int(port), timeout=60)
    payload = json.dumps(body) if body is not None else ""

    connection.request(method, path, payload, {
        "Authorization": f"Bearer {token}",
        "Content-Type": "application/json",
    })

    response = connection.getresponse()
    text = response.read().decode("utf-8")

    events = [json.loads(line[6:]) for line in text.splitlines() if line.startswith("data: ")]

    return response.status, events


def kinds(events):
    return [event["type"] for event in events]


try:
    threading.Thread(target=host, daemon=True).start()

    send({"jsonrpc": "2.0", "id": 1, "method": "hello", "params": {}})
    send({"jsonrpc": "2.0", "id": 2, "method": "command", "params": {"name": "ag-ui"}})

    endpoint = address.get(timeout=30)

    # The model changes the shared state, then answers with the change applied.
    replies.put({"events": [{"kind": "tool", "name": "state_update", "id": "change",
                             "args": {"operations": [
                                 {"op": "add", "path": "/items/-", "value": "milk"}]}}]})

    replies.put({"text": "Added milk.", "stream": [{"kind": "text", "text": "Added milk."}]})

    status, events = run("POST", "/", {
        "threadId": "shopping",
        "runId": "first",
        "state": {"items": []},
        "messages": [{"id": "u1", "role": "user", "content": "Add milk."}],
    })

    assert status == 200, status
    assert "STATE_DELTA" in kinds(events), kinds(events)
    assert "TOOL_CALL_START" not in kinds(events), kinds(events)
    assert kinds(events)[-1] == "RUN_FINISHED", kinds(events)

    delta = next(event for event in events if event["type"] == "STATE_DELTA")["delta"]

    assert delta == [{"op": "add", "path": "/items/-", "value": "milk"}], delta

    # A frontend that sends only its new message gets the whole thread and state back.
    replies.put({"text": "You have milk."})

    status, events = run("POST", "/", {
        "threadId": "shopping",
        "runId": "second",
        "messages": [{"id": "u2", "role": "user", "content": "What do I have?"}],
    })

    snapshot = next(event for event in events if event["type"] == "MESSAGES_SNAPSHOT")
    contents = [message.get("content") for message in snapshot["messages"]]
    state = next(event for event in events if event["type"] == "STATE_SNAPSHOT")["snapshot"]

    assert "Add milk." in contents and "Added milk." in contents, contents
    assert state == {"items": ["milk"]}, state

    # Forgetting the thread leaves an empty one to reconnect to.
    status, _ = run("DELETE", "/threads/shopping")

    assert status == 204, status

    status, events = run("POST", "/", {"threadId": "shopping", "runId": "third", "messages": []})
    snapshot = next(event for event in events if event["type"] == "MESSAGES_SNAPSHOT")

    assert status == 200 and snapshot["messages"] == [], (status, events)

    print("AG-UI functional check passed.")
finally:
    process.terminate()

    try:
        process.wait(timeout=10)
    except subprocess.TimeoutExpired:
        process.kill()

    shutil.rmtree(home, ignore_errors=True)
