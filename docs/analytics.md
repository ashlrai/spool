# Workload analytics

Run `spool analytics` beside `pool.json` for seven UTC calendar days, including today. Use `--days 1` through `--days 365` to change the window. You can point at a different pool with `--pool`.

```sh
spool analytics --pool ./factory/pool.json --days 30
spool analytics --days 1 | jq '.workload, .coverage'
spool analytics | jq '.workers | to_entries[] | {worker: .key, verified: .value.verified, writer_runs: .value.writer_runs}'
```

This is an offline command. It reads the pool and run receipts without contacting providers, invoking workers, polling meters, executing checks, or changing state. Its JSON uses public labels from your pool or dispatch metadata. Treat worker, group and model names as information you may want to redact before sharing. It excludes run identifiers, source text, replies, prompts, terminal logs, command arguments, conversation contents and individual event timestamps.

## Read the report

The version 1 report uses Unix seconds. `as_of` marks the report time and `since` starts at UTC midnight. A dispatch belongs to its dispatch day, even when its reply or verification arrives later. Recent buckets can change while work finishes.

| Field | Meaning |
| --- | --- |
| `workload` | Dispatched work across all recorded pool revisions. Includes unsuccessful calls and local work. |
| `current`, `previous` | The same work split by equality with the report's `pool_sha256`. The previous bucket combines older and otherwise different revisions. |
| `workers`, `groups`, `models` | Workload by worker ID, resource group and recorded effective model. A group reflects the operator's pool configuration. Model names are taken directly from dispatch metadata. |
| `trend` | Daily workload rows in ascending UTC order, including empty days. Each row has `day_start` and all the statistics below. |
| `lead`, `qualifications` | Separate totals for leader turns and built-in model qualification jobs. These calls are excluded from workload, trend and resource rows. |
| `coverage` | Data quality and scan limits. Check this before comparing resources. |

### What counts

Each row counts `runs` once per run that dispatched work to that row. A retry increases `calls` and can add a `check` without creating another run. A team of two readers and one writer uses three calls. The same run can appear in multiple worker, group, model or day rows. Use the overall row for distinct totals.

- `reader_calls`, `writer_calls`, `reader_runs` and `writer_runs` separate the roles. Compare `verified / writer_runs` only when the denominator is positive. Active runs and runs handed to another writer are included. Task mix and number of attempts affect this fraction.
- `checks` counts writer proposals checked against the mission. A run contributes at most one `verified` result. Only the writer with a joined reply and a passing changed snapshot matching the recorded candidate gets that credit. Readers, earlier failed proposals and already-passing baselines receive none. The report describes local receipts and does not re-run verification.
- `handoffs` and `handoffs_in` count explicit transfers followed by a recipient dispatch. `handoffs_out` counts known origins. An original writer can give up work before making a call. A historical receipt may lack the origin.
- `replies`, `quota_pauses`, `rejected` and `uncertain` count recorded outcomes. A pending dispatch can have no outcome yet. `units` is the pool's scheduled charge. Provider bills, quota balances and estimates use different measures.
- `tokens` sums worker-reported values where present. `token_samples` counts those reports. `latency_samples` counts successful replies with per-call timing. For older single-worker batches the joined duration is used. Shared parallel timings are never assigned to individual readers. `p50_ms` and `p95_ms` use nearest rank and are null without samples.
- `previous_calls` shows how many calls in that row came from other revisions. A reused worker ID can represent different configurations over time.

### See where the time goes

`spool trace --summary` adds up what agents did [step by
step](live.md#follow-a-call-step-by-step). Analytics in the app shows it as
**Where time goes** and **Done again or for nothing**.

```sh
spool trace --summary --days 30 | jq '.workers, .waste[:5]'
```

- `workers` has the `calls` of each worker, how many of them told their steps in `traced`, their total `ms`, `time` by kind of step and `untold_ms` for the rest. Steps that ran side by side count once.
- `waste` lists what cost time and led to nothing, most time first. Each row has a `count`, the time in `ms` and up to 20 `runs` as evidence.

| `kind` | Meaning |
| --- | --- |
| `reread` | Reading a file again in the same call with no edit to it in between. Listed from the third read on, since a second is often another part of the file. |
| `retry` | The same command failing again after it failed. |
| `idle` | A wait of 30 seconds or longer. Not counted when waiting is all a worker told. |
| `undone` | An edit that put back what was there before. |
| `no_answer`, `bad_answer` | A call that ended without an answer, or with one that could not be used. |
| `failed_check` | A proposal that failed the job's checks. |

The [improvement loop](improve.md) works from the same numbers. This report names runs and files, so look at it before you share it.

### Coverage and limits

`coverage.records` counts the records that were read, even when none of their calls fall inside the requested window. A run is saved after each of its calls, so a record last saved more than a day before the window is left out without reading it. `unreadable` counts entries that could not be read consistently, including malformed, linked, oversized or changing receipts. The report suppresses private path and parser errors. Retry after a running job settles if coverage looks incomplete.

Older dispatches can be missing group, model or unit metadata. The current pool supplies group and unit values only for receipts matching its exact hash. Historical single-worker charges are known directly. Legacy parallel charges with no reliable split contribute once to overall totals and to `coverage.unattributed_units`. Check `ungrouped_calls` and `unmodeled_calls` when resource totals differ from workload. These three gaps describe workload only.

The scan considers up to 65,536 directory entries and prioritizes the newest files by modification time within that set. It reads up to 10,000 receipts with an 8 MiB per-record limit and a 128 MiB total read budget. It includes up to 100,000 in-window calls and 1,024 labels per resource dimension. A limit that drops work or rows sets `coverage.truncated`. Treat those totals as partial. A shorter window reads fewer records.
