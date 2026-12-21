# Run a first repair across three Macs

One Mac coordinates the work. Two others each read the same
small Python file in parallel and return a short finding. A model on the
coordinator reads both findings and proposes an edit. Only the coordinator
checks the candidate. The peers need Python 3.9+, an SSH account and their
own model server. They do not need Spool, a checkout or shared storage.

## Start with one Mac

Run these commands where you want a new directory. Use an installed `spool`
binary and replace `MODEL_ID` with the exact name of an already installed
local model from `ollama list`. Confirm the server on each Mac uses local
inference and can return structured JSON.

```sh
spool init spool-home --model MODEL_ID
cd spool-home
spool doctor
spool doctor --live
spool plan mission.json --action ollama --live
```

Initialization creates a fresh private directory without contacting workers.
Omitting `--model` leaves every resource disabled. Passing it enables only
the coordinator's Ollama worker. `spool doctor` checks configuration and
the ledger offline. With `--live`, look for `model_listed` on the Ollama
route. This checks the local inventory without generating a response.
To test a real edit, run the mission.

```sh
spool run mission.json --id first --action ollama --live
spool status first
spool trace first
```

The expected edit replaces `total + busy` with `total - busy` in `slots.py`.
The verifier compares the resulting text without executing the proposal.
On success, inspect `.spool/runs/first/candidate/slots.py`. The input stays
unchanged. A second attempt needs a new ID. Keep `.spool` private. The pool
and mission include absolute paths on your Mac. Update them if you move
the directory.

## Connect two readers

The example aliases work equally well for two more MacBooks.
Use two SSH aliases in the coordinator's `~/.ssh/config`. Substitute the
actual names and accounts of machines you administer.

```sshconfig
Host spool-mini
    HostName your-mini.local
    User your-mini-user
    ForwardAgent no

Host spool-studio
    HostName your-studio.local
    User your-studio-user
    ForwardAgent no
```

Verify each peer's host key independently and establish SSH access before
running the commands below. Spool requires known host keys and noninteractive
login. From the local `spool-home`, copy **only** the generated adapter to a
fresh directory under each remote account's home.

```sh
for peer in spool-mini spool-studio; do
  ssh -T -oBatchMode=yes -oStrictHostKeyChecking=yes "$peer" 'mkdir -m 700 spool-home' &&
  scp -oBatchMode=yes -oStrictHostKeyChecking=yes worker.py "$peer:spool-home/worker.py" &&
  ssh -T -oBatchMode=yes -oStrictHostKeyChecking=yes "$peer" python3 -I spool-home/worker.py --help
done
```

Check both results. The relative path assumes the SSH session starts in the
remote account's home. For a preexisting directory, inspect the installed
adapter before replacing anything. Use absolute remote paths in the resource
command if Python or the adapter is elsewhere. SSH commands accept simple
words. Shell expansions such as `~` and `$HOME` are unnecessary.

In `pool.json`, find `resources.mini-ollama` and `resources.studio-ollama`.
Each command calls `python3 -I spool-home/worker.py ollama --model MODEL_ID`
on its respective host. Set the model argument to the model installed on
that Mac and set `disabled` to `false` for both. If you initialized without
a model, configure and enable `resources.ollama` as well. No API keys or
SSH credentials belong in this file.

New pools opt in to checks with `"probe": true`. For an older setup, upgrade
`worker.py` on all three Macs before adding that field to each resource.
Check the readers over SSH before sending the source.

```sh
spool doctor --live --allow ssh
spool plan mission.json --action three-macs --allow ssh --live
spool run mission.json --id trio --action three-macs --allow ssh --live
spool trace trio
spool status trio
```

The expected plan names `mini-ollama` and `studio-ollama` as readers and
`ollama` as writer. Inspect the trace for the dispatches and the final
status for verification. Each call costs one configured unit. The starter
mission permits three. If a connection drops, check both the run status and
the affected peer before retrying. An interrupted connection can leave
work running remotely.

## Add another provider

The generated pool also has a single-writer action for every resource.
Review the [provider setup guide](providers.md), replace placeholder
arguments and enable only the resources you intend to use. CLI tools need
a sign-in on the machine where they run. Check its noninteractive `PATH`
for the right binary. For SSH resources keep `env` empty. Provision each
worker's own environment on its host.

| Resource | What to configure | Controller grant |
| --- | --- | --- |
| `local` | Replace `LOCAL_MODEL` and check the OpenAI-compatible loopback port, initially 8000 | None |
| `codex`, `claude`, `grok` | Sign in through each CLI on the coordinator | `subscription` |
| `devin` | Sign in and replace the absolute workspace placeholder with an empty directory you have already trusted | `subscription` |
| `glm` | Install Claude Code, set `ZAI_CODING_PLAN_KEY` in the environment and replace `GLM_MODEL` | `subscription` |
| `openai` | Replace `OPENAI_MODEL`, set `OPENAI_API_KEY` and select the intended organization and project | `credit` |
| `anthropic` | Replace `ANTHROPIC_MODEL`, set `ANTHROPIC_API_KEY` and select the intended workspace | `credit` |
| `mini-codex`, `studio-claude` | Sign in on the appropriate peer and confirm the CLI is on its SSH path | `ssh,subscription` |

The `peer-review` action uses those two CLI peers and the local Ollama
writer. Check the CLI prerequisites with `spool doctor --live --allow ssh,subscription`.
A [probe](providers.md#check-one-worker-without-sending-a-task) can find a
CLI without confirming sign-in or remaining quota. Preview the route with
`spool plan mission.json --action peer-review --allow ssh,subscription --live`.
Running it sends source to the peers and may incur provider charges.

Each local CLI and its matching peer share one subscription group. That
limits both routes together to one simultaneous call on this coordinator.
Keep one coordinator and pool directory for each shared ledger. Edit the
groups to reflect actual account sharing and limits. The initial five
units per subscription or credit group are example dispatch allowances.
Verify billing, available credit and overage settings with each provider
before dispatch. A Spool allowance cannot cap a provider invoice.
