#!/usr/bin/env python3
"""A scripted `agy` with stream-json on both pipes. `plan.json` in the working directory lists,
per launch, the events answering each stdin line, and the environment and home files to record;
every launch is recorded in `launches.jsonl`."""
import json, os, pathlib, sys

record = pathlib.Path('launches.jsonl')
launches = record.read_text().splitlines() if record.exists() else []
plan = json.loads(pathlib.Path('plan.json').read_text())[len(launches)]
home = pathlib.Path(os.environ.get('HOME', '.'))
launch = {'argv': sys.argv[1:], 'stdin': [],
          'env': {name: os.environ.get(name) for name in plan.get('env', [])},
          'home': {name: (home / name).read_text() if (home / name).exists() else None
                   for name in plan.get('home', [])}}
for turn in plan['turns']:
    # Like the real CLI: one message per line, and stdin stays open between turns.
    line = sys.stdin.readline()
    if not line:
        break
    launch['stdin'].append(json.loads(line))
    for event in turn:
        print(json.dumps(event), flush=True)
# A crash leaves without waiting for stdin to close.
launch['closed'] = plan.get('crash') or sys.stdin.readline() == ''
sys.stderr.write(plan.get('stderr', ''))
with record.open('a') as file:
    file.write(json.dumps(launch) + '\n')
sys.exit(plan.get('exit', 0))
