"""Whether Spool still understands an agent that updated itself.

The installed tool does one made-up job, started by its worker as always. But its home
folder is empty, and a stand-in on this computer answers in place of its provider. So it
needs no account, asks no model and costs nothing. On a Mac it can reach nothing else.

The engine sets COMMANDS before this text: the command of each worker, by its name.
Antigravity and Devin take no other address, so they are not among them.
"""
from concurrent.futures import ThreadPoolExecutor
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import subprocess
import sys
import tempfile
from threading import Thread

PROGRAMS = {"claude": "claude", "glm": "claude", "codex": "codex", "grok": "grok"}
# What only counts in a project, and the number of words that belong to it.
OWN = {"--project": 2, "--at": 2, "--setup": 2, "--setup-timeout": 2, "--carry": 2, "--shell": 1, "--no-subagents": 1, "--timeout": 2}
MARK = "Two jobs wait."
BEFORE, AFTER = "Nobody knows.", MARK + '\nNothing "is" stuck 🙂.'
WHOLE = {"edits": {"answer.txt": AFTER}}
EXACT = {"replacements": [{"file": "answer.txt", "before": BEFORE, "after": AFTER}]}
# Why a worker stops that has nothing to do with the form of an answer.
OTHER = ("deadline", "setup", "reply_size", "no_answer", "signed_out")


def parts(answer):
    return [answer[at:at + 12] for at in range(0, len(answer), 12)]


def messages(model, answer):
    usage = dict(input_tokens=10, cache_creation_input_tokens=0, cache_read_input_tokens=0, output_tokens=1)
    begun = dict(id="msg_1", type="message", role="assistant", model=model, content=[],
                 stop_reason=None, stop_sequence=None, usage=usage)
    yield dict(type="message_start", message=begun)
    yield dict(type="content_block_start", index=0, content_block=dict(type="thinking", thinking="", signature=""))
    yield dict(type="content_block_delta", index=0, delta=dict(type="signature_delta", signature="abc"))
    yield dict(type="content_block_stop", index=0)
    yield dict(type="content_block_start", index=1, content_block=dict(type="text", text=""))
    for part in parts(answer):
        yield dict(type="content_block_delta", index=1, delta=dict(type="text_delta", text=part))
    yield dict(type="content_block_stop", index=1)
    yield dict(type="message_delta", delta=dict(stop_reason="end_turn", stop_sequence=None), usage=dict(usage, output_tokens=80))
    yield dict(type="message_stop")


def responses(model, answer):
    item = dict(type="message", id="msg_1", role="assistant", status="completed",
                content=[dict(type="output_text", text=answer, annotations=[])])
    whole = dict(id="resp_1", object="response", created_at=0, model=model, status="in_progress", output=[])
    usage = dict(input_tokens=10, input_tokens_details=dict(cached_tokens=0), output_tokens=80,
                 output_tokens_details=dict(reasoning_tokens=0), total_tokens=90)
    yield dict(type="response.created", response=whole)
    yield dict(type="response.output_item.added", output_index=0, item=dict(item, status="in_progress", content=[]))
    for part in parts(answer):
        yield dict(type="response.output_text.delta", item_id="msg_1", output_index=0, content_index=0, delta=part)
    yield dict(type="response.output_item.done", output_index=0, item=item)
    yield dict(type="response.completed", response=dict(whole, status="completed", output=[item], usage=usage))


def completions(model, answer):
    chunk = dict(id="chat_1", object="chat.completion.chunk", created=0, model=model)
    for part in parts(answer):
        yield dict(chunk, choices=[dict(index=0, delta=dict(role="assistant", content=part), finish_reason=None)])
    yield dict(chunk, choices=[dict(index=0, delta={}, finish_reason="stop")])
    yield dict(chunk, choices=[], usage=dict(prompt_tokens=10, completion_tokens=80, total_tokens=90))
    yield "[DONE]"


PATHS = {"/v1/messages": messages, "/v1/responses": responses, "/v1/chat/completions": completions}


