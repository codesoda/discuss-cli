#!/usr/bin/env python3
"""Original blind grade with the registered client-task wording only."""
import concurrent.futures
import json
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import grade

registered = json.loads((Path(__file__).parent / 'preregistration.json').read_text())
old, new = registered['override']['old'], registered['override']['new']
assert grade.p['client'].count(old) == 1
grade.p['client'] = grade.p['client'].replace(old, new)
jobs = json.loads((grade.root / 'key.json').read_text())
assert len(jobs) == 9 and all(job[1] == 'client' for job in jobs)
with concurrent.futures.ThreadPoolExecutor(max_workers=3) as pool:
    list(pool.map(grade.grade, jobs))
