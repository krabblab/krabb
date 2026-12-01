#!/usr/bin/env python3
"""Drive the MCP plugin as Krabb does: connect a stdio and an HTTP MCP server with
`krabb mcp add`, list their tools as the host does, and call them as the model would."""

import http.server
import json
import os
import shutil
import subprocess
import sys
import tempfile
import threading

import server as fixture

plugin = os.environ.get("KRABB_MCP_PLUGIN")

if not plugin or not os.path.isfile(plugin):
    raise SystemExit(f"No plugin executable at {plugin}. Build it, then set KRABB_MCP_PLUGIN.")

here = os.path.dirname(os.path.abspath(__file__))
home = tempfile.mkdtemp(prefix="krabb-mcp-")


class Endpoint(http.server.BaseHTTPRequestHandler):
    """Streamable HTTP: JSON responses, a session ID, and 202 for notifications."""

    def log_message(self, *_):
        pass

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))

        if request.get("method") != "initialize":
            assert self.headers.get("Mcp-Session-Id") == "session-1", dict(self.headers)

        reply = fixture.answer(request)

        if reply is None:
            self.send_response(202)
            self.send_header("Content-Length", "0")
            self.end_headers()
            return

        body = json.dumps(reply).encode()

        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Mcp-Session-Id", "session-1")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


endpoint = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Endpoint)

threading.Thread(target=endpoint.serve_forever, daemon=True).start()

process = subprocess.Popen([plugin], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                           env={**os.environ, "KRABB_HOME": home}, encoding="utf-8", bufsize=1)

calls = 0


def call(method, params, failing=False):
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
            assert ("error" in reply) == failing, (method, reply)

            return reply.get("result", reply.get("error"))


def mcp(*args, failing=False):
    return call("command", {"name": "mcp", "args": list(args)}, failing)


def tools():
    return sorted(tool["name"] for tool in call("tools/list", {})["tools"])


try:
    call("hello", {})

    assert tools() == [], "no servers are connected yet"

    added = mcp("add", "local", "--command", sys.executable, os.path.join(here, "server.py"))

    assert "3 tools" in added["text"], added

    url = f"http://127.0.0.1:{endpoint.server_port}/mcp"

    assert "3 tools" in mcp("add", "remote", "--url", url)["text"]

    assert tools() == ["mcp_local_echo", "mcp_local_fail", "mcp_local_pixel_image",
                       "mcp_remote_echo", "mcp_remote_fail", "mcp_remote_pixel_image"], tools()

    for server in ["local", "remote"]:
        echoed = call(f"mcp_{server}_echo", {"arguments": {"text": "hi"}, "host": {}})

        assert echoed["content"] == [{"kind": "text", "text": "echo: hi"}], echoed

        image = call(f"mcp_{server}_pixel_image", {"arguments": {}, "host": {}})

        assert image["content"][0]["uri"] == "data:image/png;base64,aGk=", image

        failed = call(f"mcp_{server}_fail", {"arguments": {}, "host": {}})

        texts = [item.get("text") for item in failed["content"]]

        assert texts == ["The MCP tool reported an error.", "It failed."], failed

    # The registry is private, and a bad name, a duplicate, or an unsafe URL is refused.
    registry = os.path.join(home, "data", "plugins", "mcp", "servers.json")

    if os.name != "nt":
        assert oct(os.stat(registry).st_mode & 0o777) == "0o600"

    for args in [("add", "Bad Name", "--command", "x"), ("add", "local", "--command", "x"),
                 ("add", "web", "--url", "http://example.com/mcp")]:
        mcp(*args, failing=True)

    assert "local" in mcp("list")["text"]
    assert "Refreshed MCP server local with 3 tools" in mcp("refresh", "local")["text"]
    assert "Removed MCP server remote" in mcp("remove", "remote")["text"]
    assert tools() == ["mcp_local_echo", "mcp_local_fail", "mcp_local_pixel_image"]

    print("MCP functional check passed.")
finally:
    process.terminate()

    try:
        process.wait(timeout=10)
    except subprocess.TimeoutExpired:
        process.kill()

    endpoint.shutdown()
    shutil.rmtree(home, ignore_errors=True)
