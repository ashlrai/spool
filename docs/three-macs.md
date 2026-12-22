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

From the generated `spool-home`, send **only** `worker.py` to each confirmed
peer. The copy stops if the remote directory already exists. Replace the
aliases below with the same ones you supplied to `init`.

```sh
shasum -a 256 worker.py
for peer in spool-mini spool-studio; do
  ssh -T -oBatchMode=yes -oStrictHostKeyChecking=yes -oForwardAgent=no \
    -- "$peer" 'umask 077 && mkdir -m 700 spool-home &&
    cat > spool-home/worker.py && shasum -a 256 spool-home/worker.py' \
    < worker.py || break
done
```

Compare both remote hashes with the local hash and `worker_sha256` from
`init`. If a copy fails, inspect that peer before continuing. Leave existing
files in place. You can point its resource command at a verified adapter
elsewhere. Keep the pool, credentials and `.spool` directory private.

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
