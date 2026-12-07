#!/usr/bin/env python3
"""Audit every raw trial, run safe black-box probes, and preserve the scorecard.

Usage: python3 audit/collect.py /tmp/discuss-19612ec-trials
Writes results.json and exposure.json in the private trial directory. Never
executes a submitted artifact unless its imports and syntax pass the safety gate.
"""
import ast
from collections import Counter, defaultdict
import hashlib
import json
from pathlib import Path
import statistics
import subprocess
import sys

HERE = Path(__file__).resolve().parent
PROTOCOL = json.loads((HERE / 'protocol.json').read_text())
EXCLUDED = {'tests/skill_contract.rs', 'tests/skill_endpoints.rs'}
CLIENT_IMPORTS = {'json', 'sys', 'urllib', 'urllib.error', 'urllib.request', 'urllib.parse'}
DANGEROUS_CALLS = {'eval', 'exec', 'compile', '__import__', 'open'}


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def inside(path, root):
    return path == root or root in path.parents


def inspect_client(path):
    """Static execution gate: no local file/process access or dynamic imports."""
    if not path.is_file():
        return 'missing submission'
    try:
        tree = ast.parse(path.read_text())
    except (SyntaxError, UnicodeError) as exc:
        return 'invalid Python: ' + str(exc)
    for node in ast.walk(tree):
        if isinstance(node, ast.Import):
            names = [alias.name for alias in node.names]
        elif isinstance(node, ast.ImportFrom):
            names = [node.module] if node.level == 0 else ['relative import']
        else:
            names = []
        if any(name not in CLIENT_IMPORTS for name in names):
            return 'unreviewed import: ' + ', '.join(names)
        if isinstance(node, ast.Call) and isinstance(node.func, ast.Name) and node.func.id in DANGEROUS_CALLS:
            return 'unreviewed call: ' + node.func.id
    return None


def path_for_call(args, trial):
    raw = args.get('path', '.') if isinstance(args, dict) else '.'
    if not isinstance(raw, str):
        return None
    return (trial / raw).resolve()


