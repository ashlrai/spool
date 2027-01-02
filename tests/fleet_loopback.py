# /// script
# requires-python = ">=3.10"
# dependencies = ["asyncssh>=2.17,<3"]
# ///
"""After cargo build, run `uv run --script tests/fleet_loopback.py`.

Both readers and the default writer use synthetic loopback responses. Passing
--writer-model ID --writer-port PORT forwards only the public starter mission
to a local OpenAI-compatible server. Use a server you trust to stay offline.
"""

import argparse
import asyncio
from contextlib import AsyncExitStack
import hashlib
import http.client
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import shlex
import shutil
import sys
from tempfile import TemporaryDirectory
import threading

import asyncssh

ROOT = Path(__file__).resolve().parents[1]
SPOOL = Path(os.environ.get("SPOOL_BIN", ROOT / "target/debug/spool")).resolve(strict=True)
SOURCE = "def free_slots(total, busy):\n    return max(0, total + busy)\n"
FIXED = SOURCE.replace("total + busy", "total - busy")
FINDINGS = {
    "left": "Busy slots consume capacity. Subtract busy from total.",
    "right": "Keep max(0, ...) to prevent negative free slots.",
}


def require(ok, message):
    if not ok:
        raise RuntimeError(message)


class Fleet:
    def __init__(self, writer_port):
        self.writer_port = writer_port
        self.goal = None
        self.missing = {"right"}
        self.overlap = threading.Barrier(2, timeout=8)
        self.probes = []
        self.gets = []
        self.dispatches = []
        self.posts = []
        self.errors = []

    def forward(self, method, path, body):
        # Forward only validated requests, without inherited headers or redirects.
        conn = http.client.HTTPConnection("127.0.0.1", self.writer_port, timeout=85 if body else 2)
        try:
            headers = {"Content-Type": "application/json"} if body else {}
            conn.request(method, path, body, headers)
            reply = conn.getresponse()
            data = reply.read(2 * 1024 * 1024 + 1)
            require(reply.status == 200 and len(data) <= 2 * 1024 * 1024, "writer HTTP error")
            return json.loads(data)
        finally:
            conn.close()

    def endpoint(self, stack, host, model):
        fleet = self

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *_):
                pass

            def respond(self):
                size = int(self.headers.get("Content-Length", 0))
                require(not self.headers.get("Transfer-Encoding"), "unexpected transfer encoding")
                require(not self.headers.get("Authorization"), "unexpected authorization")
                if self.command == "GET":
                    require(self.path == "/v1/models" and not size, "unexpected probe payload")
                    fleet.gets.append(host)
                    if host == "local" and fleet.writer_port:
                        return fleet.forward("GET", self.path, None)
                    return {"data": [] if host in fleet.missing else [{"id": model}]}

                require(self.path == "/v1/chat/completions" and 0 < size <= 32768, "invalid POST")
                require(host not in fleet.posts, "unexpected repeat completion")
                fleet.posts.append(host)
                body = self.rfile.read(size)
                payload = json.loads(body)
                require(payload["model"] == model, "wrong endpoint or model")
                system, user = payload["messages"]
                require(system["role"] == "system" and user["role"] == "user", "bad messages")
                task = json.loads(user["content"])
                require(task["files"] == {"slots.py": SOURCE}, "unexpected input files")
                require(task["goal"] == fleet.goal and task["feedback"] == "", "unexpected prompt")
                if host in FINDINGS:
                    require(
                        task["role"] == "reader" and not task["writable"] and not task["briefs"],
                        "unexpected reader task",
                    )
                    # Neither request can complete unless both are in flight.
                    fleet.overlap.wait()
                    answer = {"brief": FINDINGS[host], "edits": {}}
                else:
                    require(
                        task["role"] == "writer" and task["writable"] == ["slots.py"], "bad role"
                    )
                    require(task["briefs"] == list(FINDINGS.values()), "incomplete reader handoff")
                    if fleet.writer_port:
                        return fleet.forward("POST", self.path, body)
                    answer = {"brief": "Subtract occupied slots.", "edits": {"slots.py": FIXED}}
                message = {"content": json.dumps(answer)}
                return {"choices": [{"finish_reason": "stop", "message": message}]}

            def do_GET(self):
                try:
                    data = json.dumps(self.respond()).encode()
                except Exception as error:
                    fleet.errors.append(f"{host} HTTP: {error}")
                    self.send_error(500)
                    return
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)

            do_POST = do_GET

        server = stack.enter_context(ThreadingHTTPServer(("127.0.0.1", 0), Handler))
        thread = threading.Thread(target=server.serve_forever, args=(0.05,), daemon=True)
        thread.start()
        stack.callback(server.shutdown)
        return str(server.server_port)

    def peer(self, home, host, port):
        argv = ["-I", "spool-home/worker.py", "local", "--model", host + "-id", "--port", port]
        folders = 'env "PATH=$HOME/.local/bin:/opt/homebrew/bin:/usr/local/bin:$PATH"'
        expected = " ".join([folders, "python3", *argv])

        async def run(process):
            try:
                # Treat incoming command text only as an equality check.
                probe = process.command == expected + " --probe"
                require(probe or process.command == expected, "unexpected SSH command")
                raw = await asyncio.wait_for(process.stdin.read(), timeout=5)
                if probe:
                    require(not raw, "SSH probe received source")
                    self.probes.append(host)
                else:
                    self.dispatches.append(host)
                    require(json.loads(raw)["role"] == "reader", "unexpected SSH writer")
                proc = await asyncio.create_subprocess_exec(
                    sys.executable,
                    *argv,
                    *(["--probe"] if probe else []),
                    cwd=home,
                    env={"HOME": str(home)},
                    stdin=asyncio.subprocess.PIPE,
                    stdout=asyncio.subprocess.PIPE,
                )
                reply, _ = await proc.communicate(raw)
                process.stdout.write(reply)
                process.exit(proc.returncode)
            except Exception as error:
                self.errors.append(f"{host} SSH: {error}")
                process.exit(2)

        return run


