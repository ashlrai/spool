#!/usr/bin/env python3
"""Wake the phones on which a person wants to be told that something waits.

A push from here is empty. The page on the phone wakes up and asks this computer
what to show, so Apple, Google or Mozilla learn that something waits and not what.
An empty one needs no encryption, only a signature that says who sent it (RFC 8292),
and `openssl` makes that one.
"""

from base64 import urlsafe_b64encode
from concurrent.futures import ThreadPoolExecutor
import http.client
import json
import os
from pathlib import Path
import subprocess
import sys
import time
from urllib.parse import urlsplit

if not globals().get("READY"):
    import runpy

    _runtime = runpy.run_path(str(Path(__file__).resolve().with_name("runtime.py")))
    globals().update((key, _runtime[key]) for key in _runtime if not key.startswith("_"))

# Whom a push service can ask about these. The project, never a person.
ABOUT = "https://github.com/ashlrai/spool"
# Apple refuses a signature that lasts more than a day, and one made anew within the hour.
LASTS, RENEW = 12 * 3600, 6 * 3600
# A phone that was off all night still hears of it, and only of the newest.
KEEP, TOPIC = 24 * 3600, "inbox"


def text(raw):
    return urlsafe_b64encode(raw).rstrip(b"=").decode()


def openssl(program, *args, given=None):
    done = subprocess.run(
        [program, *map(str, args)], input=given, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, timeout=20)
    if done.returncode:
        raise OSError("openssl could not do it")
    return done.stdout


def keep(file, raw):
    """All of it or nothing, also when this ends halfway."""
    part = file.with_name(f"{file.name}.{os.getpid()}")
    write_once(part, raw)
    os.replace(part, file)


def key(program, folder):
    """This factory's own key, made once, and the public half that a phone needs."""
    folder.mkdir(mode=0o700, parents=True, exist_ok=True)
    file = folder / "key.pem"
    if not file.exists():
        keep(file, openssl(program, "ecparam", "-name", "prime256v1", "-genkey", "-noout"))
    # The point is what the public half ends with.
    point = openssl(program, "ec", "-in", file, "-pubout", "-outform", "DER")[-65:]
    if len(point) != 65 or point[0] != 4:
        raise OSError("openssl gave no key")
    return file, text(point)


def plain(der):
    """The two numbers of a signature, each in 32 bytes, as a token carries them."""
    at, numbers = 2, []
    for _ in range(2):
        size = der[at + 1]
        numbers.append(int.from_bytes(der[at + 2:at + 2 + size], "big").to_bytes(32, "big"))
        at += 2 + size
    return b"".join(numbers)


def token(program, file, origin, now):
    parts = {"typ": "JWT", "alg": "ES256"}, {"aud": origin, "exp": now + LASTS, "sub": ABOUT}
    said = ".".join(text(json.dumps(part).encode()) for part in parts)
    return said + "." + text(plain(openssl(program, "dgst", "-sha256", "-sign", file, given=said.encode())))


def tokens(program, folder, file, origins, now):
    """One for each service, used again for some hours."""
    kept = folder / "tokens.json"
    try:
        known = json.loads(kept.read_text())
        known = {origin: had for origin, had in known.items() if 0 <= now - had[1] < RENEW}
    except (OSError, ValueError, AttributeError, LookupError, TypeError):
        known = {}
    new = [origin for origin in origins if origin not in known]
    if new:
        known.update((origin, [token(program, file, origin, now), now]) for origin in new)
        keep(kept, json.dumps(known).encode())
    return known


def connect(host):
    return http.client.HTTPSConnection(host, timeout=20, context=trust())


def push(endpoint, signed, public):
    """ "sent", "gone" once the phone does not want them any more, or "failed"."""
    to = urlsplit(endpoint)
    link = connect(to.netloc)
    try:
        # It follows no redirect, so nothing goes anywhere else.
        link.request("POST", to.path + ("?" + to.query if to.query else ""), body=b"", headers={
            "Authorization": f"vapid t={signed}, k={public}", "TTL": str(KEEP), "Topic": TOPIC, "Urgency": "high"})
        status = link.getresponse().status
    except (OSError, http.client.HTTPException):
        return "failed"
    finally:
        link.close()
    return "sent" if status in (200, 201, 202, 204) else "gone" if status in (404, 410) else "failed"


def main():
    # What it writes is for this person only.
    os.umask(0o077)
    asked = json.load(sys.stdin)
    program, folder, to = asked["openssl"], Path(asked["folder"]), asked["to"]
    file, public = key(program, folder)
    origins = {name: "https://" + urlsplit(endpoint).netloc for name, endpoint in to.items()}
    signed = tokens(program, folder, file, sorted(set(origins.values())), int(time.time()))
    with ThreadPoolExecutor(8) as pool:
        sent = {name: pool.submit(push, to[name], signed[origins[name]][0], public) for name in to}
        print(json.dumps({"key": public, "to": {name: done.result() for name, done in sent.items()}}))


if __name__ == "__main__":
    main()
