"""Render small Python harness repairs from data. Never run the subject script."""

import ast
import io
from itertools import accumulate
import re
import tokenize


def _words(text):
    return set(re.findall("[a-z0-9]+", text.lower()))


def _note(test, answer):
    words = _words(test)
    keys = sorted(w for w in words if len(w) >= 3 and w not in {
        "and", "not", "none", "true", "false", "for", "the", "self", "return"
    })
    if not keys:
        keys = sorted(words)
    prompt = (
        f"Describe what failed if {test} is false. Use 12-100 printable ASCII "
        "characters, no surrounding spaces and at least three distinct words."
    )
    if keys:
        prompt += " Include a word from: " + ", ".join(keys) + "."
    if answer is not None and not (
        12 <= len(answer) <= 100 and answer.isascii() and answer.isprintable()
        and answer == answer.strip() and len(_words(answer)) >= 3
        and (not keys or _words(answer).intersection(keys))
    ):
        raise ValueError("expected a short diagnostic specific to this assertion")
    return prompt


def _timeout(call):
    if not isinstance(call, ast.Call) or not isinstance(call.func, ast.Attribute):
        return None
    target = call.func
    if not (isinstance(target.value, ast.Name) and target.value.id == "subprocess"
            and target.attr in {"run", "check_output"}):
        return None
    if any(k.arg == "timeout" for k in call.keywords):
        return None
    if any(k.arg is None for k in call.keywords):
        raise ValueError("cannot infer timeout from **kwargs")
    args = call.args or [k.value for k in call.keywords if k.arg == "args"]
    if not args or isinstance(args[0], ast.Starred):
        raise ValueError("expected a direct subprocess command")
    cmd = args[0]
    if isinstance(cmd, (ast.List, ast.Tuple)) and cmd.elts:
        cmd = cmd.elts[0]
    git = isinstance(cmd, ast.Constant) and isinstance(cmd.value, str) and (
        cmd.value.rsplit("/", 1)[-1] == "git"
    )
    return (5, 60) if git else (60, 300)


class _Guards(ast.NodeTransformer):
    def visit_Assert(self, node):
        error = ast.Call(ast.Name("AssertionError", ast.Load()), [node.msg], [])
        return ast.If(ast.UnaryOp(ast.Not(), node.test), [ast.Raise(error, None)], [])


def _repair(source, answers):
    # AST columns count UTF-8 bytes. Replace only approved spans, retaining
    # line endings, comments and all unrelated formatting in the input.
    if tokenize.detect_encoding(io.BytesIO(source).readline)[0] != "utf-8":
        raise ValueError("expected UTF-8 without a byte order mark")
    text = source.decode("utf-8")
    tree = ast.parse(text)
    lines = source.split(b"\n")
    starts = list(accumulate((len(line) + 1 for line in lines), initial=0))
    prompts, edits = [], []

    def ask(prompt):
        i = len(prompts)
        if i >= 15:
            raise ValueError("too many answers")
        prompts.append(prompt)
        if answers is None:
            return None
        if i >= len(answers):
            raise ValueError("missing answer")
        return answers[i]

    def end(n):
        return starts[n.end_lineno - 1] + n.end_col_offset

    def segment(n):
        return source[starts[n.lineno - 1] + n.col_offset:end(n)].decode("utf-8")

    nodes = [n for n in ast.walk(tree) if isinstance(n, (ast.Assert, ast.Call))]
    if any(isinstance(n, ast.Assert) for n in nodes) and any(
        (isinstance(n, ast.Name) and isinstance(n.ctx, ast.Store)
         and n.id == "AssertionError")
        or getattr(n, "arg", None) == "AssertionError"
        or getattr(n, "name", None) == "AssertionError"
        or getattr(n, "asname", None) == "AssertionError"
        for n in ast.walk(tree)
    ):
        raise ValueError("AssertionError may be shadowed")
    for node in sorted(nodes, key=lambda n: (n.lineno, n.col_offset)):
        start = starts[node.lineno - 1] + node.col_offset
        if isinstance(node, ast.Assert):
            line = lines[node.lineno - 1]
            indent = line[:node.col_offset]
            tail = line[node.end_col_offset:].strip()
            if (node.end_lineno != node.lineno or indent.strip(b" \t")
                    or (tail and not tail.startswith(b"#"))):
                raise ValueError("expected a standalone single-line assertion")
            test = segment(node.test)
            if node.msg is None:
                note = ask(_note(test, None))
                if note is not None:
                    _note(test, note)
                node.msg = ast.Constant(note or "diagnostic")
                message = repr(node.msg.value)
            else:
                message = segment(node.msg)
            nl = b"\r\n" if line.endswith(b"\r") else b"\n"
            step = b"\t" if b"\t" in indent else b"    "
            patch = (f"if not ({test}):".encode() + nl + indent + step
                     + f"raise AssertionError({message})".encode())
            edits.append((start, end(node), patch))
        elif bounds := _timeout(node):
            low, high = bounds
            call = " ".join(segment(node).split())
            reply = ask(f"Choose a timeout in seconds for {call}. "
                        f"Use a decimal integer {low}-{high} without leading zeros.")
            if reply is not None and not (
                re.fullmatch("[1-9][0-9]{0,2}", reply) and low <= int(reply) <= high
            ):
                raise ValueError("timeout outside approved range")
            seconds = int(reply) if reply is not None else low
            # Insert before any trailing comma and end-of-line comment.
            pos = max(end(n) for n in [*node.args, *node.keywords])
            edits.append((pos, pos, f", timeout={seconds}".encode()))
            node.keywords.append(ast.keyword("timeout", ast.Constant(seconds)))

    if answers is not None and len(answers) != len(prompts):
        raise ValueError("extra answer")
    result = source
    limit = len(source)
    for start, stop, patch in sorted(edits, reverse=True):
        if stop > limit:
            raise ValueError("overlapping repairs")
        result = result[:start] + patch + result[stop:]
        limit = start
    if ast.dump(ast.parse(result.decode("utf-8"))) != ast.dump(_Guards().visit(tree)):
        raise ValueError("repair would change unrelated syntax")
    return prompts, result


def analyze(source: bytes) -> list[str]:
    return _checked(source, None)[0]


def render(source: bytes, answers: list[str]) -> bytes:
    if not isinstance(answers, list) or not all(type(x) is str for x in answers):
        raise ValueError("expected a list of strings")
    return _checked(source, answers)[1]


def _checked(source, answers):
    if not isinstance(source, bytes):
        raise ValueError("expected UTF-8 source bytes")
    try:
        return _repair(source, answers)
    except (SyntaxError, RecursionError, OverflowError) as exc:
        raise ValueError("unsupported Python syntax") from exc