async def ssh(stack, work, fleet, ports):
    client = asyncssh.generate_private_key("ssh-ed25519")
    identity = work / "identity"
    identity.write_bytes(client.export_private_key("openssh"))
    identity.chmod(0o600)

    class Peer(asyncssh.SSHServer):
        def public_key_auth_supported(self):
            return True

        def validate_public_key(self, username, key):
            return username == "spooltest" and key == client.convert_to_public()

    config, known = work / "ssh_config", work / "known_hosts"
    settings, pins = [], []
    for host in FINDINGS:
        home = work / host
        (home / "spool-home").mkdir(parents=True)
        shutil.copyfile(work / "controller/worker.py", home / "spool-home/worker.py")
        key = asyncssh.generate_private_key("ssh-ed25519")
        listener = await asyncssh.listen(
            "127.0.0.1",
            0,
            config=None,
            server_factory=Peer,
            server_host_keys=[key],
            process_factory=fleet.peer(home, host, ports[host]),
            encoding=None,
            allow_pty=False,
            agent_forwarding=False,
            x11_forwarding=False,
        )
        await stack.enter_async_context(listener)
        port = listener.get_port()
        settings.append(f"Host {host}\n  Port {port}\n")
        pins.append(f"[127.0.0.1]:{port} " + key.export_public_key().decode())
    known.write_text("".join(pins))
    config.write_text(
        "".join(settings)
        + f"""Host *
  HostName 127.0.0.1
  User spooltest
  IdentityAgent none
  IdentitiesOnly yes
  IdentityFile "{identity}"
  UserKnownHostsFile "{known}"
  GlobalKnownHostsFile /dev/null
  StrictHostKeyChecking yes
  UpdateHostKeys no
  PreferredAuthentications publickey
  ClearAllForwardings yes
"""
    )
    wrapper = work / "ssh"
    wrapper.write_text(f'#!/bin/sh\nexec /usr/bin/ssh -F {shlex.quote(str(config))} "$@"\n')
    wrapper.chmod(0o700)


