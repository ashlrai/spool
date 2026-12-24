# The verification principle

**Compute gives us capacity. Resources give that capacity tools. Time is the
budget. Verification is what turns their use into productive work.** Spool's
company-agnostic, code-first loop should optimize proven results, not activity,
tokens, agents, or raw parallelism.

## The equation

For a fixed interval `T > 0`, let `R` be the available resource vector (not an
assumption that every resource is authorized), `C(t)` the available compute
rate, and `x` a feasible allocation of work. Useful output is

```text
V(x,T) = Σᵢ∈U [ wᵢ × Aᵢ(x,T) × Lᵢ(T) ]

x* ∈ argmaxₓ∈F(C,R,T) [ V(x,T) / T ]
```

Here `U` is the set of *distinct* outcome identities in a defined work class,
`w_i ≥ 0` is a predeclared outcome weight (units: verified work points),
`A_i = 1` only when the exact outcome has an applicable, sound acceptance
receipt, and `L_i = 1` only while that accepted result has not been invalidated
or reverted. All other terms are zero. `V` is verified work points; `V / T`
is points per elapsed hour if `T` is measured in hours. Report points per
observed dollar separately; unknown or zero cost is not a denominator.

When a maximizer exists, `x*` denotes a best feasible allocation. Otherwise use
the supremum as the theoretical bound, not an achieved result.

The feasible set `F` preserves applicable permissions, budget, local
compute/storage, resource quotas, time limits, and acceptance criteria.
Compute has its own units (for example CPU-hours); model usage, credits and
time windows retain their units. They are not added as if interchangeable.
Allow idle/no-op choices. An observed capability is not a grant to use it.

## Conditional proof

Assume the acceptance predicate is sound for the declared work class and
revision: if `A_i = 1`, outcome `i` meets that specific criterion. Assume
outcome identities distinguish work correctly and invalidation evidence is
applied before projection. Each nonzero term in `V` is therefore a distinct
accepted outcome still in force at the evaluation time. Summing nonnegative
weights counts only those outcomes; duplicate receipts cannot increase the
sum because `U` is a set. A confirmed reversal makes `L_i = 0`, removing
the corresponding weight. A stale, mismatched or incomplete proof sets
`A_i = 0` for a current claim. This proves the counting property conditionally,
not the correctness of every check or the value of every accepted change.

If an added resource expands the feasible set without changing costs, work
criteria or the evaluation window, the *best feasible objective* cannot fall:
the old feasible allocation remains available. This is a set-inclusion
argument, not a promise that a scheduler finds that optimum. Contention,
coordination, failures, changing costs and stricter checks can invalidate the
premise. A measured code change to the loop is useful only against comparable
criteria and intervals and must pass its own acceptance. Learning can improve
future choices; there is no theorem that autonomous self-modification improves
the system, or that more agents produce more accepted work.

## Small synthetic counterexamples

| Situation | Arithmetic | Lesson |
| --- | --- | --- |
| More compute, more overhead | 4 work units: 12 candidates - 4 failed/overhead = 8 accepted points; 8 work units: 20 - 13 = 7 points in the same hour | Realized throughput can decrease despite more resources |
| Duplicate receipts | Five receipts with identities `a, a, b, b, c` and equal weight produce 3 points, not 5 | Repeated activity is not extra output |
| Reversal | Three accepted points, one subsequently reverted, yield 2 current points | Preserve history; remove reversed work from current output |
| Stale proof | One acceptance on revision `r1` cannot verify an untested `r2`: 0 current points for `r2` | A previous green check is not proof for new work |
| Unknown cost | 2 accepted points in 1 hour and unknown USD usage: 2 points/hour; points/USD unknown | Do not invent efficiency evidence |

Spool can scale the amount of work that is feasible beyond what a single human
can execute directly, while retaining evidence and human steering. That is a
design opportunity, not a benchmark or a claim of unlimited scaling. The
open-source, provider-neutral advantage is a common inspectable record of
resources, attempts and proofs; the standard of comparison stays the same
regardless of which company supplied the compute, model or tool.

## A federated scaling hypothesis

People supply goals, judgment, knowledge and (when they choose) contributed
compute. Shared acceptance criteria align that effort without implying common
ownership or consent to share data or credentials. For the same elapsed time
`T`, heterogeneous compute remains a vector of resources by class and unit;
normalize only within a comparable, measured class with a justified
conversion. The federated open-source proposition is that independently
contributed capability, under each participant's permissions and boundaries,
can support many parallel efforts serving a common goal.

An illustrative continuous approximation for one normalized compute class is:

```text
V(T) = ∫₀ᵀ η(t) C(t) dt
```

