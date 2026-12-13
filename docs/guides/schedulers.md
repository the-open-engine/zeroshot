---
description: 'Start zeroshot runs from a timer or another program: check a profile first, start without waiting, find the runs again, move work onto a changed profile and tell a lost run from a slow one.'
---

# Start runs from a scheduler

A cron job, a launchd agent or another program can start runs of a saved profile again and again.
Each one is an ordinary run. This guide lists what such a caller needs and links to the full
description of each command in [Observe and control runs](observe-and-control.md).

## Check before the first run

`--validate-only` checks the graph, the runtime and the input without starting anything. Profiles
without Git delivery need no Git checkout. For profiles with Git delivery, pass `--cwd` pointing
to a committed checkout with a usable remote:

```console
zeroshot run --title "Nightly triage" --profile local:triage --input input.json --validate-only
```

It prints `{"valid":true}` and exits 0, or names what is wrong and exits 1. Validate with an input
of the same shape the scheduler will send.

## Start without waiting

Add `--detach` to return as soon as the run is submitted. The reply is JSON and carries the
`runId`. Pass a `--submission-key` that is stable for one piece of work, so that retrying a
submission whose reply was lost recovers the same run:

```console
zeroshot run \
  --title "Nightly triage 2026-12-07" \
  --profile local:triage \
  --input input.json \
  --submission-key triage-2026-12-07 \
  --detach
```

## Find the runs again

`zeroshot list` returns every run as JSON. Each entry has its `runId`, its `title` and a `status`
with a `phase`; a finished run also has `status.terminalResult` with a `status` and a `reason`.

The title is the only field the caller chooses, so put what the scheduler must recognise in the
title: which job the run belongs to and, when several run side by side, which one it is.

## Move work onto a changed profile

A run keeps the graph and runtime it was admitted with. Saving a profile again changes the runs
started afterwards, not the ones already running. To move long-running work onto the new version,
end the run and start another:

- [`zeroshot suspend RUN_ID`](observe-and-control.md#suspend-and-continue) lets running nodes
  finish and stops at the next checkpoint. Read `status` until `status.phase` is `suspended` or
  `finished`; a graph that finishes first keeps its ordinary result.
- [`zeroshot force-stop RUN_ID`](observe-and-control.md#stop-only-with-explicit-intent) ends a
  run now, or finishes a suspended one.

## Tell a lost run from a slow one

For an unfinished local run whose controller does not answer, `list` and `status` add a
`controller` entry with state `lost` or `unknown`. `lost` means the controller process is gone;
`unknown` means zeroshot could not tell. Start a replacement only for a lost run. See
[Inventory and current status](observe-and-control.md#inventory-and-current-status) and
[Restart or resume a failed run](observe-and-control.md#restart-or-resume-a-failed-run).
