# Do not promote an evaluation that loses a solved task

A renamed training snapshot is not new evidence. Even a genuinely independent
holdout can show a higher total while losing a task the incumbent solves.

Run `python3 -B -m unittest -v test_gate` from this folder with Python 3.9+
(no dependencies or accounts). These are small, deterministic synthetic
receipts, not actual model runs or commercial evaluations.

The test suite compares three rules on the same paired outcomes:

| Rule | Renamed training input | Independent holdout: V,F,F → F,V,V | Clean win: V,F,F → V,V,F |
|---|---|---|---|
| Task ID + aggregate count | Accepts (wrong) | Accepts (wrong) | Accepts |
| Digest + aggregate count | Rejects | Accepts (wrong) | Accepts |
| Digest + zero losses + strict gain | Rejects | Rejects | Accepts |

V means verified; F means failed. Every paired row shares one input digest
between its two arms and has equal synthetic weight. Training and holdout
input digests must be distinct. A tie keeps the incumbent; an invalid or
duplicate receipt is rejected. Tests use the expected decision, not just
whether a candidate gets a larger number.

This example illustrates one equal-weight, equal-budget promotion rule,
not a native Spool command or a general model-quality metric. Spool's actual
lab also considers some equal-positive-count, lower-unit comparisons. See
[the verification principle](../../docs/verification-principle.md#what-would-prove-us-wrong)
for that distinction and the source.
