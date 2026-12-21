# Queue snapshots when selected files change

[watch.py](../adapters/watch.py) polls a fixed list of trusted missions on
macOS or Linux with Python 3.9+ and the standard library. It calls only
`spool queue inspect` and `spool queue add`. A separately authorized
`spool queue work` process can pick up new jobs immediately, so check who
is consuming the queue before you start.

## Try one submission

From the repository root, create a fresh example and enqueue its initial
snapshot without starting workers or running the verifier.

```sh
cargo build --locked
target/debug/spool init watch-demo
python3 -I adapters/watch.py --once \
  --spool target/debug/spool --pool watch-demo/pool.json \
  --mission watch-demo/mission.json
target/debug/spool queue status --pool watch-demo/pool.json
```

Repeat the Python command to get a `duplicate` event for the same job.
Omit `--once` to keep watching. Repeat `--mission PATH` for each additional
mission. Use `--interval 2` to sample every two seconds instead of one.
Press Ctrl+C to stop the feeder. Queued work stays in the local queue.

## What gets submitted

* Each mission selects files through its `root` and `files`. The feeder never
  discovers other missions or scans the project. Source files must be regular
  files without symlinks and total at most 2 MiB per mission.
* Two consecutive samples must match before inspection. A save during
  inspection defers that mission. Other stable missions can still submit.
  Set the interval longer than typical pauses in a multi-file save.
* The feeder passes the inspected input, pool and definition hashes to
  `queue add` for a final check. A job ID is `watch-` plus a SHA-256 digest
  of the canonical mission path and these three hashes. Restarts and reverts
  reuse the same ID while its queue entry exists. A duplicate leaves the
  existing job's status unchanged.
* Each distinct snapshot can create work and consume disk space. The queue
  retains source under `.spool/queue` beside the pool. Keep that directory
  private and out of version control.

## Trust and errors

Review the executable, pool, mission JSON and verifier dependencies before
each start. The feeder pins their contents and resolved paths for that
process, including the resolved source root. List verifier scripts and data
in `verify_files` relative to the mission JSON or by absolute path. Spool
cannot infer undeclared dependencies from a command. Keep the host,
interpreter, command search path and worker installations trusted.
If a pinned file changes, review the change and restart deliberately.

Stdout is JSON Lines. `mission` is the one-based position in the command.
`queued` and `duplicate` include the job ID. `unstable`, `inspect_failed`
and `add_failed` identify the affected mission and code. Continuous mode
retries these and suppresses repeated identical errors. The feeder omits
paths, source and child diagnostics. Run `spool queue inspect MISSION --pool POOL`
directly on the trusted host for detailed validation errors.

`--once` takes two samples, processes all stable missions and exits with
the first failure code, or zero on success. An unstable source returns 1.
Queue errors preserve the child exit code and a 10-second command timeout
returns 124. Invalid configuration, trust drift or inconsistent receipts
stop either mode with `refused` and exit 2. If submission was interrupted,
inspect the queue or submit the unchanged snapshot again.
