# Memory workflow evaluation

A reproducible fixture, a validator of results, and a runner of trials with a real model. Nothing here
estimates tokens from characters or reads a personal vault, and only `run_trials.py` calls a model.

## What was measured

1 January 2027, Claude Opus 5.6 in Claude Code, 125 invented notes (about 57,000 tokens), four tasks,
five trials of each. All 80 trials passed the check of their answer. Means of a trial, every session
and every write included:

| The agent has | Input and output tokens | Of them, not from the cache | Tool calls | List price |
|---|---|---|---|---|
| Every note in its context (`files-full`) | 123,000 | 18,700 | 1 | $0.18 |
| The files, and looks for what it needs (`files-selective`) | 25,400 | 5,200 | 7 | $0.06 |
| Knode (`knode`) | 51,000 | 12,800 | 8 | $0.12 |
| Knode, reading excerpts (`knode-bounded`) | 48,000 | 9,400 | 9 | $0.10 |

- **Knode used 59 to 61 % fewer tokens than loading everything**, and **twice as many as an agent that
  searches files on the same disk**. Against that one it saved nothing in any of the four tasks.
- Two reasons: its tools and instructions take about 2,700 tokens more at the start of every
  conversation, and a search returns more text than a list of file names does.
- With search by meaning off, one trial of each task took from the same to 93 % more: a question in plain
  words often found nothing.
- This is one model, one client and one small, tidy corpus where every note says its project. It says
  nothing of larger ones, of notes that do not share words with the question, or of what files cannot
  do: several agents, other devices, who wrote what.

`results/` has every trial, with its answers and what else limits it.

## Run a fair comparison

Use an authorized runner with a fixed exact model/version, identical task prompts, source corpus,
execution rules and success criteria. Keep model settings and context/cache treatment in an external
run manifest. Start each independent repetition from a fresh agent session and reset writable
memory to the same initial corpus. For the checkpoint task, include the second session's usage.

Evaluate all of these arms, randomizing their order across repetitions:

- `files-full`: all corpus notes loaded at the beginning.
- `files-selective`: a capable file-search/read workflow, loading only relevant files.
- `knode`: the same corpus imported into an isolated space, retrieved through MCP.
- `knode-bounded`: the same setup with read_excerpt when the companion implementation is available.

Import with `knode --space <temporary-space> import <corpus>`. Do not use a personal default space
or enable capture. No paid model runs are authorized merely by running this validator. The fixture
contains only synthetic data. Its project identities deliberately overlap in subject matter, and
an old decision is explicitly superseded. Grade against tasks.json, including contradictory and
missing evidence, before examining token outcomes. Keep the actual answer/tool trace as evidence.

The tiny corpus tests correctness and the measurement pipeline; it cannot establish large-vault
savings. For scaling, version a larger synthetic corpus (and its distractors) and compute its new
hash; never quietly change inputs between arms. Measure setup/import/indexing time and resources
separately from per-task retrieval/work/checkpoint usage.

## Normalized results

Create JSON with schema_version=1, exact `model`, `corpus_sha256` from `evaluate.corpus_hash`, and
`runs`. Each run needs `arm`, `task` (from tasks.json), `trial` (same repetition key across arms),
`scope: "end-to-end"`, `includes_memory_writes: true`, independently graded `success` and an
`evidence` reference. Optional measured fields: latency_ms, tool_calls, returned_chars.

`usage` is null when unavailable, otherwise it contains actual provider input_tokens and
output_tokens, plus cached_input_tokens and reasoning_output_tokens when available. Normalize
input to include cached tokens and output to include reasoning tokens; do not add those subsets
again. Aggregate all turns, searches, instructions, compaction and memory-writing work, including
additional sessions required by the task. Record collection limitations in the run manifest.
Do not submit fixtures/test arithmetic as provider measurements. Read usage from provider/client
records; asking a model to estimate its own usage is not a measurement.

Optional `prices` requires currency=USD, as_of, source, input_per_million,
cached_input_per_million and output_per_million. Supply dated prices yourself; no price is built
in. Unknown cache counts leave cost unknown. Estimated provider cost is not subscription billing.

```sh
cd evaluation/memory
python3 -m unittest -v
python3 -c 'from pathlib import Path; import evaluate; print(evaluate.corpus_hash(Path("corpus")))'
python3 evaluate.py /path/to/authorized-normalized-results.json
```

The report separates missing values from zero, displays success counts alongside usage, and
compares only matching task/trial pairs. Positive tokens_saved means the candidate used fewer
input+output tokens; negative values are regressions. Bootstrap intervals are exploratory and
need enough independent repetitions; repeated runs on one tiny task are not broad evidence.
Report every task, failures, overhead and no-benefit cases. Inspect per-task raw records: pooled
means can conceal a regression. Do not claim savings until real comparable runs exist.

Stored memory remains local, but retrieved text goes to the model provider when used by an agent.

## Run the trials

**This uses a model and is billed to whoever is signed in to Claude Code**: 100 sessions, about $9 at
list price for five trials.

```sh
python3 large_corpus.py /tmp/corpus
python3 run_trials.py --knode <built CLI> --models <folder of the search model> \
    --corpus /tmp/corpus --out /tmp/trials --trials 5
python3 evaluate.py /tmp/trials/results.json --corpus /tmp/corpus
```

Sessions start without your settings, instructions, skills or servers, and Knode runs in a disposable
home. Without `--models` it searches by words only.

## Local workflow smoke test

After building a CLI with the companion import-preview, agent-instruction and read_excerpt
features, run:

```sh
python3 evaluation/memory/smoke.py --knode /absolute/path/to/core/target/debug/knode
```

This uses a disposable home, file-based test credentials and an empty agent executable PATH.
It registers two projects with capture off, rehearses/imports the synthetic corpus, checks
read-only instruction previews, configures the synthetic Codex entry, pages authenticated MCP
reads and retrieves a typed checkpoint through a fresh MCP process. It never launches an actual
Codex model session, touches your agent configuration or imports your own notes. Search models
are disabled. The temporary service is stopped on exit.

It also compares full and excerpt transport response bytes for a 100,000-character ASCII note,
including text and structured content. Those bytes are neither model tokens nor billed usage.
This smoke test checks integration, not model reasoning quality or token savings; it is separate
from the Python-only validator CI job and needs the companion CLI changes merged locally.
