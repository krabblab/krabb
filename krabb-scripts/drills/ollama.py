#!/usr/bin/env python3
"""A stand-in for an Ollama server that always gives the same answer, so a walkthrough can hold
a real conversation without a model, a download, or a paid API: ollama.py PORT

It answers the calls Krabb's Ollama plugin makes and nothing else."""

import json
import sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

ANSWER = 'Hello from a clean machine.'
MODEL = {'name': 'fixture', 'model': 'fixture'}
CONTEXT = 32768


class Ollama(BaseHTTPRequestHandler):
    def do_GET(self):
        if self.path == '/api/tags':
            self.send({'models': [MODEL]})
        elif self.path == '/api/ps':
            # A loaded model reports its context, which sizes Krabb's input and output budgets.
            self.send({'models': [{**MODEL, 'context_length': CONTEXT}]})
        else:
            self.send({'error': 'not found'}, status=404)

    def do_POST(self):
        length = int(self.headers.get('Content-Length') or 0)
        body = json.loads(self.rfile.read(length) or b'{}')

        if self.path == '/api/show':
            self.send({'model_info': {'fixture.context_length': CONTEXT},
                       'capabilities': ['completion']})

            return

        if self.path != '/api/chat':
            self.send({'error': 'not found'}, status=404)
            return

        message = {'role': 'assistant', 'content': ANSWER}
        done = {'done': True, 'done_reason': 'stop', 'prompt_eval_count': 1, 'eval_count': 1}

        if body.get('stream', True) is False:
            self.send({'message': message, **done})
            return

        # Streamed answers arrive as one JSON object per line, the last one marked done.
        last = {'message': {'role': 'assistant', 'content': ''}, **done}
        lines = [{'message': message, 'done': False}, last]
        payload = ''.join(json.dumps(line) + '\n' for line in lines).encode()

        self.send_response(200)
        self.send_header('Content-Type', 'application/x-ndjson')
        self.send_header('Content-Length', str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)

    def send(self, value, status=200):
        payload = json.dumps(value).encode()

        self.send_response(status)
        self.send_header('Content-Type', 'application/json')
        self.send_header('Content-Length', str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)

    def log_message(self, format, *args):
        sys.stderr.write(f'ollama: {format % args}\n')


if __name__ == '__main__':
    ThreadingHTTPServer(('127.0.0.1', int(sys.argv[1])), Ollama).serve_forever()
