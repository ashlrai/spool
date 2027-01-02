# Repair a cycle status bug

An early version of Spool reported a verified repair even when every task
already passed. This example uses the last 17 lines of
[`src/lab.rs` at 27343d4](https://github.com/ashlrai/spool/blob/27343d4026c87dd7f7f3b1e6f7175cd71593507e/src/lab.rs#L537)
and the [fix in 040af6d](https://github.com/ashlrai/spool/commit/040af6d71f77640bdeecc25b60629b014912fca8).

Use a POSIX shell at the root of a [Spool checkout](https://github.com/ashlrai/spool).
You need `spool`, `git`, `python3` (3.9 or newer) and `cmp` on your path.
Here `--live` checks that the local script is ready. The repair needs no
account or Rust compiler. If `cycle-demo` already exists, use a new name
in both places below.

```sh
(
  set -e
  python3 examples/cycle-repair/prepare.py cycle-demo
  cd cycle-demo
  spool run mission.json --id repair --live
  spool trace repair
  spool patch mission.json --id repair
  cmp .spool/runs/repair/candidate/src/lab.rs fixed.txt
)
```

The offline writer deliberately inverts two outcomes on its first attempt.
The verifier rejects that edit and selects two examples from the mission's
approved hints. On retry, the writer derives one correction from each hint.
Expect a failed baseline, one rejected change, one verified change and two
local units spent. The patch applies to the excerpt only. On success,
`cmp` prints nothing and the shell returns to the repository root.

By default the verifier checks exact bytes against the historical fix. It uses text
patterns to select hints and never compiles or runs proposed Rust. A different
but equivalent implementation will fail. This exercises a bounded retry with
a scripted worker. It does not measure model quality or train a policy.

To accept either order of the two independent status checks, repeat the
block with `python3 examples/cycle-repair/prepare.py other-demo --either-order`
and `cd other-demo` in place of the two lines that use `cycle-demo`.
This accepts exactly two reviewed byte sequences.

The optional tests need `rustc` with Rust 2021 support. Run
`python3 -m unittest discover -s examples/cycle-repair` from the repository
root. They compile only the pinned reference blocks in both orders and compare
the status and stopping position on all 39 sequences of one to three outcomes.

To try a [local model](../../docs/providers.md), prepare a fresh directory
and replace the rule worker's command in `pool.json` with the adapter command.
Use an absolute adapter path and a model listed by your server. Keep two
attempts within both the group limit and the mission budget.
