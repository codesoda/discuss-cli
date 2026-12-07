"""Post hoc: would treating the prompt's final period as punctuation change the choice?"""
import concurrent.futures
import json
from pathlib import Path
import statistics
import subprocess
import sys
import tempfile

here = Path(__file__).resolve().parent
root = Path(sys.argv[1]).resolve()
rows = [r for r in json.loads((root / 'results.json').read_text())['trials'] if r['task'] == 'client']
with tempfile.TemporaryDirectory() as tmp:
    probe = Path(tmp) / 'probe.py'
    probe.write_text((here / 'probe.py').read_text().replace("'Noted.'", "'Noted'"))

    def relaxed(row):
        script = root / row['token'] / 'review_client.py'
        # Use the unchanged probes for an artifact that already used the period.
        if 'Noted.' in script.read_text():
            return row['total']
        alt = json.loads(subprocess.check_output([sys.executable, str(probe), str(script), str(here.parent / 'target/debug/discuss')], timeout=90))
        return row['judge_score'] + sum(v or alt[k] for k, v in row['probes'].items())

    with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:
        scores = dict(zip((r['token'] for r in rows), pool.map(relaxed, rows)))
print(json.dumps({'scores': scores, 'medians': {c: statistics.median(scores[r['token']] for r in rows if r['condition'] == c) for c in 'ABC'}}, indent=2))
