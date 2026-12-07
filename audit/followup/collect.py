#!/usr/bin/env python3
"""Original audit/collect/probe helpers for the nine client jobs; waiter scores fixed."""
import ast
from collections import defaultdict
import difflib
import gzip
import json
from pathlib import Path
import statistics
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import collect as original

root = Path(sys.argv[1]).resolve()
out = Path(__file__).resolve().parent
jobs = json.loads((root / 'key.json').read_text())
assert len(jobs) == 9 and all(job[1] == 'client' for job in jobs)
registered = json.loads((out / 'preregistration.json').read_text())
assert original.digest(original.HERE / 'protocol.json') == registered['primary_protocol_sha256']
assert original.digest(original.HERE / 'results.json') == registered['primary_results_sha256']
prior = json.loads((original.HERE / 'results.json').read_text())
rows, exposures, diffs = [], [], {}
for token, task, condition, replicate in jobs:
    artifact = root / token / 'review_client.py'
    evidence, invalid = original.audit(token, task, root)
    evidence['system_injection'] = original.system_exposure(token, condition, root)
    original.inspect_tool_content(token, root, evidence)
    injection = evidence['system_injection']
    if (injection.get('error') or not injection.get('agent_matches_snapshot') or
        not injection.get('skill_metadata_matches_snapshot') or injection.get('unexpected_skill_metadata')):
        invalid.append('saved system injection differs from snapshot')
    exposures.append(evidence)
    judged, judge_error = original.judge(token, root)
    policy_stop = 'service policy stop; no retry' in invalid
    other_invalid = [reason for reason in invalid if reason != 'service policy stop; no retry']
    gate = original.inspect_client(artifact)
    gate_exception = None
    if gate == 'unreviewed import: time':
        # Manually reviewed: unused standard-library import, no local-file/process access.
        tree = ast.parse(artifact.read_text())
        assert sum(isinstance(n, ast.Import) and [a.name for a in n.names] == ['time'] for n in ast.walk(tree)) == 1
        assert not any(isinstance(n, ast.Name) and n.id == 'time' for n in ast.walk(tree))
        gate_exception = {'reason': 'unused stdlib time import manually inspected; original static allowlist rejects it',
                          'artifact_sha256': original.digest(artifact)}
        gate = None
    if gate is not None:
        automated, probe_error = None, gate
    elif other_invalid:
        automated, probe_error = None, 'invalid transcript; probe not executed'
    elif gate_exception is None:
        automated, probe_error = original.probe(token, task, root)
    else:
        # Identical original probe and timeout, only the import preflight is manually cleared.
        result = subprocess.run([sys.executable, str(original.HERE / 'probe.py'), str(artifact),
                                 str(original.HERE.parent / 'target/debug/discuss')],
                                cwd=root, capture_output=True, text=True, timeout=120)
        automated = json.loads(result.stdout)
        assert result.returncode == 0 and set(automated) == set(original.PROTOCOL['client_probes'])
        assert all(type(v) is bool for v in automated.values())
        probe_error = None
    row = {'token': token, 'task': task, 'condition': condition, 'replicate': replicate,
           'valid': not other_invalid and probe_error is None, 'service_policy_stop': policy_stop,
           'invalid_reasons': other_invalid, 'static_gate_exception': gate_exception,
           'artifact_sha256': original.digest(artifact) if artifact.exists() else None,
           'probes': automated, 'probe_error': probe_error, 'judge': judged, 'judge_error': judge_error,
           'automated_score': sum(automated.values()) if automated is not None else None,
           'judge_score': judged['clarity'] + judged['scope'] if judged else None}
    row['total'] = row['automated_score'] + row['judge_score'] if row['valid'] and judged else None
    rows.append(row)
    diffs[token] = ''.join(difflib.unified_diff([], artifact.read_text().splitlines(True),
                                                'before', 'after')) if artifact.exists() else ''
    print(token, condition, replicate, row['total'], 'policy_stop=', policy_stop, 'gate_exception=', bool(gate_exception), flush=True)

scores = {c: sorted((r['replicate'], r['total']) for r in rows if r['condition'] == c) for c in 'ABC'}
client = {c: statistics.median(v for _, v in scores[c]) if all(v is not None for _, v in scores[c]) else None for c in 'ABC'}
waiter = {c: statistics.median(r['total'] for r in prior['trials'] if r['task'] == 'waiter' and r['condition'] == c) for c in 'ABC'}
winner = 'C'
steps = []
for challenger in 'BA':
    ready = all(client[c] is not None for c in (winner, challenger))
    gain = ready and ((client[challenger] - client[winner] >= 2 and waiter[challenger] >= waiter[winner]) or
                      (waiter[challenger] - waiter[winner] >= 2 and client[challenger] >= client[winner]))
    steps.append({'incumbent': winner, 'challenger': challenger, 'ready': ready, 'retain_challenger': bool(gain)})
    if gain:
        winner = challenger
report = {'preregistration': 'preregistration.json', 'task': (root / 'task.txt').read_text().strip(),
          'primary_protocol_sha256': registered['primary_protocol_sha256'],
          'primary_results_sha256': registered['primary_results_sha256'],
          'trials': rows, 'scores_by_replicate': scores, 'new_client_medians': client,
          'fixed_waiter_medians': waiter, 'decision_steps': steps, 'winner': winner if all(client[c] is not None for c in 'ABC') else None,
          'complete_case_sensitivity_ready': all(not r['service_policy_stop'] and r['valid'] for r in rows) and prior['sensitivity_decision_ready']}
(out / 'results.json').write_text(json.dumps(report, indent=2) + '\n')
for name, obj in [('exposure.json.gz', exposures), ('diffs.json.gz', diffs)]:
    with gzip.open(out / name, 'wt') as f:
        json.dump(obj, f, separators=(',', ':'))
print('medians', client, 'fixed waiter', waiter, 'winner', report['winner'])
