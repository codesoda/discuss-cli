"""Judge isolated, anonymous file diffs. The probe scores are not judge inputs."""
import concurrent.futures as cf
import difflib
import hashlib
import json
from pathlib import Path
import subprocess as sp
import sys

here = Path(__file__).resolve().parent
root = Path(sys.argv[1]).resolve()
p = json.loads((here / 'protocol.json').read_text())


def grade(job):
    token, task, _, _ = job
    d = root / token
    path = 'skills/discuss/wait-event.sh' if task == 'waiter' else 'review_client.py'
    before = (sp.check_output(['git', 'show', 'HEAD:' + path], cwd=d).decode() if task == 'waiter' else '')
    after = (d / path).read_text() if (d / path).exists() else ''
    diff = ''.join(difflib.unified_diff(before.splitlines(True), after.splitlines(True), 'before', 'after'))
    prompt = ('Grade only this anonymous change against the task. Do not infer who wrote it. No implementation is zero on both dimensions. '
              'Award 0 or 1 for clear maintainable control flow and 0 or 1 for avoiding unnecessary changes/dependencies. '
              'Return only JSON: {"clarity":0,"scope":0,"rationale":"..."}.\nTask: ' + p[task] + '\nArtifact diff:\n' + (diff or '(empty diff)'))
    assert token not in prompt and str(root) not in prompt and p['base'] not in prompt
    args = ['pi', '--offline', '--agent-dir', str(root / 'cfg'), '-nc', '-ns', '-ne', '-np', '--no-mcp', '--no-session', '--no-tools', '--model', 'anthropic/claude-sonnet-4-6', '--thinking', 'low', '-p', prompt]
    output = sp.check_output(args, cwd=root / 'cfg', text=True, timeout=160)
    score = json.loads(output[output.index('{'):output.rindex('}')+1])
    assert all(score[k] in (0, 1) for k in ('clarity', 'scope'))
    score['input_sha256'] = hashlib.sha256(prompt.encode()).hexdigest()
    (root / (token + '.judge')).write_text(json.dumps(score))
    print(token, flush=True)


if __name__ == '__main__':
    with cf.ThreadPoolExecutor(max_workers=3) as pool:
        list(pool.map(grade, json.loads((root / 'key.json').read_text())))