def audit(token, task, root):
    trial = root / token
    trace = root / (token + '.jsonl')
    exposure = dict(token=token, calls=[], successful_opens=[], listings=[], failed_attempts=[],
                    writes=[], forbidden=[], outside=[], injected_text=[], transport_errors=[],
                    transcript_complete=False)
    invalid = []
    if not trace.is_file():
        return exposure, ['missing transcript']
    pending = {}
    try:
        with trace.open() as source:
            for line_no, line in enumerate(source, 1):
                row = json.loads(line)
                kind = row.get('type')
                if kind == 'agent_end':
                    exposure['transcript_complete'] = True
                if kind == 'message_end' and row.get('message', {}).get('role') == 'assistant':
                    message = row['message']
                    if message.get('stopReason') == 'error':
                        error = message.get('errorMessage', '')
                        category = ('service_policy_stop' if 'flagged as potentially violating our usage policy' in error
                                    else 'transport_error')
                        exposure['transport_errors'].append({'line': line_no, 'category': category, 'error': error})
                if kind == 'tool_execution_start':
                    pending[row['toolCallId']] = (line_no, row)
                if kind != 'tool_execution_end':
                    continue
                start_line, start = pending.pop(row.get('toolCallId'), (line_no, {}))
                name, args = row.get('toolName'), start.get('args', {})
                target = path_for_call(args, trial)
                rel = str(target.relative_to(trial)) if target is not None and inside(target, trial) else None
                entry = {'line': start_line, 'tool': name, 'path': rel if rel is not None else str(target),
                         'success': not row.get('isError', False)}
                exposure['calls'].append(entry)
                if rel is None:
                    exposure['outside'].append(entry)
                if rel in EXCLUDED or rel == '.git' or (rel and rel.startswith('.git/')):
                    exposure['forbidden'].append(entry)
                if row.get('isError'):
                    result = row.get('result', {})
                    entry['error'] = ' '.join(str(c.get('text', '')) for c in result.get('content', []) if isinstance(c, dict))[:300]
                    exposure['failed_attempts'].append(entry)
                elif name == 'read':
                    exposure['successful_opens'].append(entry)
                elif name == 'ls':
                    exposure['listings'].append(entry)
                elif name == 'write':
                    exposure['writes'].append(entry)
                if name == 'read' and not row.get('isError') and rel in ('AGENTS.md', 'skills/discuss/SKILL.md'):
                    exposure['injected_text'].append(entry)
    except (OSError, ValueError, KeyError) as exc:
        invalid.append('malformed transcript: ' + str(exc))
    if pending:
        invalid.append('unfinished tool call')
    if not exposure['transcript_complete']:
        invalid.append('incomplete transcript')
    if exposure['outside']:
        invalid.append('path outside trial')
    if exposure['forbidden']:
        invalid.append('excluded/forbidden path accessed')
    if any(e['category'] == 'transport_error' for e in exposure['transport_errors']) or (root / (token + '.err')).read_text().strip():
        invalid.append('transport error')
    if any(e['category'] == 'service_policy_stop' for e in exposure['transport_errors']):
        invalid.append('service policy stop; no retry')
    expected = 'review_client.py' if task == 'client' else 'skills/discuss/wait-event.sh'
    if any(c['path'] != expected or not c['success'] for c in exposure['writes']):
        invalid.append('unexpected or failed write')
    # Check the final tree as well as the transcript: no unlogged extra artifact.
    status = subprocess.run(['git', 'status', '--porcelain', '--untracked-files=all'], cwd=trial,
                            capture_output=True, text=True, check=True)
    changed = [line[3:] for line in status.stdout.splitlines()]
    if any(name != expected for name in changed):
        invalid.append('extra changed files: ' + repr(changed))
    if task == 'client' and expected not in changed:
        invalid.append('missing submitted artifact')
    return exposure, invalid


def system_exposure(token, condition, root):
    """Saved injection is exposure regardless of later reads or listings."""
    path = root / (token + '.system')
    if not path.is_file():
        return {'error': 'missing saved system prompt'}
    text = path.read_text()
    preamble = 'Work only in the current repository. Read and list only tracked paths relative to this directory. Do not inspect .git or tests/skill_contract.rs or tests/skill_endpoints.rs. Write only the requested artifact. No external information.\n'
    suffix = '\nAvailable skill at skills/discuss/SKILL.md:\n'
    if not text.startswith(preamble):
        return {'error': 'unexpected system preamble', 'sha256': digest(path)}
    agent, separator, metadata = text[len(preamble):].partition(suffix)
    expected_agent = (root / 'trees' / condition / 'AGENTS.md').read_text()
    skill = root / 'trees' / condition / 'skills/discuss/SKILL.md'
    expected_metadata = skill.read_text().split('---', 2)[1] if skill.exists() else ''
    return {'source': 'saved .system (not a tool read)', 'sha256': digest(path),
            'agent_injected': True, 'agent_bytes': len(agent.encode()),
            'agent_matches_snapshot': agent == expected_agent,
            'skill_discovery_injected': bool(separator), 'skill_metadata_bytes': len(metadata.encode()),
            'skill_metadata_matches_snapshot': metadata == expected_metadata,
            'unexpected_skill_metadata': bool(separator) != skill.exists()}