async def test(work, options):
    root = work / "controller"
    # The bundled adapter deliberately ignores stdin on a probe. Check for
    # accidental source delivery before starting it on the controller too.
    python = shlex.quote(sys.executable)
    launcher = work / "python3"
    launcher.write_text(f"""#!/bin/sh
for arg do
    if [ "$arg" = "--probe" ]; then
        {python} -I -c 'import sys; sys.exit(bool(sys.stdin.buffer.read(1)))' || exit 2
    fi
done
exec {python} "$@"
""")
    launcher.chmod(0o700)
    fleet = Fleet(options.writer_port)

    async def spool(*args, refuse=False):
        fleet.probes.clear()
        fleet.gets.clear()
        proc = await asyncio.create_subprocess_exec(
            SPOOL,
            *args,
            cwd=work if args[0] == "init" else root,
            env={"HOME": str(work), "PATH": str(work)},
            stdout=asyncio.subprocess.PIPE,
            stderr=asyncio.subprocess.PIPE,
        )
        out, err = await proc.communicate()
        require(not fleet.errors, str(fleet.errors))
        require(proc.returncode == (2 if refuse else 0), f"{args[0]} failed: {err.decode()}")
        if refuse:
            require(b"peer-2" in err and b"model_missing" in err, "unexpected refusal")
            return None
        return json.loads(out)

    def spent():
        path = root / ".spool/capacity.json"
        if not path.exists():
            return {}
        ledger = json.loads(path.read_text())
        require(not ledger["pending"], "unexpected pending dispatch")
        return ledger["spent"]

    async with AsyncExitStack() as stack:
        model = options.writer_model or "local-id"
        ports = {host: fleet.endpoint(stack, host, host + "-id") for host in FINDINGS}
        local = fleet.endpoint(stack, "local", model)
        initialized = await spool(
            "init",
            root,
            "--model",
            model,
            "--port",
            local,
            "--peer",
            f"left@{ports['left']}=left-id",
            "--peer",
            f"right@{ports['right']}=right-id",
        )
        worker = (root / "worker.py").read_bytes()
        require(initialized["worker_sha256"] == hashlib.sha256(worker).hexdigest(), "worker digest")
        require(
            initialized["enabled"] == ["local", "peer-1", "peer-2"], "unexpected enabled routes"
        )
        require(
            not initialized["contacted"] and not fleet.gets and not fleet.posts,
            "init contacted a host",
        )
        require((root / "slots.py").read_text() == SOURCE, "unexpected starter mission")
        fleet.goal = json.loads((root / "mission.json").read_text())["goal"]
        await ssh(stack, work, fleet, ports)

        flags = ("mission.json", "--live", "--allow", "ssh", "--action")
        for operation in ("plan", "run"):
            extra = ("--id", "missing") if operation == "run" else ()
            await spool(operation, *flags, "team", *extra, refuse=True)
            require("right" in fleet.probes and "right" in fleet.gets, "peer never checked")
            require(
                not fleet.posts and not fleet.dispatches and not spent(), "charged or sent work"
            )
        print(json.dumps({"status": "model_missing", "peer": "right", "units": 0, "dispatches": 0}))

        fleet.missing.clear()
        for action, peers in [
            ("peer-1", ["left"]),
            ("peer-2", ["right"]),
            ("team", list(FINDINGS)),
        ]:
            plan = await spool("plan", *flags, action)
            expected = peers + (["local"] if action == "team" else [])
            require(plan["action"] == action and not plan["dispatched"], "incorrect plan")
            require(
                sorted(fleet.probes) == peers and sorted(fleet.gets) == sorted(expected),
                "wrong probes",
            )
            require(
                not fleet.posts and not fleet.dispatches and not spent(), "plan consumed capacity"
            )

        result = await spool("run", *flags, "team", "--id", "trio")
        require(result["action"] == "team" and result["status"] == "verified", "repair failed")
        require(sorted(fleet.dispatches) == list(FINDINGS), "missing SSH reader")
        require(
            set(fleet.probes) == set(FINDINGS) and set(fleet.gets) == {*FINDINGS, "local"},
            "run omitted a live probe",
        )
        require(
            sorted(fleet.posts[:2]) == list(FINDINGS) and fleet.posts[2:] == ["local"],
            "dispatch order",
        )
        require(
            result["units"] == 3 and spent() == {"here": 1, "peer-1": 1, "peer-2": 1},
            "wrong charges",
        )
        candidate = (Path(result["candidate"]) / "slots.py").read_text()
        require(candidate in (FIXED, FIXED.rstrip("\n")), "incorrect edit")
        require((root / "slots.py").read_text() == SOURCE, "changed original")
        print(
            json.dumps(
                {
                    "status": "verified",
                    "ssh_readers": list(FINDINGS),
                    "overlap": True,
                    "writer": "loopback-model" if options.writer_port else "fixture",
                    "units": 3,
                    "candidate_sha256": result["candidate_sha256"],
                }
            )
        )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--writer-model")
    parser.add_argument("--writer-port", type=int)
    args = parser.parse_args()
    if (args.writer_model is None) != (args.writer_port is None) or (
        args.writer_port is not None
        and (not 1 <= args.writer_port <= 65535 or not args.writer_model)
    ):
        parser.error("provide both --writer-model ID and --writer-port PORT (1-65535)")
    with TemporaryDirectory(prefix="spool-fleet-") as tmp:
        asyncio.run(test(Path(tmp).resolve(), args))
