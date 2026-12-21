"""Fine-tune a CPU MiniLM router from Spool's paired training outcomes."""

import argparse
from collections import Counter
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import sys
from tempfile import TemporaryDirectory
from time import perf_counter
from urllib.request import urlopen

# The explicit fetch command is the only operation needing a network.
os.environ.update(HF_HUB_OFFLINE="1", HF_HUB_DISABLE_TELEMETRY="1", TOKENIZERS_PARALLELISM="false")
BASE = "sentence-transformers/paraphrase-MiniLM-L3-v2"
REVISION = "4ca70771034acceecb2e72475f72050fcdde4ddc"
CACHE = Path(__file__).resolve().parent / ".spool" / "base"
FILES = {
    "config.json": "fc00f0ca1c3380f17937a4050908dd2cf743c36bebe437cf448b8aa4e7ddfe4d",
    "tokenizer.json": "a9576e4dadfe7f78f071a1c00ba6902cc83ec6ed7e9b590ee974950bd4d54393",
    "model.safetensors": "cf1e4e2d420c664973037c3c73125d7a8fc69952495093ef8f50596f8943a433",
}
SEED = 17
BATCH = 8
TOKENS = 128


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def check(path, expected):
    if not path.is_file() or digest(path) != expected:
        raise ValueError(f"Missing or mismatched file: {path.name}")


def fetch():
    CACHE.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(dir=CACHE) as tmp:
        for name, sha in FILES.items():
            target = CACHE / name
            if target.is_file() and digest(target) == sha:
                continue
            part = Path(tmp) / name
            with urlopen(f"https://huggingface.co/{BASE}/resolve/{REVISION}/{name}", timeout=90) as response:
                part.write_bytes(response.read(71_000_000))
            check(part, sha)
            part.replace(target)
    return {"base": BASE, "revision": REVISION}


def unique_fields(items):
    result = dict(items)
    if len(result) != len(items):
        raise ValueError("Duplicate JSON key")
    return result


def action_id(value):
    return isinstance(value, str) and re.fullmatch(r"[a-zA-Z0-9_-]{1,96}", value)


def text_field(value, limit):
    return isinstance(value, str) and value.strip() and len(value) <= limit


def prompt(row):
    if not text_field(row["family"], 128) or not text_field(row["goal"], 16384):
        raise ValueError("Expected a nonempty family and goal within length limits")
    return f'Family: {row["family"]}\nGoal: {row["goal"]}'


def examples(data):
    """Require comparable trials. Unverified outcomes cannot become targets."""
    groups = {}
    actions = set()
    keys = {"task", "family", "goal", "split", "action", "verified", "units"}
    for number, raw in enumerate(data.splitlines(), 1):
        row = json.loads(raw, object_pairs_hook=unique_fields)
        if not isinstance(row, dict) or row.keys() != keys or row["split"] != "train":
            raise ValueError(f"Expected a train record at line {number}")
        if (not text_field(row["task"], 256) or not action_id(row["action"])
                or type(row["verified"]) is not bool or type(row["units"]) is not int
                or row["units"] < 0):
            raise ValueError(f"Invalid outcome at line {number}")
        actions.add(row["action"])
        mission = (row["family"], row["goal"])
        original, trials = groups.setdefault(row["task"], (mission, {}))
        if original != mission or row["action"] in trials:
            raise ValueError(f"Inconsistent or duplicate outcome at line {number}")
        trials[row["action"]] = (row["verified"], row["units"])

    if not 2 <= len(actions) <= 64:
        raise ValueError("Expected between 2 and 64 candidate actions")
    winners = []
    for task in sorted(groups):
        (family, goal), trials = groups[task]
        text = prompt({"family": family, "goal": goal})
        if trials.keys() != actions:
            raise ValueError("Each task needs all candidate outcomes")
        # Prefer solo when the verified alternatives cost the same.
        valid = [(units, action != "solo", action)
                 for action, (passed, units) in trials.items() if passed]
        if valid:
            winners.append((text, min(valid)[2]))
    if not winners:
        raise ValueError("No verified training outcomes")
    return winners, len(groups) - len(winners), sorted(actions)


def network(directory, labels):
    import torch
    from transformers import BertConfig, BertModel, BertTokenizerFast

    torch.set_num_threads(2)
    torch.manual_seed(SEED)
    for name in ("config.json", "tokenizer.json"):
        check(directory / name, FILES[name])
    config = BertConfig.from_json_file(directory / "config.json")
    tokenizer = BertTokenizerFast(tokenizer_file=str(directory / "tokenizer.json"))
    model = torch.nn.ModuleDict({
        "encoder": BertModel(config),
        "head": torch.nn.Linear(config.hidden_size, len(labels)),
    })
    return model, tokenizer


def logits(model, tokenizer, texts):
    x = tokenizer(texts, return_tensors="pt", truncation=True, max_length=TOKENS, padding=True)
    states = model["encoder"](**x).last_hidden_state
    mask = x.attention_mask.unsqueeze(-1)
    pooled = (states * mask).sum(1) / mask.sum(1)
    return model["head"](pooled)


