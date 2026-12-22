# Train a local routing model

This optional planner learns which action to suggest from a mission's family
and goal. It fine-tunes the last transformer block of
[MiniLM-L3-v2](https://huggingface.co/sentence-transformers/paraphrase-MiniLM-L3-v2/tree/4ca70771034acceecb2e72475f72050fcdde4ddc)
(Apache-2.0) and a new classification head on CPU. It can only return one
action identifier from the training panel. The runtime still checks the
configured pool, permissions and remaining budget.

## Reproduce locally

From the repository root, use Python 3.12 and `uv`. The initial setup needs
public package downloads and about 70 MB of model files. The fetch command
checks each base file against a pinned SHA-256 digest. Training and prediction
then work offline. No Hugging Face account or provider credentials are needed.

```sh
uv venv --python 3.12 training/.venv
py="$PWD/training/.venv/bin/python"
uv pip install --python "$py" --torch-backend cpu -r training/requirements.txt
"$py" -I training/router.py fetch
"$py" -m unittest discover -s training -v
```

Run the bundled offline experiment once in a fresh directory, then train on
its exported records. The script refuses to overwrite a checkpoint.

```sh
cargo run -- up target/router-demo
"$py" -I training/router.py train target/router-demo/trial/train.jsonl target/router-model
printf '%s\n' '{"family":"topology","goal":"Find the longest path in a dependency graph."}' |
  "$py" -I training/router.py predict target/router-model
```

The prediction is one JSON object such as `{"action":"pair"}`. To pin
the model for Spool, create a pool copy in a fresh directory. Use absolute
paths because planners run with a temporary working directory. The example
uses the manifest of the checkpoint you just trained.

```sh
"$py" -I - <<'PY'
import hashlib, json
from pathlib import Path

root = Path.cwd()
model = root / "target/router-model"
pool = json.loads((root / "target/router-demo/pool.json").read_text())
pin = hashlib.sha256((model / "manifest.json").read_bytes()).hexdigest()
pool["planner"] = [
    str(root / "training/.venv/bin/python"), "-I", str(root / "training/router.py"),
    "predict", str(model), "--manifest-sha256", pin,
]
dest = root / "target/router-pool"
dest.mkdir()
(dest / "pool.json").write_text(json.dumps(pool, indent=2))
PY
cargo run -- --pool target/router-pool/pool.json plan target/router-demo/next/mission.json --planner
```

The pin binds the manifest to the planner arguments. The manifest records
the training file, script and output weight digests, action order, software
versions, update magnitude for a layer in the final block, seed and elapsed
time. Use a trusted script and checkpoint directory. Preserve the original
pin independently when moving a checkpoint between machines.

## How outcomes become labels

Each line of `train.jsonl` has the following shape.

```json
{"task":"example","family":"capacity","goal":"Fit jobs into slots","action":"solo","verified":true,"units":1,"split":"train"}
{"task":"example","family":"capacity","goal":"Fit jobs into slots","action":"pair","verified":true,"units":3,"split":"train"}
```

Each task must have exactly one outcome per action, with the same family and
goal across actions. The trainer infers 2–64 action IDs from the panel and
rejects incomplete comparisons, duplicate keys and non-training rows. It
chooses the lowest-unit verified action. Ties favor `solo`, then alphabetical
order. Tasks without a verified repair are counted and omitted. With zero
verified tasks training stops. Treat goals, datasets and checkpoints as
private unless cleared for sharing.

The encoder sees the first 128 tokens including the family and special tokens.
Attention-masked mean pooling feeds the classifier. AdamW uses learning
rates 0.0003 for the last block and 0.003 for the head. Defaults are eight
epochs, seed 17 and batches of eight. Use `--epochs` to change the number of
passes. Expect cold starts from loading PyTorch in each planner process.

The bundled three training tasks are a smoke test. Compare the frozen planner
with the incumbent and the deterministic router on independent paired tasks
before adopting a model. Include planner latency, resource units and failed
repairs. The [evaluation plan](../docs/design.md#is-it-getting-better) explains the evidence
needed to establish improvement.
