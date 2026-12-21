"""Boundary cases for reconciling old subscription counters against terminal jobs."""
FAMILY = "subscription-returns"

_RULES = (
    "Propose [B,G,D,P,X,Y] with six integers from 1 through 25. B is a frozen "
    "upper bound on old charges. G is lifetime spend in groups attached to the window. "
    "D is lifetime spend elsewhere. P (at most D) is proven unrelated spend within D. "
    "B <= G+D. Compute H = min(B, G+D-P). The smaller of two fresh readings X and Y "
    "funds max(0,min(X,Y)-H) calls. "
)
TARGETS = {
    "first-unit": _RULES + (
        "Find H < B, D > P and X = Y+1 <= B so exactly one call is restored. "
        "One fewer proven unit must restore zero."
    ),
    "stale-ceiling": _RULES + (
        "Require G < B < G+D-P, P < B and X = Y = B. Nothing is restored. "
        "Subtracting P from the frozen bound instead would wrongly restore at least two."
    ),
    "unproven": _RULES + (
        "Require G+D-P < B, D-P >= 2 and X = H, Y = H+2. "
        "No calls are restored. Ignoring unknown spend would wrongly restore two or more."
    ),
    "second-poll": _RULES + (
        "Require D = P, G >= 2 and Y = X+2 <= B. Restore exactly three calls. "
        "Using the later reading alone would restore five. Charging the three calls "
        "must leave zero on replay with the same readings."
    ),
}


def evaluate(case):
    if type(case) is not list or len(case) != 6 or any(
        type(n) is not int or not 1 <= n <= 25 for n in case
    ):
        return set()
    bound, attached, other, proven, first, second = case
    total = attached + other
    if proven > other or bound > total:
        return set()
    residual = total - proven
    held = min(bound, residual)
    low = min(first, second)
    restored = max(0, low - held)
    if (held < bound and other > proven and first == second + 1 <= bound
            and restored == 1 and low <= min(bound, residual + 1)):
        return {"first-unit"}
    if (attached < bound < residual and proven < bound and first == second == bound
            and not restored and low - (bound - proven) >= 2):
        return {"stale-ceiling"}
    if (residual < bound and other - proven >= 2 and first == held and second == held + 2
            and not restored and low - attached >= 2):
        return {"unproven"}
    if (other == proven and attached >= 2 and second == first + 2 <= bound
            and restored == 3 and second - held == 5 and low == held + restored):
        return {"second-poll"}
    return set()