def train(data_path, output, epochs):
    if output.exists():
        raise ValueError("Use a new output directory for each checkpoint")
    if not 1 <= epochs <= 100:
        raise ValueError("Expected 1 to 100 epochs")
    with data_path.open("rb") as stream:
        data = stream.read(16_777_217)
    if len(data) > 16_777_216:
        raise ValueError("Training file exceeds 16 MiB")
    pairs, skipped, labels = examples(data)
    check(CACHE / "model.safetensors", FILES["model.safetensors"])
    started = perf_counter()
    import torch
    import transformers
    from safetensors.torch import load_file, save_file

    model, tokenizer = network(CACHE, labels)
    state = load_file(CACHE / "model.safetensors")
    # Older BERT snapshots serialized this now-generated, fixed buffer.
    state.pop("embeddings.position_ids")
    model["encoder"].load_state_dict(state, strict=True)
    del state
    model["encoder"].requires_grad_(False)
    last = model["encoder"].encoder.layer[-1]
    last.requires_grad_(True)
    # Frozen blocks remain deterministic. Only the final block uses dropout.
    model.eval()
    last.train()
    optimizer = torch.optim.AdamW([
        {"params": last.parameters(), "lr": 0.0003},
        {"params": model["head"].parameters(), "lr": 0.003},
    ])
    probe = last.output.dense.weight.detach().clone()
    for _ in range(epochs):
        order = torch.randperm(len(pairs)).tolist()
        for offset in range(0, len(order), BATCH):
            batch = [pairs[i] for i in order[offset:offset + BATCH]]
            target = torch.tensor([labels.index(label) for _, label in batch])
            optimizer.zero_grad()
            scores = logits(model, tokenizer, [text for text, _ in batch])
            loss = torch.nn.functional.cross_entropy(scores, target)
            loss.backward()
            torch.nn.utils.clip_grad_norm_(model.parameters(), 1.0, error_if_nonfinite=True)
            optimizer.step()

    delta = (probe - last.output.dense.weight.detach()).abs().max().item()
    if not delta > 0:
        raise ValueError("No final encoder block update detected")
    output.parent.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(dir=output.parent) as work:
        staging = Path(work) / "checkpoint"
        staging.mkdir(mode=0o700)
        for name in ("config.json", "tokenizer.json"):
            shutil.copyfile(CACHE / name, staging / name)
        weights = staging / "model.safetensors"
        save_file(model.state_dict(), weights)
        report = {
            "base": BASE, "revision": REVISION, "license": "Apache-2.0",
            "actions": labels, "seed": SEED, "epochs": epochs, "batch_size": BATCH,
            "tokens": TOKENS, "torch": torch.__version__, "transformers": transformers.__version__,
            "train_sha256": hashlib.sha256(data).hexdigest(), "script_sha256": digest(Path(__file__)),
            "targets": Counter(label for _, label in pairs), "unverified_tasks": skipped,
            "weights_sha256": digest(weights), "encoder_max_change": delta,
            "cpu_threads": torch.get_num_threads(), "wall_seconds": round(perf_counter() - started, 3),
        }
        (staging / "manifest.json").write_text(json.dumps(report, indent=2) + "\n")
        report["manifest_sha256"] = digest(staging / "manifest.json")
        staging.rename(output)
    return report


def predict(directory, raw, pin=None):
    if len(raw) > 131072:
        raise ValueError("Mission exceeds 128 KiB")
    row = json.loads(raw, object_pairs_hook=unique_fields)
    if not isinstance(row, dict) or row.keys() != {"family", "goal"}:
        raise ValueError("Expected only family and goal")
    text = prompt(row)
    metadata = (directory / "manifest.json").read_bytes()
    if pin is not None and hashlib.sha256(metadata).hexdigest() != pin:
        raise ValueError("Unexpected checkpoint manifest")
    manifest = json.loads(metadata, object_pairs_hook=unique_fields)
    if pin is not None:
        check(Path(__file__), manifest["script_sha256"])
    labels = manifest["actions"]
    if (not isinstance(labels, list) or not 2 <= len(labels) <= 64
            or not all(action_id(label) for label in labels) or labels != sorted(set(labels))
            or manifest["revision"] != REVISION
            or manifest["base"] != BASE or manifest["tokens"] != TOKENS):
        raise ValueError("Incompatible routing checkpoint")
    weights = directory / "model.safetensors"
    check(weights, manifest["weights_sha256"])
    import torch
    from safetensors.torch import load_file

    model, tokenizer = network(directory, labels)
    model.load_state_dict(load_file(weights), strict=True)
    model.eval()
    with torch.inference_mode():
        scores = logits(model, tokenizer, [text])
        if not torch.isfinite(scores).all():
            raise ValueError("Non-finite action scores")
        return {"action": labels[scores.argmax().item()]}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("fetch")
    fit = commands.add_parser("train")
    fit.add_argument("data", type=Path)
    fit.add_argument("output", type=Path)
    fit.add_argument("--epochs", type=int, default=8)
    infer = commands.add_parser("predict")
    infer.add_argument("checkpoint", type=Path)
    infer.add_argument("--manifest-sha256")
    args = parser.parse_args()
    try:
        if args.command == "fetch":
            result = fetch()
        elif args.command == "train":
            result = train(args.data, args.output, args.epochs)
        else:
            result = predict(args.checkpoint, sys.stdin.buffer.read(131073), args.manifest_sha256)
    except (OSError, ValueError, TypeError, KeyError, RuntimeError, ImportError) as error:
        parser.exit(1, f"router: {error}\n")
    print(json.dumps(result))


if __name__ == "__main__":
    main()
