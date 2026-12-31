# Count a returned item once

The stock report says ten mugs. The shelf holds nine. Can you repair the import rule without dropping a real return?

Start with ten mugs. [Four synthetic deliveries](deliveries.csv) represent three business events.

| Delivery | Event | What happened | Stock after processing |
|---|---|---|---:|
| d1 | s1 | Sold three mugs | 7 |
| d2 | r1 | Returned one | 8 |
| d3 | r1 | The first return arrived again | 8 |
| d4 | r2 | Returned a different mug | 9 |

Use a fresh copy of this folder outside a repository, a POSIX shell, Python 3.9+, Git and the [Spool CLI](https://github.com/ashlrai/spool/releases/tag/v0.1.59) on your path. Read the three short Python files first. Everything runs locally with synthetic data. No accounts or Python packages are needed.

## See the failure

Run the following command from the folder containing this README. Its expected exit code is 1.

```sh
python3 -I -B -S replay.py
```

```text
FAIL stock [7, 8, 9, 10] returns ['r1', 'r1', 'r2']
```

[The mapping](mapping.json) counts each delivery, so d3 adds a mug twice.

## Have Spool check a repair

```sh
(
  set -e
  python3 -I -B -S prepare.py trial
  cd trial
  export HOME="$PWD" XDG_CONFIG_HOME="$PWD/config" XDG_CACHE_HOME="$PWD/cache"
  export XDG_DATA_HOME="$PWD/data" DISABLE_UPDATES=1
  spool run mission.json --id returns --json
  spool trace returns --json
  spool patch mission.json --id returns
  python3 -I -B -S ../replay.py .spool/runs/returns/candidate/mapping.json
)
```

[The local script](writer.py) is a deterministic stand-in worker that proposes the known fix, not a live POS integration or AI provider call. Only `mapping.json` is writable in the mission. In the trace, find a failed `baseline`, then a passing `check`. Look for `"status":"verified"` in the run result. The original file stays untouched.

```diff
-{"deduplicate_by": "delivery_id"}
+{"deduplicate_by": "event_id"}
```

```text
PASS stock [7, 8, 8, 9] returns ['r1', 'r2']
```

**Try a plausible mistake.** Run `python3 -I -B -S replay.py by-kind.json`. It exits 1 because grouping by event type loses the second real return. Only eight mugs remain.

To repeat the repair, replace `trial` in both commands with a new directory name. This example exercises the local worker and verification protocol; it does not connect to a POS, ERP or external account.
