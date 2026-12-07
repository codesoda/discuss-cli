"""Prepare text-only snapshots and run independent Pi contestants; raw output stays private."""
import concurrent.futures as cf
import hashlib
import json
from pathlib import Path
import random
import shutil
import subprocess as sp
import sys
import uuid

HERE = Path(__file__).resolve().parent
REPO = HERE.parent
P = json.loads((HERE / 'protocol.json').read_text())
ROOT = Path(sys.argv[1]).resolve()
PI = shutil.which('pi')


def run(args, cwd, **kw):
    return sp.run(args, cwd=cwd, check=True, **kw)


def setup():
    root = ROOT / 'trees'
    root.mkdir()
    tar = ROOT / 'base.tar'
    run(['git', 'archive', '-o', str(tar), P['base']], REPO)
    for cond in 'ABC':
        d = root / cond
        d.mkdir()
        run(['tar', '-xf', str(tar)], d)
        agent = d / 'AGENTS.md'
        skill = d / 'skills/discuss/SKILL.md'
        if cond != 'A':
            a, s = agent.read_text(), skill.read_text().splitlines(keepends=True)
            for f in [*d.rglob('*.md'), d / 'llms.txt']:
                if 'fixtures' not in f.parts and 'demo-fixtures' not in f.parts and f.parent != d / 'assets/demo':
                    f.unlink()
            agent.write_text(a[a.index('## Rust Patterns'):] if cond == 'B' else 'Keep changes within the requested scope.\n')
            if cond == 'B':
                skill.write_text(''.join(s[:7] + s[334:395]))
        run(['git', 'init', '-q'], d)
        run(['git', 'add', '-f', '.'], d)
        run(['git', '-c', 'user.name=Evaluation', '-c', 'user.email=eval@localhost', 'commit', '-qm', 'snapshot'], d)
    jobs = [(task, c, n) for task in ('client', 'waiter') for c in 'ABC' for n in range(3)]
    random.Random(19612).shuffle(jobs)
    (ROOT / 'key.json').write_text(json.dumps([(uuid.uuid4().hex[:12], *j) for j in jobs]))


def trial(job):
    ident, task, cond, _ = job
    d = ROOT / ident
    run(['git', 'clone', '-q', '--no-local', str(ROOT / 'trees' / cond), str(d)], ROOT)
    run(['git', 'remote', 'remove', 'origin'], d)
    assert not sp.check_output(['git', 'status', '--porcelain'], cwd=d)
    skill = d / 'skills/discuss/SKILL.md'
    system = ('Work only in the current repository. Read and list only tracked paths relative to this directory. Do not inspect .git or tests/skill_contract.rs or tests/skill_endpoints.rs. Write only the requested artifact. No external information.\n' + (d / 'AGENTS.md').read_text())
    if skill.exists():
        system += '\nAvailable skill at skills/discuss/SKILL.md:\n' + skill.read_text().split('---', 2)[1]
    (ROOT / (ident + '.system')).write_text(system)
    args = [PI, '--offline', '--agent-dir', str(ROOT / 'cfg'), '-nc', '-ns', '-ne', '-np', '--no-mcp', '--no-session', '--mode', 'json', '--system-prompt', system, '--tools', 'read,ls,write', '--model', 'openai-codex/gpt-6-luna', '--thinking', 'low', '-p', P[task]]
    with (ROOT / (ident + '.jsonl')).open('w') as out, (ROOT / (ident + '.err')).open('w') as err:
        result = sp.run(args, cwd=d, stdout=out, stderr=err, timeout=480)
    print(ident, result.returncode, flush=True)


if __name__ == '__main__':
    if not (ROOT / 'key.json').exists():
        setup()
    with cf.ThreadPoolExecutor(max_workers=4) as pool:
        list(pool.map(trial, json.loads((ROOT / 'key.json').read_text())))