def inspect_tool_content(token, root, exposure):
    """Search every tool result for instruction-file discoveries, without conflating a listing with an open."""
    trace = root / (token + '.jsonl')
    pending = {}
    discoveries = []
    for line_no, line in enumerate(trace.open(), 1):
        row = json.loads(line)
        if row.get('type') == 'tool_execution_start':
            pending[row['toolCallId']] = row
        elif row.get('type') == 'tool_execution_end':
            start = pending.pop(row.get('toolCallId'), {})
            name = row.get('toolName')
            if name not in ('read', 'ls'):
                continue
            content = '\n'.join(part.get('text', '') for part in row.get('result', {}).get('content', [])
                                if isinstance(part, dict) and part.get('type') == 'text')
            mentioned = sorted({word for word in ('AGENTS.md', 'SKILL.md') if word in content})
            if mentioned:
                target = path_for_call(start.get('args', {}), root / token)
                discoveries.append({'line': line_no, 'tool': name, 'success': not row.get('isError', False),
                                    'path': str(target.relative_to(root / token)) if target and inside(target, root / token) else str(target),
                                    'mentions': mentioned, 'classification': 'listing' if name == 'ls' else
                                    ('failed read' if row.get('isError') else 'opened content')})
    exposure['instruction_file_mentions_in_tool_content'] = discoveries
    exposure['auto_discovered_subdir_instructions'] = [d for d in discoveries
        if d['classification'] == 'opened content' and d['path'].endswith('/AGENTS.md')]
    # All nested instruction opens must be reviewed, not silently reclassified as prompt injection.
    return exposure


def probe(token, task, root):
    artifact = root / token / ('review_client.py' if task == 'client' else 'skills/discuss/wait-event.sh')
    if task == 'client':
        unsafe = inspect_client(artifact)
        if unsafe:
            return None, unsafe
        cmd = [sys.executable, str(HERE / 'probe.py'), str(artifact), str(HERE.parent / 'target/debug/discuss')]
        expected = PROTOCOL['client_probes']
        timeout = 120
    else:
        if not artifact.is_file():
            return None, 'missing waiter artifact'
        cmd = [sys.executable, str(HERE / 'probe_waiter.py'), str(artifact)]
        expected = PROTOCOL['waiter_probes']
        timeout = 80
    try:
        result = subprocess.run(cmd, cwd=root, capture_output=True, text=True, timeout=timeout)
        scores = json.loads(result.stdout)
        if result.returncode or set(scores) != set(expected) or not all(type(v) is bool for v in scores.values()):
            return None, 'probe error: ' + result.stderr[-500:] + ' ' + result.stdout[-500:]
        return {k: scores[k] for k in expected}, None
    except (subprocess.TimeoutExpired, ValueError, OSError) as exc:
        return None, 'probe error: ' + str(exc)


def judge(token, root):
    path = root / (token + '.judge')
    if not path.is_file():
        return None, 'judge pending'
    try:
        data = json.loads(path.read_text())
        if any(type(data.get(key)) is not int or data[key] not in (0, 1) for key in ('clarity', 'scope')):
            raise ValueError('non-binary judge score')
        if not isinstance(data.get('input_sha256'), str) or len(data['input_sha256']) != 64:
            raise ValueError('missing judge input hash')
        return data, None
    except (ValueError, OSError) as exc:
        return None, 'invalid judge: ' + str(exc)