`C(t)` is normalized compute units per hour, `η(t)` is net verified work points per
normalized compute unit, and `T` is elapsed hours; the integral has units of
verified work points. This form assumes a zero interval baseline, comparable
outcome weights and acceptance criteria, and that reversals/losses are allocated
to signed `η(t)` in the same measured interval. If losses occur independently
of compute, use a separate measured cumulative loss term instead:
`V(T) − V(0) = ∫₀ᵀ η_gross(t) C(t) dt − L(T)`. The discrete acceptance receipts
and reversal ledger above remain authoritative; the integral is only an
approximation, not a substitute for evidence.

At fixed time, extra compute can expand potential work, but communication,
review, shared I/O, duplicated effort and contention may reduce `η` and marginal
returns. More participants may also contribute knowledge and new goals rather
than comparable compute. Measure effective throughput, coordination overhead,
marginal verified outcomes per additional normalized unit, and uncertainty over
comparable intervals. With enough controlled observations one could compare
a power-law fit `V ≈ k C_total^α` against simpler linear/saturating alternatives
using out-of-sample error and uncertainty; no exponent or causal scaling law is
asserted. Matching the impact of frontier laboratories through broad,
provider-neutral participation is an aspiration, not a measured comparison,
forecast or guarantee.

## What would prove us wrong?

Spool already has a bounded, testable mechanism. At public source revision
`ece37a78399600ddca50326de5d94ea4dfa85fb8`,
[the experiment protocol](https://github.com/ashlrai/spool/blob/ece37a78399600ddca50326de5d94ea4dfa85fb8/docs/protocol.md#compare-ways-of-working)
trains each action on the training jobs, chooses the best action per family,
and compares the frozen challenger against the incumbent on held-out jobs.
[The implementation](https://github.com/ashlrai/spool/blob/ece37a78399600ddca50326de5d94ea4dfa85fb8/src/lab.rs#L47-L95)
requires conclusive verified or failed receipts and matched input hashes.
The [trial](https://github.com/ashlrai/spool/blob/ece37a78399600ddca50326de5d94ea4dfa85fb8/src/lab.rs#L444-L558)
keeps the incumbent unless the challenger solves more, or solves the same
positive number for fewer units, with zero incumbent successes lost.
Repeated source snapshots are refused across the experiment
([source](https://github.com/ashlrai/spool/blob/ece37a78399600ddca50326de5d94ea4dfa85fb8/src/lab.rs#L128-L145)).
This catches equal content snapshots even if renamed, but does not itself
prove all semantically related task variants are separated.

The [account-free demonstration](https://github.com/ashlrai/spool/blob/ece37a78399600ddca50326de5d94ea4dfa85fb8/docs/start.md#2-see-it-work)
uses small local Python worker scripts, not model quality measurements.
Its source uses a three-unit budget per task, and a held-out follow-up is
checked against the selected policy
([source](https://github.com/ashlrai/spool/blob/ece37a78399600ddca50326de5d94ea4dfa85fb8/src/lab.rs#L580-L715)).
Run the documented demo only in a disposable environment with already
verified local tooling; this note did not run it or activate a policy.

Here are three invented paired-receipt cases. Every position represents a
distinct held-out input with the same input hash in both arms. V means
verified, F means failed, and each receipt consumes three synthetic units.
All comparisons use equal total units, not an asserted dollar cost.

| Case | Incumbent | Challenger | Verified totals | Units per arm | Incumbent losses | Expected choice |
| --- | --- | --- | --- | --- | --- | --- |
| Same-budget win | V,F | V,V | 1 versus 2 | 6 | 0 | Challenger |
| Exact tie | V,F | V,F | 1 versus 1 | 6 | 0 | Incumbent |
| Extra wins with incumbent loss | V,F,F | F,V,V | 1 versus 2 | 9 | 1 | Incumbent |

A minimal reproducible arithmetic check uses the predicate
`losses == 0 && (challenger_verified > incumbent_verified ||
(challenger_verified == incumbent_verified && challenger_verified > 0 &&
challenger_units < incumbent_units))`. Counting each pair's statuses and
three-unit receipts gives the expected choice in all three cases. The private,
pure-data check passed 3/3; it did not run Spool, its workers or policies.

Keep elapsed wall-clock time, actual measured cost by currency, estimated cost,
internal budget units and rework as separate observations. Record training
and holdout work separately, including failed and repeated attempts; never
omit rework to make a rate look better. A win in unit budget is not proof of
a faster run or cheaper dollars. Fix the task set, comparable criteria and
matched budget for the hypothesis; preserve receipts and the incumbent.
Prospective experiments can refute a proposed improvement by showing no
positive verified gain at equal units, regressions on previously solved
tasks, or unfavorable measured time/cost/rework. This is a way to test
one improvement, not evidence of universal scaling or an automatic law
of self-improvement.
