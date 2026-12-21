"""Offline syntax heuristics for the demo. Only the verifier runs candidate code."""

import ast
import json
import re
import sys


def call(node, name):
    return (isinstance(node, ast.Call) and isinstance(node.func, ast.Name)
            and node.func.id == name)


def propose(mode, source, goal):
    """Find one likely operator error, preserving the original formatting."""
    tree = ast.parse(source)
    goal = goal.casefold()
    at_most = re.search(r"\bat\s+most\b", goal) is not None
    words = set(re.findall(r"\w+", goal))
    lines = source.encode().splitlines()

    def patch(node, old, new, reason):
        # Python AST columns count UTF-8 bytes. Operators have no location of
        # their own, so look immediately after the expression on their left.
        if isinstance(node, (ast.Compare, ast.BinOp)):
            left = node.left
            row = left.end_lineno
            tail = lines[row - 1][left.end_col_offset:]
            col = len(lines[row - 1]) - len(tail.lstrip(b" \t\f)"))
        else:
            row, col = node.lineno, node.col_offset
        return dict(row=row, col=col, old=old, new=new, reason=reason)

    for node in ast.walk(tree):
        if mode in ("quick", "reduction") and call(node, "max") and len(node.args) == 2:
            floor, expr = node.args
            if (isinstance(floor, ast.Constant) and floor.value == 0
                    and isinstance(expr, ast.BinOp) and isinstance(expr.op, ast.Add)
                    and any(word in words for word in ("free", "remaining", "unused"))):
                return patch(expr, "+", "-", "Subtract consumption before clamping.")

        if isinstance(node, ast.Compare) and len(node.ops) == 1 and at_most:
            op = node.ops[0]
            if mode in ("quick", "boundary") and isinstance(op, ast.Lt) and call(node.left, "sum"):
                return patch(node, "<", "<=", "An exact total still fits.")
            if mode == "boundary" and isinstance(op, ast.GtE) and isinstance(node.left, ast.BinOp):
                return patch(node, ">=", ">", "Reject only a total above the bound.")

        if mode == "boundary" and isinstance(node, ast.While) and at_most:
            for guard in ast.walk(node.test):
                if (isinstance(guard, ast.Compare) and len(guard.ops) == 1
                        and isinstance(guard.ops[0], ast.LtE) and isinstance(guard.left, ast.Name)
                        and any(isinstance(stmt, ast.AugAssign) and isinstance(stmt.op, ast.Add)
                                and isinstance(stmt.target, ast.Name) and stmt.target.id == guard.left.id
                                for stmt in node.body)):
                    return patch(guard, "<=", "<", "The loop increments before the next check.")

        if mode == "boundary" and call(node, "range") and len(node.args) == 3:
            _, stop, step = node.args
            if (isinstance(stop, ast.Constant) and stop.value == 1
                    and ast.unparse(step) == "-1" and "nonempty" in words):
                return patch(stop, "1", "0", "A descending range excludes its stop.")

        if (mode == "reduction" and call(node, "min") and node.args
                and isinstance(node.args[0], ast.GeneratorExp)
                and "all" in words and "before" in words):
            return patch(node.func, "min", "max", "Wait for the last prerequisite.")
    return {}


def apply(source, briefs):
    """Apply a single compatible suggestion, never a program supplied in a brief."""
    allowed = {"+": "-", "<": "<=", ">=": ">", "<=": "<", "1": "0", "min": "max"}
    lines = source.encode().splitlines(keepends=True)
    for brief in briefs:
        try:
            p = json.loads(brief)
            row, col, old, new = p["row"], p["col"], p["old"], p["new"]
            if (type(row) is not int or type(col) is not int or not 1 <= row <= len(lines)
                    or col < 0 or old not in allowed or new != allowed[old]):
                continue
            line = lines[row - 1]
            if not line.startswith(old.encode(), col):
                continue
            edited = line[:col] + new.encode() + line[col + len(old):]
            result = b"".join(lines[:row - 1] + [edited] + lines[row:]).decode()
            ast.parse(result)
            return result, f"Changed {old} to {new} on line {row}."
        except (KeyError, TypeError, ValueError, SyntaxError):
            continue
    return source, "No matching proposal."


def main():
    mode = sys.argv[1]
    roles = {"quick": "writer", "boundary": "reader", "reduction": "reader", "editor": "writer"}
    if sys.argv[2:] == ["--probe"] and mode in roles:
        print(json.dumps(dict(version=1, state="available", evidence="worker_ready",
                              billing_class="local")))
        return 0
    req = json.load(sys.stdin)
    if req["version"] != 1 or req["role"] != roles[mode]:
        return 2
    path = "solution.py"
    source = req["files"][path]
    if mode == "editor":
        briefs = req["briefs"]
    else:
        proposal = propose(mode, source, req["goal"].lower())
        briefs = [json.dumps(proposal, separators=(",", ":"))]
    if req["role"] == "reader":
        reply = {"brief": briefs[0], "edits": {}}
    else:
        if path not in req["writable"]:
            return 2
        result, summary = apply(source, briefs)
        reply = {"brief": summary, "edits": {path: result}}
    print(json.dumps(reply))
    return 0


if __name__ == "__main__":
    sys.exit(main())
