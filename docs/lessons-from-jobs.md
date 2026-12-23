# What we learned from 2,400 jobs

In one factory, the strongest model was the quickest first writer and had the
highest first-try pass rate. Who judged a change mattered more than who wrote it.

These numbers come from 1,279 improvement jobs and 1,138 judging jobs over 20
hours on Spool alone. All 2,630 calls used one agent with one answer in text.
This does not tell us how large jobs, plans or teams of agents do.

## Who wrote the change

The table covers the 1,052 improvement jobs since Opus joined. Brackets show
95% ranges.

| First writer | Python, first try | Rust, first try | Rust, in the end | Median call, Python / Rust |
| --- | --- | --- | --- | --- |
| Opus | 236 of 238 = 99% [97 to 100] | 447 of 498 = 90% [87 to 92] | 95% [93 to 97] | 23 / 36 s |
| A small Gemini | 49 of 50 = 98% [90 to 100] | 74 of 109 = 68% [59 to 76] | 79% [70 to 86] | 39 / 51 s |
| Grok | 18 of 20 = 90% [70 to 97] | 27 of 44 = 61% [47 to 74] | 84% [71 to 92] | about 9 min |
| Devin, max | 15 of 22 = 68% [47 to 84] | 26 of 45 = 58% [43 to 71] | 73% [59 to 84] | about 11 min |

The other writers took jobs mostly while Opus was busy. That makes this a
comparison of what happened in the factory, not a trial that drew lots.
The language told the writers apart. The size of a job did not predict whether
it would pass or how long it would take.

The calls themselves took 4% of the time from asking to landing, which had a
median of 801 seconds. Racing two writers was only a calculation, not a run:
100 seconds instead of 117 for a Rust change, for nearly twice the calls.

## Who judged the change

Of 179 changes that Opus did not write, Opus accepted 94 (53% [45 to 60]), while
the other judges accepted 159 (89% [83 to 93]).

Within four hours a later repair touched a line of 41 of 446 landed changes
(9% [7 to 12]). It touched 4% [2 to 9] of those with one to three added lines and
22% [11 to 39] of those with at least 21. That counts later repairs, not every
fault that might have slipped through.

## Why proof failed

The next night, 18 of 27 changes that had ended without a result after a failed
test were tried again with the test output kept. Twelve had a fault, and four
of those did not compile. Of the six with no fault found, three passed on the
next run. In the other three, the new test never ran: unrelated unit tests
failed on a busy computer, twice on a short time limit and once because a lock
was still held.

A later count of 400 changes found that 64 got a second try after a failed
check. The small Gemini repaired 29 of its own 51. No stronger model had room
in those hours. Only four of the 64 second tries went to a different worker,
so these runs do not say whether changing writers helps.

For the counts and the planned trials, see [issue #308](https://github.com/ashlrai/spool/issues/308).
