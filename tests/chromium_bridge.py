"""Offline MV3 integration test using disposable Chrome for Testing.

Use SPOOL_BIN and a CHROME_FOR_TESTING executable. No real browser profile,
external provider, sign-in, persistent registration or browser automation driver.
Each local fixture replaces one exact URL and fakes no browser APIs.
"""

import contextlib
import datetime
import http.server
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import time


ROOT = Path(__file__).resolve().parents[1]
BIN = Path(os.environ.get("SPOOL_BIN", ROOT / "target/debug/spool")).resolve(
    strict=True
)
CHROME = Path(os.environ["CHROME_FOR_TESTING"]).resolve(strict=True)


def test(root, stack):
    # The only permitted job changes a text fixture. The fake subscription
    # command never contacts a provider and cannot issue a second response.
    (root / "code").write_text("broken")
    (root / "worker.py").write_text(
        """import json, sys
from pathlib import Path
if json.load(sys.stdin)['role'] != 'writer':
    raise AssertionError("Expected a writer request")
Path(__file__).with_name('called').touch(exist_ok=False)
print(json.dumps({'brief':'fixture', 'edits':{'code':'fixed'}}))
"""
    )
    (root / "check.py").write_text(
        "from pathlib import Path\nraise SystemExit(Path('code').read_text() != 'fixed')\n"
    )
    mission = {
        "version": 1,
        "root": ".",
        "files": ["code"],
        "writable": ["code"],
        "family": "repair",
        "goal": "Repair the test fixture",
        "timeout_ms": 5000,
        "budget": 1,
        "verify": [sys.executable, "-I", "-S", str(root / "check.py")],
    }
    (root / "mission.json").write_text(json.dumps(mission))
    (root / "batch.json").write_text(
        json.dumps({"version": 1, "jobs": [{"id": "demo", "mission": "mission.json"}]})
    )
    binary = root / "spool"
    shutil.copyfile(BIN, binary)
    binary.chmod(0o700)
    home = root / "home"
    home.mkdir()
    profile = root / "chrome-data"
    profile.mkdir()
    env = {
        "HOME": str(home),
        "PATH": os.environ["PATH"],
        "TMPDIR": str(root),
        "LANG": "en_US.UTF-8",
        "XDG_CONFIG_HOME": str(home / ".config"),
    }

    # --user-data-dir isolates both browser state and the native registry.
    def spool(*args, payload=None):
        result = subprocess.run(
            [binary, *args],
            input=json.dumps(payload) if payload else None,
            cwd=root,
            env=env,
            capture_output=True,
            text=True,
            check=True,
            timeout=15,
        )
        return json.loads(result.stdout)

    pool = {
        "version": 1,
        "default": "fake",
        "groups": {
            "subscription": {
                "billing": "subscription",
                "limit": 4,
                "slots": 1,
                "windows": ["plan"],
            }
        },
        "actions": {"fake": {"writer": "mock"}},
        "resources": {
            "mock": {
                "command": [sys.executable, "-I", "-S", str(root / "worker.py")],
                "units": 1,
                "context_bytes": 5000,
                "group": "subscription",
            }
        },
        "windows": {"plan": {"kind": "observed", "limit": 100, "max_age_seconds": 300}},
    }
    (root / "pool.json").write_text(json.dumps(pool))
    config = {
        "version": 1,
        "timezone": "UTC",
        "interval": 2,
        "sources": {
            "grok": {"account": "Example Organization", "windows": {"weekly": "plan"}}
        },
    }
    (root / "profile.json").write_text(json.dumps(config))
    spool("browser", "prepare", "profile.json", "--out", "bridge")
    # Keep the files verified by registration untouched. The fixture copy
    # has no access to a provider host, even if the test fails halfway.
    ext = shutil.copytree(root / "bridge" / "extension", root / "fixture")
    events = []
    done = threading.Event()
    day = (
        datetime.datetime.now(datetime.timezone.utc) + datetime.timedelta(days=4)
    ).strftime("%b %d, %Y")
    page = f"""<!doctype html><html lang="en"><body>
      <button>Example Organization</button>
      <div role="region" aria-label="Weekly included usage">
        <div>Weekly included usage</div><div>17%</div><div>used</div>
        <div role="meter" aria-label="Weekly included usage" aria-valuemin="0"
         aria-valuemax="100" aria-valuenow="17" aria-valuetext="17% used">x</div>
        <div>Grok Bot 17%</div><div>Resets {day} (UTC)</div>
      </div><div>Additional usage $0.00</div></body></html>"""

    class Handler(http.server.BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_GET(self):
            match = re.fullmatch(r"/register/([a-p]{32})", self.path)
            if match:
                events.append("registered")
                linked = spool(
                    "browser", "register", "bridge", "--extension-id", match[1]
                )
                manifest = Path(linked["manifest"])
                if not manifest.is_relative_to(home):
                    raise AssertionError("Native manifest escaped the temporary home")
                target = profile / "NativeMessagingHosts"
                target.mkdir(exist_ok=True)
                shutil.copyfile(manifest, target / manifest.name)
                body = "ok"
            elif self.path == "/dashboard/usage":
                events.append("fixture")
                body = page
            elif self.path in ("/done", "/error"):
                events.append(self.path[1:])
                done.set()
                body = "ok"
            else:
                self.send_error(404)
                return
            data = body.encode()
            self.send_response(200)
            self.send_header("Content-Type", "text/html; charset=utf-8")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        address = f"http://127.0.0.1:{server.server_port}"
        threading.Thread(target=server.serve_forever, daemon=True).start()
        manifest = json.loads((ext / "manifest.json").read_text())
        if manifest["host_permissions"] != ["https://grok.com/*"]:
            raise AssertionError("Expected host permissions for Grok alone")
        manifest["host_permissions"] = ["http://127.0.0.1/*"]
        (ext / "manifest.json").write_text(json.dumps(manifest))
        for filename in ("read.js", "worker.js"):
            path = ext / filename
            script = path.read_text()
            if "https://grok.com/dashboard/usage" not in script:
                raise AssertionError(f"{filename} is missing the Grok usage URL")
            path.write_text(
                script.replace(
                    "https://grok.com/dashboard/usage", address + "/dashboard/usage"
                )
            )
        # Trigger the same opt-in handler on first installation into this
        # disposable profile. No UI automation or persistent developer mode.
        with (ext / "worker.js").open("a") as out:
            out.write(
                """
chrome.runtime.onInstalled.addListener(async () => {
  const server = """
                + json.dumps(address)
                + """;
  try {
    const result = await fetch(server + "/register/" + chrome.runtime.id);
    if (!result.ok) throw new Error();
    await configure(true);
    await fetch(server + "/done");
  } catch { await fetch(server + "/error"); }
});
"""
            )
        # Begin with an exhausted period. Once it ends the pending batch must
        # wait for a *new* reading. An elapsed timer alone grants no capacity.
        at = int(time.time())
        spool(
            "observe",
            payload={
                "version": 1,
                "observed_at": at,
                "windows": {"plan": {"remaining_bps": 0, "reset_at": at + 2}},
            },
        )
        batch_args = ["batch", "batch.json", "--id", "wake", "--allow", "subscription"]
        job = subprocess.Popen(
            [binary, *batch_args, "--wait-seconds", "50"],
            cwd=root,
            env=env,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
        )
        stack.callback(stop, job)
        report = root / ".spool" / "batches" / "wake" / "report.json"
        deadline = time.monotonic() + 6
        while time.monotonic() < deadline and (
            not report.exists() or time.time() < at + 2
        ):
            time.sleep(0.05)
        if json.loads(report.read_text())["status"] != "blocked":
            raise AssertionError("Expected the exhausted plan to block the batch")
        before = spool("usage")
        if not before["windows"]["plan"]["expired"] or before["spent"]:
            raise AssertionError("Expected an expired plan with no spending")
        if job.poll() is not None or (root / "called").exists():
            raise AssertionError("Batch exited or called the writer before a fresh reading")
        process = subprocess.Popen(
            [
                CHROME,
                "--headless",
                "--no-first-run",
                "--no-default-browser-check",
                "--disable-background-networking",
                "--disable-sync",
                "--disable-component-update",
                "--disable-default-apps",
                "--password-store=basic",
                "--use-mock-keychain",
                "--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1",
                f"--user-data-dir={profile}",
                f"--load-extension={ext}",
                f"--disable-extensions-except={ext}",
                "about:blank",
            ],
            cwd=root,
            env=env,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            start_new_session=True,
        )
        try:
            deadline = time.monotonic() + 32
            while (
                not done.wait(0.1)
                and process.poll() is None
                and time.monotonic() < deadline
            ):
                pass
            if not done.is_set():
                raise AssertionError(events)
            output, _ = job.communicate(timeout=6)
            result = json.loads(output)
            if job.returncode != 0 or result["status"] != "verified":
                raise AssertionError(result)
            if spool(*batch_args, "--resume")["status"] != "verified":
                raise AssertionError("Batch lost verified status on resume")
            status = spool("usage")
            facts = {
                "events": events,
                "result": result["status"],
                "provider_remaining_bps": status["windows"]["plan"][
                    "observed_remaining_bps"
                ],
                "chrome_exit": process.poll(),
                "remaining": status["windows"]["plan"]["remaining"],
                "error": status["windows"]["plan"]["error"],
                "spent": status["spent"],
            }
            print(json.dumps(facts), flush=True)
            if events != ["registered", "fixture", "done"]:
                raise AssertionError(f"Unexpected browser events {events!r}")
            if facts["provider_remaining_bps"] != 8300:
                raise AssertionError("Expected 8300 basis points remaining at the provider")
            if facts["remaining"] != 82:
                raise AssertionError("Expected 82 units remaining after the writer call")
            if facts["spent"] != {"subscription": 1}:
                raise AssertionError("Expected exactly one subscription charge")
            if not (root / "called").is_file():
                raise AssertionError("Writer did not create its called marker")
        finally:
            stop(process)
            server.shutdown()


def stop(process):
    if process.poll() is None:
        process.terminate()
        try:
            process.wait(timeout=6)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="spool-chromium-") as folder:
        with contextlib.ExitStack() as stack:
            test(Path(folder).resolve(), stack)
