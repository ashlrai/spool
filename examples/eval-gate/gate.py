"""Synthetic paired-evaluation gate; no model calls or external services."""

import re


def promote(training, held_out, rule="paired"):
    """Return a decision, raising ValueError for malformed receipt data."""
    if rule not in ("task-id", "digest", "paired"):
        raise ValueError("unknown rule")
    if not training or not held_out:
        raise ValueError("nonempty training and holdout required")
    if not isinstance(training, list) or not isinstance(held_out, list):
        raise ValueError("expected lists of receipts")
    seen_ids, seen_digests = set(), set()
    for rows, paired in ((training, False), (held_out, True)):
        fields = {"task_id", "input_sha256"}
        if paired:
            fields |= {"incumbent", "challenger"}
        for row in rows:
            if not isinstance(row, dict) or set(row) != fields:
                raise ValueError("invalid receipt fields")
            task, digest = row["task_id"], row["input_sha256"]
            if not isinstance(task, str) or not task.strip():
                raise ValueError("empty task ID")
            if not isinstance(digest, str) or not re.fullmatch(r"[0-9a-f]{64}", digest):
                raise ValueError("invalid input digest")
            if paired and any(type(row[arm]) is not bool for arm in ("incumbent", "challenger")):
                raise ValueError("paired outcomes must be booleans")
            if task in seen_ids:
                raise ValueError("duplicate task ID")
            seen_ids.add(task)
            if rule != "task-id" and digest in seen_digests:
                raise ValueError("duplicate input snapshot")
            seen_digests.add(digest)
    incumbent = sum(row["incumbent"] for row in held_out)
    challenger = sum(row["challenger"] for row in held_out)
    losses = sum(row["incumbent"] and not row["challenger"] for row in held_out)
    return challenger > incumbent and (rule != "paired" or losses == 0)
