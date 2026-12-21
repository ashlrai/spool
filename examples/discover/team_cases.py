"""Boundary witnesses for an all-in queue with a weighted review team."""

FAMILY = "team-placement"

_RULES = (
    "Supply [r1,r2,w,slots,account,grant,repeat] as integers. Reader r1 and writer w "
    "cost 1..6 each. Reader r2 is 0 if absent, otherwise r1 < r2 <= 6. Slots are 1..3. "
    "Account and grant are 1..20 units each. Job one costs 1 on A or B. Only A draws "
    "that unit from the grant. Job two requires the whole team. Its readers run together "
    "then its writer reuses a slot. Each team member pays its cost from both account "
    "and grant. Repeat 1 lists that same grant again on the writer, still charged once. "
    "Repeat 0 lists it only on the account. Prefer A with team, then B with team, "
    "then A alone. "
)

TARGETS = {
    "writer-reuse": _RULES + (
        "Use one reader cheaper than the writer, repeat 0 and one spare account unit. "
        "Require B with team. Counting the writer as concurrent must instead give "
        "A alone. One extra grant unit must give A with team."
    ),
    "parallel-slots": _RULES + (
        "Use two readers, repeat 0 and exactly enough account units. Require A alone. "
        "One extra slot must give B with team, as would incorrectly running the "
        "readers one at a time."
    ),
    "weighted-grant": _RULES + (
        "Use two readers with r1 < w < r2, three slots, repeat 0 and one spare "
        "account unit. Require B with team. Charging each reader just one grant unit "
        "must wrongly give A with team. One extra grant unit must also give A with team."
    ),
    "inherited-scope": _RULES + (
        "Use two readers, three slots, repeat 1 and exactly enough account units. "
        "Require A with team. Charging the writer twice against the grant must "
        "wrongly give B with team. One fewer grant unit must also give B with team."
    ),
    "account-short": _RULES + (
        "Use two readers, a writer costlier than either, two slots and repeat 0. "
        "Require A alone. One extra account unit must give B with team, as would "
        "incorrectly omitting the writer from the account debit."
    ),
}


# A writer reuses a slot but still consumes its own account and grant units.
RETRY = {
    "writer-reuse": "Set r2 to 0. The reader and writer fit in one slot. "
                    "Count both costs in the grant even though they run in sequence.",
    "parallel-slots": "Use two distinct positive reader costs with only one slot. "
                      "The writer shares a slot later. Allow enough funds for all three.",
    "account-short": "First compute r1 + r2 + w. The account alone must be short "
                     "by exactly one. The team can use the entire grant when B runs.",
}


def evaluate(case):
    """Accept only cases that change both a flawed rule and a one-step control."""
    if type(case) is not list or len(case) != 7 or any(type(n) is not int for n in case):
        return set()
    r1, r2, w, slots, account, grant, repeat = case
    if not (
        1 <= r1 <= 6 and (r2 == 0 or r1 < r2 <= 6) and 1 <= w <= 6
        and 1 <= slots <= 3 and 1 <= account <= 20 and 1 <= grant <= 20
        and repeat in (0, 1)
    ):
        return set()

    readers = 2 if r2 else 1
    total = r1 + r2 + w

    def choose(*, concurrent=readers, debit=total, shared=total,
               places=slots, balance=account, allowance=grant):
        # Exhaust the two possibilities in preference order. No clock,
        # command, policy or scheduler data is supplied by the worker.
        for writer, cost in (("A+team", 1), ("B+team", 0)):
            if concurrent <= places and debit <= balance and shared + cost <= allowance:
                return writer
        return "A"

    result = choose()
    if repeat:
        if (r2 and slots == 3 and account == total and result == "A+team"
                and choose(shared=total + w) == choose(allowance=grant - 1) == "B+team"):
            return {"inherited-scope"}
    elif result == "B+team" and account == total + 1 and choose(allowance=grant + 1) == "A+team":
        if not r2 and r1 < w and choose(concurrent=readers + 1) == "A":
            return {"writer-reuse"}
        if r1 < w < r2 and slots == 3 and choose(shared=readers + w) == "A+team":
            return {"weighted-grant"}
    elif r2 and result == "A":
        if (account == total
                and choose(concurrent=1) == choose(places=slots + 1) == "B+team"):
            return {"parallel-slots"}
        if (slots == 2 and w > r2
                and choose(debit=total - w) == choose(balance=account + 1) == "B+team"):
            return {"account-short"}
    return set()
