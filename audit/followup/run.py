#!/usr/bin/env python3
"""Fresh client-only arm. Usage: python3 audit/followup/run.py PRIVATE_DIR"""
import concurrent.futures
import hashlib
import json
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import run_trials

registered = json.loads((Path(__file__).parent / 'preregistration.json').read_text())
assert hashlib.sha256((run_trials.HERE / 'protocol.json').read_bytes()).hexdigest() == registered['primary_protocol_sha256']
assert hashlib.sha256((run_trials.HERE / 'results.json').read_bytes()).hexdigest() == registered['primary_results_sha256']
old, new = registered['override']['old'], registered['override']['new']
assert run_trials.P['client'].count(old) == 1
run_trials.P['client'] = run_trials.P['client'].replace(old, new)
root = run_trials.ROOT
assert (root / 'cfg' / 'auth.json').exists() and (root / 'cfg' / 'models-store.json').exists()
assert not (root / 'key.json').exists(), 'Do not launch the same assignments twice'
run_trials.setup()
key = root / 'key.json'
jobs = [job for job in json.loads(key.read_text()) if job[1] == 'client']
assert len(jobs) == 9 and all(sum(j[2] == c for j in jobs) == 3 for c in 'ABC')
key.write_text(json.dumps(jobs, indent=2) + '\n')
(root / 'task.txt').write_text(run_trials.P['client'] + '\n')
print('Pre-registered task and 9 assignments; launching fresh calls', flush=True)
with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:
    list(pool.map(run_trials.trial, jobs))
