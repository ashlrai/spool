# Measuring an autonomous engineering loop

The question is whether the next policy completes more verified work with
the same resources. A prettier transcript, a shorter answer or a passing
check on an unchanged input cannot answer it.

## First experiment

Investigate when it pays to send a second worker to read a problem before
the writer starts. Compare a single writer against a policy that can choose
both the worker and the amount of investigation. Keep the pool, task,
source, budget and verifier fixed within a pair. Charge every dispatch,
including analysis, retries and rejected candidates.

| Evidence | Decision it supports |
| --- | --- |
| A failing input, a passing reference and a plausible wrong edit rejected by the check | The task can distinguish at least these outcomes. |
| A complete pair for each reserved problem, with task IDs and input digests | The policies saw comparable work. |
| A successful independent check tied to a candidate digest | This snapshot passed this check. |
| The policy digest on a subsequent dispatch | The runtime actually used the decision. |

Use three groups. Fit weights on training problems. Select a candidate on
development problems if tuning is necessary. Seal the confirmation set until
the candidate is fixed. Keep variants of a problem together, including
renamings, generated examples of the same bug and retries. Reusing a public
fixture is a regression test. It cannot establish generalization.

For a retry study, give both actions the same writer, unit cost, mission,
hint map and verifier. Set different [attempt ceilings](protocol.md#compare-retry-limits).
Include the first failed call in the cost of a successful retry. If training
selects the incumbent again, both confirmation arms may take the same route.
Inspect the action in each pair before attributing any change to retries.

## Scorecard

* Report verified repairs divided by **all** assigned tasks. Show refusals,
  timeouts, inconclusive checks, and unresolved attempts separately.
* Compare paired wins and losses and show results for every task family.
  Reject a trade that breaks a previously solved family.
* Report total resource units per verified repair, elapsed time and peak
  concurrency. Zero repairs makes cost per repair undefined. Keep measured
  token usage, declared scheduling units and actual charges distinct.
* Preserve both policies and trial outcomes. A tie leaves the incumbent in
  place. A missed sample floor or incomplete pair means insufficient evidence.

For live stochastic models, predeclare a sample size and a practically useful
effect, randomize order within matched blocks, repeat across seeds and show
uncertainty by problem. Track subsequent reversions and failed downstream
checks. A deterministic demo can prove the mechanics without establishing
a live speedup or model quality claim.

## Moving from a small router to an open language model

Start with the cheapest policy that learns from verifier outcomes. Keep a
deterministic control available at every step. A larger teacher can propose
alternative decisions on consented, redistributable tasks. Evaluate those
alternatives before treating them as labels. Keep private code, account
identifiers, raw command logs and model reasoning out of the training set.

Train a student to emit only the allowed decision fields. Record the base
model revision, license, data manifest, sampling parameters, seed, training
code, compute cost and resulting weight digest. Compare against the current
small router and the original student on identical held-out work. Test
invalid decisions, stale capacity, unfamiliar workers and interrupted
requests. A model that needs to override a resource limit to win is ineligible.

Promotion in a local experiment is scoped to that experiment. Wider rollout
needs new evidence from a bounded canary, a retained control and a tested
path back to the last good revision.