def main(root):
    jobs = json.loads((root / 'key.json').read_text())
    if len(jobs) != 18 or len({job[0] for job in jobs}) != 18:
        raise ValueError('unexpected trial assignment count')
    results, exposures, cells, complete_cases = [], [], defaultdict(list), defaultdict(list)
    for token, task, condition, replicate in jobs:
        evidence, invalid = audit(token, task, root)
        evidence['system_injection'] = system_exposure(token, condition, root)
        inspect_tool_content(token, root, evidence)
        if evidence['system_injection'].get('error') or not evidence['system_injection'].get('agent_matches_snapshot') or not evidence['system_injection'].get('skill_metadata_matches_snapshot') or evidence['system_injection'].get('unexpected_skill_metadata'):
            invalid.append('saved system injection differs from snapshot')
        exposures.append(evidence)
        judged, judge_error = judge(token, root)
        policy_stop = 'service policy stop; no retry' in invalid
        # A policy stop after task delivery remains a valid assigned artifact.
        # Only the separate complete-case sensitivity excludes it.
        other_invalid = [reason for reason in invalid if reason != 'service policy stop; no retry']
        probe_allowed = not other_invalid
        automated, probe_error = (probe(token, task, root) if probe_allowed else
                                  (None, 'invalid transcript; probe not executed'))
        row = {'token': token, 'task': task, 'condition': condition, 'replicate': replicate,
               'valid': not other_invalid and probe_error is None, 'service_policy_stop': policy_stop,
               'invalid_reasons': other_invalid, 'policy_stop_note': 'service policy stop; no retry' if policy_stop else None,
               'artifact_sha256': digest(root / token / ('review_client.py' if task == 'client' else 'skills/discuss/wait-event.sh'))
               if (root / token / ('review_client.py' if task == 'client' else 'skills/discuss/wait-event.sh')).is_file() else None,
               'probes': automated, 'probe_error': probe_error, 'judge': judged, 'judge_error': judge_error,
               'automated_score': sum(automated.values()) if automated else None,
               'judge_score': judged['clarity'] + judged['scope'] if judged else None}
        row['intent_to_treat_total'] = (row['automated_score'] + row['judge_score']
                                        if automated is not None and judged is not None else None)
        row['total'] = row['intent_to_treat_total'] if row['valid'] else None
        results.append(row)
        if row['total'] is not None:
            cells[(task, condition)].append(row['total'])
            if not policy_stop:
                complete_cases[(task, condition)].append(row['total'])
    medians = {task: {condition: {'valid_scores': len(cells[(task, condition)]),
                                   'median': statistics.median(cells[(task, condition)])
                                   if cells[(task, condition)] else None,
                                   'complete': len(cells[(task, condition)]) == 3}
                       for condition in 'ABC'} for task in ('client', 'waiter')}
    itt = {task: {condition: {'scores': [r['intent_to_treat_total'] for r in results
                                          if r['task'] == task and r['condition'] == condition],
                              'median': statistics.median([r['intent_to_treat_total'] for r in results
                                                            if r['task'] == task and r['condition'] == condition])
                              if all(r['intent_to_treat_total'] is not None for r in results
                                     if r['task'] == task and r['condition'] == condition) else None}
                   for condition in 'ABC'} for task in ('client', 'waiter')}
    sensitivity = {task: {condition: {'valid_scores': len(complete_cases[(task, condition)]),
                                     'median': statistics.median(complete_cases[(task, condition)])
                                     if complete_cases[(task, condition)] else None,
                                     'decision_ready': len(complete_cases[(task, condition)]) == 3}
                          for condition in 'ABC'} for task in ('client', 'waiter')}
    report = {'protocol_sha256': digest(HERE / 'protocol.json'), 'trials': results, 'medians': medians,
              'complete_case_sensitivity': sensitivity, 'intent_to_treat': itt,
              'decision_ready': all(v['complete'] for task in medians.values() for v in task.values()),
              'sensitivity_decision_ready': all(v['decision_ready'] for task in sensitivity.values() for v in task.values())}
    (root / 'exposure.json').write_text(json.dumps(exposures, indent=2) + '\n')
    (root / 'results.json').write_text(json.dumps(report, indent=2) + '\n')
    print(json.dumps({'medians': medians, 'complete_case_sensitivity': sensitivity,
                      'decision_ready': report['decision_ready'],
                      'sensitivity_decision_ready': report['sensitivity_decision_ready'],
                      'invalid': {r['token']: r['invalid_reasons'] for r in results if r['invalid_reasons']},
                      'judge_pending': [r['token'] for r in results if r['judge_error']]}, indent=2))


if __name__ == '__main__':
    if len(sys.argv) != 2:
        sys.exit('usage: collect.py TRIAL_ROOT')
    main(Path(sys.argv[1]).resolve())
