# Run a repair across three Macs

One Mac coordinates the work and writes the proposed repair. Two peers read
the same source in parallel and send their findings to the writer. Each Mac
needs Python 3.9+ and a running local model server that supports structured
JSON replies. Only the coordinator needs Spool and the checkout.

## Describe the team offline

Choose the model IDs listed by the servers on their respective machines.
This example uses an OpenAI-compatible MLX server on the coordinator, Ollama
on the mini and another OpenAI-compatible server on the Studio. Replace the
IDs, ports and SSH aliases before running it.

```sh
spool init spool-home --model /opt/models/writer --port 18437 \
  --peer spool-mini=org/reader:7b \
  --peer spool-studio@8000=/opt/models/reviewer
cd spool-home
spool plan mission.json --action team --allow ssh
```

Initialization and this plan contact no hosts. The JSON from `init` lists
the peers in order, the SHA-256 of `worker.py` and commands for live checks.
The generated `pool.json` uses the following conventions.

* Without a port, Spool uses Ollama on port 11434. With a port, it uses the
  OpenAI-compatible endpoint on that machine's loopback interface. The port
  after `@` belongs to the model server. Configure SSH ports in SSH config.
* Supply one to sixteen distinct aliases. Each peer gets its own group and
  solo action named `peer-1`, `peer-2` and so on. Model IDs must fit one
  shell-safe word. Absolute model paths require a server port.
* The default action uses only the coordinator's writer, `local` with a port
  or `ollama` otherwise. Pin `--action team` for the readers and local writer.
  The starter mission budgets one unit per reader and one for the writer.
  Subscription and API examples stay disabled.

For one Mac, omit the peers and try `spool init solo --model org/writer:7b`
in a fresh directory. Without a model, all templates start disabled.

## Install the adapter on confirmed peers

Use existing aliases in the coordinator's `~/.ssh/config`. Confirm each
machine's host key independently and establish noninteractive SSH access
before continuing. Spool reserves `local` in any letter case for the coordinator.
Check that each remote account starts in its home
directory and can run `python3`. Confirm local inference on every server.
A loopback endpoint can still forward requests elsewhere.

From the generated `spool-home`, review one peer at a time. The first
command lists matching enabled routes without a connection. The second
checks the standard worker over SSH. Neither command runs a model.

```sh
spool peer --host spool-mini
spool peer --host spool-mini --check
```

Compare `worker_sha256` with the adapter from `init`. Only `missing` and
`update` return a `review_sha256`. Review the alias, workers and file
digests. Copy that review value to `REVIEW` and run the install while the
factory is idle.

```sh
spool peer --host spool-mini --install --expect "$REVIEW"
spool peer --host spool-mini --check
```

Check for `current` and repeat the process for `spool-studio` using its own
review. On desktop, use **Connections → Sign-ins → SSH worker** in a trusted
all-in factory. Inspect one peer and confirm the exact change in the native
dialog. Changing the factory, target or adapter invalidates the review.

The installer sends a fixed setup program and the public adapter bundled
with the CLI. It never transfers the pool, local state, provider accounts or
sign-in data. It targets only `~/spool-home/worker.py` on macOS and Linux.
Existing files qualify for updates only when their SHA-256 matches a known
earlier Spool adapter. Updates preserve the old bytes in
`~/spool-home/.worker-<old SHA-256>.bak` with owner-only access. A conflicting
backup, links, unexpected ownership or unsafe permissions block installation.
Custom paths and unrecognized files stay under your control.

If you see `changed` or `unconfirmed`, check the peer again before acting.
Spool never retries a write automatically. To restore an earlier version,
stop work on that peer, verify the backup's digest against the receipt,
and point the resource command at the verified backup in a separate pool.
Keep each machine's sign-ins local. [Check sign-ins](access.md) separately.

For Ollama readers, add `"--response-schema"` to each peer's resource
command to constrain the review to a brief and empty edits. Add
`"--no-think"` independently to request a direct answer. Use a matching
worker on each Mac. [Local model settings](providers.md#constrain-an-ollama-review)
describe both flags. Make these choices before freezing a queue or
preparing a browser reader because they change the pool fingerprint.

## Check readiness and run

```sh
spool plan mission.json --action team --allow ssh --live
```

Look for `model_listed` for the two readers and writer. This plan probes
only the selected team, with no source or inference request. When ready,
the next command sends the declared source to both peers.

```sh
spool run mission.json --id trio --action team --allow ssh --live
spool trace trio
spool status trio
spool patch mission.json --id trio
```

A successful starter run uses three units and produces a verified candidate
under `.spool/runs/trio/candidate/`. The coordinator checks the expected
text change in `slots.py` without executing the proposal. The input stays
unchanged. If SSH disconnects, [inspect the outstanding work](protocol.md#recover-a-run)
before retrying. A remote job may still be running.

See [provider setup](providers.md) for other adapters and [the agent
protocol](protocol.md) for custom missions, grants and capacity limits.
