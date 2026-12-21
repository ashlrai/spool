# How should a fleet spend its next unit of compute?

A developer has a half-finished change, two laptops, a coding subscription
and a model server. An agent should be able to ask for help with one failing
test, get a checked patch back, and use the outcome to make its next
decision better. It should work with just the laptop, too.

## The unit of work

A mission identifies a source snapshot, a goal, the files workers may see,
which of those files may change, a resource budget and an acceptance check.
A pool belongs to the operator. It describes what workers can do and how
to reach them. Keeping the two inputs separate lets a contributor share a
reproduction without sharing their machines or account configuration.

A policy can recommend a single worker, parallel investigation followed by
one writer, or a handoff to a different model after failure. A recommendation
carries no execution authority. The runtime checks scope, capacity, context
and cost again at dispatch. A cheaper or more capable machine outside the
allowed set is irrelevant.

## Five operations

| Operation | Contract | What to test |
| --- | --- | --- |
| Pool | Describe the eligible resources and exclusions for this mission. | A busy shared account cannot be counted twice. |
| Spawn | Reserve before sending a scoped request. Bind it to a run and attempt. | Two concurrent requests cannot both take the last slot. |
| Compact | Pass a bounded brief plus the relevant source to the next worker. | Preserve the task and file boundaries, even for long Unicode input. |
| Checkpoint | Persist completed outputs and outstanding attempts locally. | After interruption, reuse finished work and stop on uncertain effects. |
| Trace | Record topology edges, resource choices, usage and verification. | A reader can reconstruct the decision without the source or transcript. |

## From a change to a better decision

1. **Reproduce.** Run a frozen check against the starting files. Record a
   baseline failure separately from a verifier that cannot run.
2. **Route.** Filter before ranking. Include a cheap single-worker baseline.
   Multiple independent reads can overlap. Only one writer proposes a change
   to a given snapshot at a time.
3. **Verify.** Reconstruct the proposed files outside the worker process.
   Run the same check against that exact result. A model's explanation is
   never an acceptance signal. Keep the candidate separate from the checkout.
4. **Learn.** Retain failed attempts and their costs. Fit a small, inspectable
   policy on completed training tasks. Evaluate it against the incumbent on
   the same unseen problems. Reject missing evidence and regressions.
5. **Close the loop.** Pin the winning policy for the next mission. Preserve
   its predecessor and the trial report so operators can reproduce or undo
   the decision. A change to the evaluator starts a new experiment.

## Decisions inherited from the Ashlr projects

| Project | What carries over |
| --- | --- |
| [Phantom](https://github.com/AshlrAI/phantom) | Capability filtering before ranking, shared capacity, durable claims, independent receipts and held-out comparisons. |
| [Ashlr AO](https://github.com/AshlrAI/ashlr-ao) | Multiple coding tools can participate in the same workflow. An agent can drive the workflow without opening a dashboard. |
| [Locus](https://github.com/AshlrAI/locus) | The operator pins identity and scope outside worker-controlled content. |
| [Stack](https://github.com/AshlrAI/ashlr-stack) | Keep provider-specific setup behind small, independently testable adapters. |

These are design influences. Each project can ship independently. A fresh
checkout should demonstrate the complete feedback loop without another
Ashlr installation or a paid account.

## What would falsify the design?

If the single-worker control solves just as many unseen tasks at lower cost,
keep it. If a larger context only moves time into summarization, drop the
extra step. If a policy needs raw customer traces to improve on a public
benchmark, the public experiment has failed. If an interrupted run can
silently bill twice, stop scaling until recovery is reliable.

See [the experiment protocol](evaluation.md) for what counts as evidence.
