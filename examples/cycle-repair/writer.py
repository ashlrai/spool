"""A scripted faulty first edit and a rule that learns from worked examples."""

import json
import re
import sys

PATH = "src/lab.rs"
FAILURE = '        if record.status == "failed" {\n'


def repair(request):
    source = request["files"][PATH]
    feedback = json.loads(request["feedback"]) if request["feedback"] else {}
    # Deliberately invert the two outcomes on the first attempt. This lets
    # the example test the real retry path without an inference service.
    proposal = source.replace(
        FAILURE,
        '        if record.status == "verified" {\n'
        '            status = "already_passing";\n'
        "        }\n" + FAILURE,
        1,
    )
    if feedback.get("stage") == "retry":
        proposal = feedback.get("previous_edits", {}).get(PATH, proposal)
        # Infer each assignment separately. Withholding either example
        # leaves the corresponding incorrect outcome in place.
        for hint in feedback["hints"]:
            case = re.fullmatch(r"For \[(\w+)(?:, \w+)*\] the cycle must report (\w+)\.", hint)
            if not case:
                continue
            first, expected = case.groups()
            if first == "already_passing":
                prefix = "    let mut status = "
            elif first == "verified":
                prefix = '        if record.status == "verified" {\n            status = '
            else:
                continue
            proposal = re.sub(
                re.escape(prefix) + r'"\w+";', f'{prefix}"{expected}";', proposal, count=1
            )
    return {"brief": "Propose a cycle status update.", "edits": {PATH: proposal}}


if __name__ == "__main__":
    if sys.argv[1:] == ["--probe"]:
        print(json.dumps({"version": 1, "state": "available", "evidence": "worker_ready"}))
    else:
        print(json.dumps(repair(json.load(sys.stdin))))
