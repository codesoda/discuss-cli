"""Export only contestant diffs; never archive the provider config or private logs."""
import difflib
import gzip
import json
from pathlib import Path
import subprocess
import sys

root = Path(sys.argv[1]).resolve()
patches = {}
for token, task, _, _ in json.loads((root / 'key.json').read_text()):
    path = 'skills/discuss/wait-event.sh' if task == 'waiter' else 'review_client.py'
    work = root / token
    before = subprocess.check_output(['git', 'show', 'HEAD:' + path], cwd=work).decode() if task == 'waiter' else ''
    after = (work / path).read_text() if (work / path).is_file() else ''
    patches[token] = ''.join(difflib.unified_diff(before.splitlines(True), after.splitlines(True), 'before', 'after'))
Path(sys.argv[2]).write_bytes(gzip.compress(json.dumps(patches, sort_keys=True).encode(), mtime=0))