class StandIn(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        text = self.rfile.read(int(self.headers["content-length"])).decode()
        events = PATHS.get(self.path.split("?")[0])
        if not events:
            return self.send_error(404)
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.end_headers()
        # A worker with --replace asks for exact replacements.
        answer = dict(EXACT if "replacements" in text else WHOLE, brief="Answered")
        for event in events(json.loads(text).get("model"), json.dumps(answer, ensure_ascii=False)):
            kind = f"event: {event['type']}\n" if "type" in event else ""
            text = event if isinstance(event, str) else json.dumps(event)
            self.wfile.write(f"{kind}data: {text}\n\n".encode())


def pointed(program, home, url, model):
    """The words before and after the program that lead it to the stand-in."""
    if program == "claude":
        return ["/usr/bin/env", f"ANTHROPIC_BASE_URL={url}", "ANTHROPIC_API_KEY=not-a-key",
                f"CLAUDE_CONFIG_DIR={home}/config", "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1"], []
    if program == "codex":
        place = f'model_providers.rehearsal={{name="Rehearsal",base_url="{url}/v1",wire_api="responses"}}'
        return [], ["-c", 'model_provider="rehearsal"', "-c", place]
    settings = home / ".grok/config.toml"
    settings.parent.mkdir()
    # Text in JSON is also text in TOML.
    name, base = json.dumps(model or "rehearsal"), json.dumps(url + "/v1")
    settings.write_text(f"[models]\ndefault = {name}\n[model.{name}]\nmodel = {name}\nname = {name}\n"
                        f'base_url = {base}\napi_key = "not-a-key"\ncontext_window = 200000\n', encoding="utf-8")
    return [], []


def job(command):
    """The worker's own words, without those that need a project of its owner."""
    at = next(at for at, word in enumerate(command) if word.rsplit("/", 1)[-1].startswith("worker")) + 1
    # On another computer its place is told from the home folder there.
    words, rest = [*command[:at - 1], os.path.abspath(command[at - 1]), command[at]], command[at + 1:]
    while rest:
        count = OWN.get(rest[0], 0)
        words += [] if count else rest[:1]
        rest = rest[count or 1:]
    return command[at], [*words, "--timeout", "60"]


def kept():
    """The last version of Claude Code before this one, if its installer still has it."""
    now = os.path.realpath(shutil.which("claude") or "")
    found = [path for path in (Path.home() / ".local/share/claude/versions").glob("*.*.*")
             if re.fullmatch(r"\d+\.\d+\.\d+", path.name) and os.path.realpath(path) != now and os.access(path, os.X_OK)]
    return max(found, key=lambda path: [int(part) for part in path.name.split(".")], default=None)


def rehearse(command, port, old=None):
    """`misread` only if the tool ended well and wrote the whole answer, but the worker
    could not read it. When anything else goes wrong this says nothing about the two."""
    tool, words = job(command)
    program = PROGRAMS[tool]
    real = str(old or shutil.which(program) or "")
    if not real or os.name == "nt":  # The wrapper below is a script of a shell.
        return {"state": "unknown"}
    home = Path(tempfile.mkdtemp(prefix="rehearse-")).resolve()
    try:
        before, after = pointed(program, home, f"http://127.0.0.1:{port}", dict(zip(words, words[1:])).get("--model"))
        if sys.platform == "darwin":
            rule = '(version 1) (allow default) (deny file-write* (subpath (param "HOME"))) (deny network*)' \
                   f' (allow network-outbound (remote ip "localhost:{port}"))'
            before = ["/usr/bin/sandbox-exec", "-D", "HOME=" + os.path.realpath(Path.home()), "-p", rule, *before]
        # The worker looks here first, on this computer and over SSH.
        wrapper = home / ".local/bin" / program
        if old:  # One that does not know these words says so, and then nothing changes.
            wrapper = home / ".local/share/claude/versions" / old.name
            words += ["--release", old.name, "--timeout", "20"]
        wrapper.parent.mkdir(parents=True)
        wrapper.write_text(f'#!/bin/sh\n{shlex.join([*before, real, *after])} "$@" > {home}/lines\n'
                           f"code=$?; echo $code > {home}/code; cat {home}/lines; exit $code\n", encoding="utf-8")
        wrapper.chmod(0o700)
        request = dict(version=1, role="writer", goal="Answer", files={"answer.txt": BEFORE}, briefs=[],
                       writable=["answer.txt"], feedback="")
        env = {"HOME": str(home), "PATH": f"{wrapper.parent}:{os.environ['PATH']}", "TMPDIR": str(home),
               "ZAI_CODING_PLAN_KEY": "not-a-key"}
        done = subprocess.run(words, input=json.dumps(request).encode(), stdout=subprocess.PIPE,
                              stderr=subprocess.DEVNULL, env=env, cwd=home, timeout=30 if old else 80, check=False)
        said = json.loads(done.stdout)
        if done.returncode == 0 and said["edits"] == WHOLE["edits"]:
            return {"state": "understood"}
        stage, lines = said.get("stage", OTHER[0]), (home / "lines").read_text(encoding="utf-8")
        if (home / "code").read_text().strip() != "0" or MARK not in lines or stage in OTHER:
            return {"state": "unknown"}
        rows = [line for line in lines.split("\n") if line][:40]
        kinds = [[row.get("type"), row.get("subtype")] for row in map(json.loads, rows)]
        last = None if old or program != "claude" else kept()
        fits = last.name if last and rehearse(command, port, last)["state"] == "understood" else None
        return {"state": "misread", "stage": stage, "fits": fits,
                "kinds": ["/".join(filter(None, kind)) for kind in kinds],
                "lines": [row.replace(str(home), "ROOM").replace(str(Path.home()), "HOME")[:200] for row in rows]}
    except (OSError, ValueError, KeyError, TypeError, AttributeError, subprocess.SubprocessError):
        return {"state": "unknown"}
    finally:
        shutil.rmtree(home, ignore_errors=True)


def main(commands):
    server = ThreadingHTTPServer(("127.0.0.1", 0), StandIn)
    server.daemon_threads = True
    Thread(target=server.serve_forever, daemon=True).start()
    with ThreadPoolExecutor(4) as pool:
        results = pool.map(lambda command: rehearse(command, server.server_address[1]), commands.values())
        return {"version": 1, "workers": dict(zip(commands, results))}


if __name__ == "__main__":
    print(json.dumps(main(COMMANDS), ensure_ascii=False))  # noqa: F821
