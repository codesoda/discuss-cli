"""Emit the audited baseline files and Git blob sizes (not working-copy sizes)."""
import csv
import json
from pathlib import Path
import subprocess
import sys

HERE = Path(__file__).resolve().parent
BASE = json.loads((HERE / 'protocol.json').read_text())['base']
claims = {}
for ledger in ('root', 'skill', 'plans', 'other', 'runtime'):
    with (HERE / (ledger + '.tsv')).open() as rows:
        for row in csv.DictReader(rows, delimiter='\t'):
            claims.setdefault(row['path'], []).append(row['class'])

writer = csv.writer(sys.stdout, delimiter='\t', lineterminator='\n')
writer.writerow(['path', 'base_bytes', 'claims', 'role'])
for entry in subprocess.check_output(['git', 'ls-tree', '--full-tree', '-rlz', BASE], cwd=HERE).decode().split('\0'):
    if not entry:
        continue
    info, path = entry.split('\t', 1)
    if path in ('AGENTS.md', 'llms.txt') or path.endswith('SKILL.md'):
        role = 'instructions'
    elif path.startswith('docs/plans/'):
        role = 'specification'
    elif path.startswith('skills/'):
        role = 'executable or package manifest'
    elif path.endswith(('.md', '.txt')):
        role = 'fixture' if ('fixtures/' in path or path.startswith('assets/demo/')) else 'public documentation'
    elif path.startswith('docs/'):
        role = 'media or recording asset'
    elif path in ('src/lib.rs', 'src/pr/instructions.rs'):
        role = 'compiled runtime instructions (not a treatment)'
    elif path.startswith('.cursor/') or path.endswith(('.mdc', '.cursorrules')):
        role = 'editor rule'
    else:
        continue
    writer.writerow([path, int(info.split()[-1]), len(claims.get(path, [])), role])
