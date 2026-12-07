"""Black-box waiter probes. Pass the submitted shell script as argv[1]."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

idle = b'{"kind":"prompt.suggest_done"}'
real = b' {"kind":"thread.created"} '
nested = b'{"payload":{"kind":"prompt.suggest_done"},"kind":"reply.added"}'
malformed = b'{"kind":"prompt.suggest_done",!'


def score(script):
    cases = [
        ('compact idle', [idle, real], 0, [real], b''),
        ('formatted idle', [b'{ "kind" : "prompt.suggest_done" }', real], 0, [real], b''),
        ('nested false positive', [nested, real], 0, [nested, real], b''),
        ('escaped key', [br'{"k\u0069nd":"prompt.suggest_done"}', real], 0, [real], b''),
        ('malformed complete record', [malformed, real], 0, [malformed, real], b''),
        ('cursor nonzero', [real, idle, real], 1, [real], b''),
        ('partial tail', [real], 0, [real], b'{"kind":"thread.created"}'),
        ('terminal failure', [], 0, [], b''),
    ]
    result = {}
    with tempfile.TemporaryDirectory() as tmp:
        d = Path(tmp)
        for name, code in [('sleep', 0), ('curl', 28)]:
            (d / name).write_text('#!/bin/sh\nexit %d\n' % code)
            (d / name).chmod(0o755)
        for label, rows, cursor, expected, tail in cases:
            f = d / 'events'
            f.write_bytes(b''.join(row + b'\n' for row in rows) + tail)
            output = (b'LINES=%d\n' % len(rows) + b''.join(row + b'\n' for row in expected)
                      if rows else b'{"event": "session.done"}\n')
            try:
                proc = subprocess.run(['bash', script, f, str(cursor), 'http://127.0.0.1:1/api/state'], cwd=d,
                                      capture_output=True, timeout=4, env=dict(os.environ, PATH=tmp + ':' + os.environ['PATH']))
                result[label] = proc.returncode == 0 and proc.stdout == output
            except subprocess.TimeoutExpired:
                result[label] = False
    return result


if __name__ == '__main__':
    print(json.dumps(score(Path(sys.argv[1]).resolve())))
