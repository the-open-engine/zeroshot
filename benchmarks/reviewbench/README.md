# ReviewBench harness for the Zeroshot review graph

This directory runs a general-purpose Zeroshot pull-request review graph on
[ReviewBench](https://github.com/review-bench/ReviewBench) pull requests and scores the findings
with ReviewBench's own judging pipeline.

| Path                                     | Role                                                                            | Refers to the benchmark? |
| ---------------------------------------- | ------------------------------------------------------------------------------- | ------------------------ |
| `graph/build_graph.py`, `graph/prompts/` | The review graph and its instructions                                           | No                       |
| `config/`                                | The generated graph and the runtime plan (models, effort, service tiers)        | No                       |
| `image/`                                 | Reviewer image: the stock Zeroshot target image plus the agent contract adapter | The adapter only         |
| `proxy/egress_proxy.py`                  | Network allowlist for reviewer containers                                       | Harness                  |
| `bench.py`                               | Prepare, run, judge, score and audit                                            | Harness                  |

## The review graph

```
triage                   Sonnet 5.5   summary of the change, up to 6 review units
discover, in parallel
  per review unit
    broad review         Opus 5.5     every changed hunk: correctness, consistency, error handling,
                                      security, performance, interfaces, tests, documentation
    broad review         Sol          the same instructions on the other model family
    design review        Opus 5.5     design, duplication, readability, leftovers, conventions, tests
  whole change
    contracts            Sol          callers, implementations, stored or transmitted data and
                                      configuration that no longer agree with the changed code
finalize, in parallel    Sol          one agent per unit, plus one for findings in other files:
                                      merge duplicates, try to disprove each finding, re-anchor the rest
done                                  findings: file, line range, severity, title, body
```

Opus 5.5 and Sonnet 5.5 are Claude models run in Claude Code; Sol is GPT-6.1 Sol run in Codex
CLI. The design review uses high effort; every other agent uses medium. The broad review on Sol,
the contracts review and the per-unit finalizers request OpenAI's Fast service tier
(`service_tier="fast"`, priority processing), which changes how fast the model answers, not which
model answers. An account without that tier gets the same review more slowly.

Triage has 4 minutes, each reviewer 13 and each finalizer 8. That is 25 minutes on the longest
path, inside the adapter's 26-minute deadline, which leaves time to stop the run and write the
findings file within the benchmark's 30 minutes per pull request. A node that crashes is retried
once with a fresh time limit; a late retry can run into the deadline, and the run then returns no
findings.

The image is the stock Zeroshot target image with the adapter and `config/` added. Everything that
shapes the review is in the graph and the runtime plan, so on Zeroshot 16.0.0

```bash
zeroshot run --graph config/review.graph.json --runtime-config config/review.runtime.json \
  --input INPUT.json --cwd CHECKOUT
```

runs the same review on any checkout, with `ANTHROPIC_API_KEY`, `OPENAI_API_KEY` and
`IS_SANDBOX=1` set; `image/entrypoint.py` shows how the input is built from a pull request. The
runtime plan turns workspace checkpoints, Active Memory and its postmortem off. If the run does
not succeed, the adapter writes an empty findings list and exits non-zero.

Every agent is a Zeroshot `verifier` with no signals, so Zeroshot tells it to inspect the checkout
without changing it; nothing enforces that, and the adapter removes any scratch files agents leave
in the output directory. On Zeroshot 16.0.0 a reviewer that fails or times out does not fail the
run: finalization works with the other reviewers' findings. Zeroshot keeps a map's results only when
every item succeeds, so one failed unit review drops that reviewer role's findings for every unit.
From Zeroshot 16.1.0 on, a node error that no guard reads fails the run.

The instructions describe ordinary code review and never mention a benchmark, a golden set, a judge
or expected finding counts. No golden finding, repository name or detail of a benchmark pull request
appears in the graph, the instructions or the runtime plan. `graph/prompts/environment.md` is the
one instruction about the environment: it tells every agent that it has no network access.
`python3 graph/build_graph.py` regenerates `config/review.graph.json` from the prompts.

## What the review reports

The review favors recall. Reviewers report every real problem they can support, including minor ones
and problems in existing code that the change relies on, with one finding for each place that needs
its own change. Finalization removes the findings it can disprove, matters of taste and generic
advice, and keeps the rest. Expect many findings on a pull request, most of them small. A stricter
review is a change to the instructions in `graph/prompts/` (what reviewers report and what
finalization keeps) or to the graph itself (fewer reviewers, a harder finalizer). The graph runs
reviewers from two model families, Claude and GPT, side by side.

## Isolation

The pull requests and their review threads are public, so a reviewer with web access could read
the answers. Each run is isolated the way ReviewBench's own runner isolates it:

- Reviewer containers sit on an internal Docker network (`rb-internal`). The only route out is
  `rb-egress-proxy`, which admits HTTPS to the model APIs (`api.anthropic.com` and
  `api.openai.com`) and logs every request. Codex CLI tries to fetch its model catalog from
  `chatgpt.com` at every start; the proxy refuses that, and Codex uses the catalog it ships with.
- Hosted web tools, which reach the web through the model host, are off in the runtime plan:
  Claude Code runs with `--disallowedTools WebSearch WebFetch` and Codex with
  `web_search="disabled"`. `bench.py audit` scans every transcript for web, browser, remote-trigger
  and connector tool calls.
- Checkouts are frozen like the benchmark's: shallow history that reaches the merge base, no
  remotes, and no `FETCH_HEAD` or reflog naming the source.
- Each container starts from the image's empty home directory, so nothing carries over between
  pull requests. Active Memory and its postmortem are off.

`bench.py` starts each container the way ReviewBench's runner does: the contract's three mounts and
variables, the proxy, git's safe directory and the two API keys, nothing else. After the container
exits, `bench.py` copies the agents' home directory out of it, and `bench.py audit` scans the whole
proxy log (every request since the proxy started) and every agent transcript for web, connector and
GitHub access. Nothing for the audit runs inside the image, and the adapter writes only the findings
file.

## Credentials

Set `ANTHROPIC_API_KEY` and `OPENAI_API_KEY` in the environment. `bench.py` passes them to each
container by name, never on a command line. Zeroshot hands `OPENAI_API_KEY` to Codex CLI, so no
login file is written. The agents do not see the contract's `RB_*` variables.

The image runs as root, like ReviewBench's example reviewer, so the mounts are writable whoever
owns them. Claude Code accepts its permission bypass as root only in a declared sandbox, so the
image sets `IS_SANDBOX=1` and the runtime plan passes it to the Claude agents through their
`connections`. The judge uses `ANTHROPIC_API_KEY`.

## Running

Prerequisites: Docker, git, Python 3.9 or later, Node.js 20 or later, and a ReviewBench checkout at
commit `228f2a8` with `npm ci` run, at `$RB_WORK/ReviewBench`. `RB_WORK` is the harness's working
directory (default `~/reviewbench-work`). The image is built on
`ghcr.io/the-open-engine/zeroshot-target:16.0.0`.

```bash
export RB_WORK=~/reviewbench-work
mkdir -p $RB_WORK/proxy-log
cd benchmarks/reviewbench
docker network create --internal rb-internal
docker run -d --name rb-egress-proxy --network bridge -v $PWD/proxy:/proxy:ro \
  -v $RB_WORK/proxy-log:/log --entrypoint python3 ghcr.io/the-open-engine/zeroshot-target:16.0.0 \
  /proxy/egress_proxy.py --log /log/egress.jsonl --allow api.anthropic.com --allow api.openai.com
docker network connect rb-internal rb-egress-proxy
docker build -f image/Dockerfile -t rb-reviewer:dev .

keys=$(python3 bench.py pick --set full --count 20 --seed 1)
python3 bench.py prepare --keys $keys
python3 bench.py eval --exp sample --keys $keys --rounds 1
```

`pick` without `--count` lists every pull request of the set: `--set full` for all of them,
`--set test` for ReviewBench's public test set.

`eval` runs every pull request in a fresh container limited to 4 CPUs and 14 GB (about
ReviewBench's runner; `RB_CPUS` and `RB_MEMORY` change it), judges the findings, then scores and
audits the run. `RB_PROXY` and `RB_PROXY_LOG` select another proxy and its log.

## Scoring

`bench.py judge` runs ReviewBench's `npm run judge` with the leaderboard's judge model, Claude
Sonnet 5 (`claude-sonnet-5`). That model accepts only adaptive thinking, so the judge's model entry
is marked adaptive; the judge's prompts are unchanged. The judge runs up to five times per round,
resuming from its checkpoint; the last attempt runs with `--no-strict`, scores what it can and logs
how many pull requests it scored. A pull request whose container fails (non-zero exit, time-out or
an invalid findings file) has no findings file and is left out of judging, so the scores cover the
pull requests that finished; `bench.py score` prints the run statuses. `bench.py score` reports grounded and augmented
precision, recall and F1, macro- and micro-averaged, overall and for High severity (F1 from the
averaged precision and recall), plus seconds and findings per pull request. Grounded F1 on High
severity is the leaderboard's default view. These scores come from local runs, not from
ReviewBench's own leaderboard runs.
