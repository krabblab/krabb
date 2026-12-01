#!/usr/bin/env python3
"""A scripted MCP server: `python server.py` speaks stdio, and `serve(port)` speaks Streamable
HTTP. Both offer an echo tool, an image tool, and a tool that always fails."""

import json
import sys

TOOLS = [
    {"name": "echo", "description": "Repeat the text.",
     "inputSchema": {"type": "object", "properties": {"text": {"type": "string"}}}},
    {"name": "Pixel.Image", "description": "Return a one-pixel image.",
     "inputSchema": {"type": "object", "properties": {}}},
    {"name": "fail", "description": "Always fails.", "inputSchema": {"type": "object"}},
]


def answer(request):
    """The JSON-RPC reply to REQUEST, or None for a notification."""

    method = request.get("method")

    if "id" not in request:
        return None

    if method == "initialize":
        result = {"protocolVersion": "2025-06-18", "capabilities": {"tools": {}},
                  "serverInfo": {"name": "fixture", "version": "1"}}
    elif method == "tools/list":
        # Two pages, so a client must follow the cursor.
        if request.get("params", {}).get("cursor") == "page-2":
            result = {"tools": TOOLS[2:]}
        else:
            result = {"tools": TOOLS[:2], "nextCursor": "page-2"}
    elif method == "tools/call":
        name = request["params"]["name"]
        arguments = request["params"].get("arguments", {})

        if name == "echo":
            result = {"content": [{"type": "text", "text": "echo: " + arguments.get("text", "")}]}
        elif name == "Pixel.Image":
            result = {"content": [{"type": "image", "data": "aGk=", "mimeType": "image/png"}]}
        else:
            result = {"isError": True, "content": [{"type": "text", "text": "It failed."}]}
    else:
        return {"jsonrpc": "2.0", "id": request["id"],
                "error": {"code": -32601, "message": "Method not found."}}

    return {"jsonrpc": "2.0", "id": request["id"], "result": result}


def stdio():
    for line in sys.stdin:
        reply = answer(json.loads(line))

        if reply is not None:
            sys.stdout.write(json.dumps(reply) + "\n")
            sys.stdout.flush()


if __name__ == "__main__":
    stdio()
