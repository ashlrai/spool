# /// script
# requires-python = ">=3.10"
# dependencies = ["asyncssh>=2.17,<3"]
# ///
"""Run after cargo build: uv run --no-cache --script tests/ssh_loopback.py."""

import asyncio
from contextlib import AsyncExitStack
import json
import os
from pathlib import Path
import shlex
import sys
from tempfile import TemporaryDirectory

import asyncssh

ROOT = Path(__file__).resolve().parents[1]
SPOOL = Path(os.environ.get("SPOOL_BIN", ROOT / "target/debug/spool")).resolve(strict=True)
BENCH = ROOT / "bench"
PYTHON = [sys.executable, "-I"]
PEERS = ("boundary", "reduction")


async def test(work):
    client = asyncssh.generate_private_key("ssh-ed25519")
    public_key = client.convert_to_public()
    identity = work / "identity"
    identity.write_bytes(client.export_private_key("openssh"))
    identity.chmod(0o600)
    seen = []

    class Peer(asyncssh.SSHServer):
        def public_key_auth_supported(self):
            return True

        def validate_public_key(self, username, key):
            return username == "spooltest" and key == public_key

    def reader(mode):
        async def run(process):
            # Only an exact, fixed command is accepted. Never execute command text.
            if process.command != f"spool-test-reader {mode}":
                process.exit(2)
                return
            raw = await asyncio.wait_for(process.stdin.read(), timeout=5)
            request = json.loads(raw)
            if request["role"] != "reader" or request["writable"]:
                process.exit(2)
                return
            proc = await asyncio.create_subprocess_exec(
                *PYTHON,
                BENCH / "worker.py",
                mode,
                cwd=work,
                env={},
                stdin=asyncio.subprocess.PIPE,
                stdout=asyncio.subprocess.PIPE,
            )
            output, _ = await proc.communicate(raw)
            seen.append((mode, json.loads(output)["brief"] != "{}"))
            process.stdout.write(output)
            process.exit(proc.returncode)

        return run

    config = work / "ssh_config"
    hosts = work / "known_hosts"
    wrapper = work / "ssh"
    wrapper.write_text(f'#!/bin/sh\nexec /usr/bin/ssh -F {shlex.quote(str(config))} "$@"\n')
    wrapper.chmod(0o700)
    settings = []
    pins = []
    async with AsyncExitStack() as stack:
        for mode in PEERS:
            key = asyncssh.generate_private_key("ssh-ed25519")
            listener = await asyncssh.listen(
                "127.0.0.1",
                0,
                config=None,
                server_factory=Peer,
                server_host_keys=[key],
                process_factory=reader(mode),
                encoding=None,
                allow_pty=False,
                agent_forwarding=False,
                x11_forwarding=False,
            )
            await stack.enter_async_context(listener)
            port = listener.get_port()
            settings.append(f"Host {mode}\n  Port {port}\n")
            pins.append(f"[127.0.0.1]:{port} " + key.export_public_key().decode())

        hosts.write_text("".join(pins))
        config.write_text(
            "".join(settings)
            + f"""Host *
  HostName 127.0.0.1
  User spooltest
  IdentityAgent none
  IdentitiesOnly yes
  IdentityFile "{identity}"
  UserKnownHostsFile "{hosts}"
  GlobalKnownHostsFile /dev/null
  StrictHostKeyChecking yes
  UpdateHostKeys no
  PreferredAuthentications publickey
  ClearAllForwardings yes
"""
        )

        # Spool sees only this private ssh wrapper and a synthetic home.
        async def spool(*args):
            process = await asyncio.create_subprocess_exec(
                SPOOL,
                *args,
                cwd=work,
                env={"PATH": str(work), "HOME": str(work)},
                stdout=asyncio.subprocess.PIPE,
                stderr=asyncio.subprocess.PIPE,
            )
            out, err = await process.communicate()
            if process.returncode:
                raise RuntimeError(err.decode())
            return json.loads(out)

        base = {"group": "lab", "units": 1, "context_bytes": 32768}
        resources = {m: dict(base, host=m, command=["spool-test-reader", m]) for m in PEERS}
        resources["editor"] = dict(base, command=[*PYTHON, str(BENCH / "worker.py"), "editor"])
        pool = {
            "version": 1,
            "default": "remote",
            "resources": resources,
            "actions": {"remote": {"readers": PEERS, "writer": "editor"}},
            "groups": {"lab": {"slots": 2, "limit": 6, "billing": "local"}},
        }
        (work / "pool.json").write_text(json.dumps(pool))

        # Each reader must supply the winning suggestion on a different problem.
        for name, winner in zip(("context-tail", "finish-time"), PEERS):
            task = json.loads((BENCH / "tasks" / f"{name}.json").read_text())
            cases = work / "cases.json"
            cases.write_text(json.dumps(task["cases"]))
            (work / "solution.py").write_text(task["source"])
            mission = {
                "version": 1,
                "family": task["family"],
                "goal": task["goal"],
                "root": ".",
                "files": ["solution.py"],
                "writable": ["solution.py"],
                "budget": 3,
                "timeout_ms": 10000,
                "verify": [*PYTHON, str(BENCH / "check.py"), str(cases)],
            }
            (work / "mission.json").write_text(json.dumps(mission))
            seen.clear()
            result = await spool("run", "mission.json", "--id", name, "--allow", "ssh")
            if sorted(seen) != [(peer, peer == winner) for peer in PEERS]:
                raise RuntimeError(f"Unexpected reader evidence {seen}")
            if result["status"] != "verified" or result["units"] != 3:
                raise RuntimeError(f"Unverified result for {name}")
            if (Path(result["candidate"]) / "solution.py").read_text() != task["reference"]:
                raise RuntimeError(f"Wrong patch for {name}")
            if (work / "solution.py").read_text() != task["source"]:
                raise RuntimeError(f"Input changed for {name}")
            print(
                json.dumps(
                    {
                        "task": name,
                        "ssh_readers": PEERS,
                        "winning_reader": winner,
                        "candidate_sha256": result["candidate_sha256"],
                        "status": "verified",
                    }
                )
            )


if __name__ == "__main__":
    with TemporaryDirectory(prefix="spool-ssh-") as tmp:
        asyncio.run(test(Path(tmp)))
