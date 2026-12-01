#!/usr/bin/env python3
"""Transcribe a real recording through the Whisper plugin with a real local model, as a person
runs it: whisper.cpp's command line, its model, and the plugin's argument template."""

import json
import os
import shutil
import subprocess
import tempfile


def required(name):
    value = os.environ.get(name)

    if not value:
        raise SystemExit(f"Set {name}.")

    return value


plugin = required("KRABB_WHISPER_PLUGIN")
command = required("KRABB_WHISPER_COMMAND")
model = required("KRABB_WHISPER_MODEL")
sample = required("KRABB_WHISPER_SAMPLE")

media = tempfile.mkdtemp(prefix="krabb-whisper-")

try:
    shutil.copy(sample, os.path.join(media, "voice.wav"))

    environment = {
        **os.environ,
        "KRABB_MEDIA": media,
        "KRABB_WHISPER_ARGS": json.dumps(["-m", model, "-nt", "-np", "-f", "{input}"]),
    }

    requests = [
        {"jsonrpc": "2.0", "id": 1, "method": "hello", "params": {}},
        {"jsonrpc": "2.0", "id": 2, "method": "transcribe", "params": {"path": "voice.wav"}},
        {"jsonrpc": "2.0", "id": 3, "method": "shutdown", "params": {}},
    ]

    completed = subprocess.run(
        [plugin],
        input="".join(json.dumps(request) + "\n" for request in requests),
        capture_output=True,
        env=environment,
        encoding="utf-8",
        errors="replace",
        timeout=180,
    )

    answers = {}

    for line in completed.stdout.splitlines():
        message = json.loads(line)

        if "id" in message:
            answers[message["id"]] = message

    transcribed = answers.get(2)

    if not transcribed or "result" not in transcribed:
        raise AssertionError(f"No transcription: {transcribed}\n{completed.stderr[-2000:]}")

    text = transcribed["result"]["text"].lower()

    print(f"Transcribed: {text}")

    assert "ask not what your country can do for you" in text, text

    print("Whisper functional check passed.")
finally:
    shutil.rmtree(media, ignore_errors=True)
