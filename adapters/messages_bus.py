#!/usr/bin/env python3
"""Review or release one pinned operator message to a trusted macOS Shortcut.

Preview contains the private body. Submit consumes a durable bus claim before
running the Shortcut. A successful run provides no delivery receipt.
"""
import argparse
import codecs
import json
import os
from pathlib import Path
import re
import signal
import stat
import subprocess
import sys
import unicodedata

SHORTCUTS = "/usr/bin/shortcuts"
ALIAS = re.compile(r"[a-z][a-z0-9_-]{0,63}")
KEY = re.compile(r"[a-zA-Z0-9][a-zA-Z0-9_-]{0,63}")
DIGEST = re.compile(r"[a-f0-9]{64}")
INVISIBLE = re.compile(r"[\x00-\x08\x0b\x0c\x0e-\x1f\x7f-\x9f\u034f\u115f\u1160\u17b4-\u17b5\u180b-\u180f\u2800\u3164\ud800-\udfff\ufe00-\ufe0f\uffa0\U00013441\U00013442\U0001107f\U00016fe4\U0001d159\U000e0100-\U000e01ef]")
FIELDS = {"version", "pool_sha256", "id", "agent", "transport", "workspace",
          "target", "text", "expect"}


class Hold(Exception):
    """Fixed local reason codes only. Never print subprocess diagnostics."""


class Parser(argparse.ArgumentParser):
    def error(self, message):
        # argparse includes unrecognized arguments verbatim by default.
        self.exit(2, "Invalid arguments. Put --spool, --pool, --expect-pool, --id, and --target "
                  "before preview or submit. Use --help for required options and submit --help "
                  "for --expect and --confirm. Use a local alias only.\n")


def check(condition, reason="invalid_packet"):
    if not condition:
        raise Hold(reason)


def unique(items):
    # Every valid packet is flat and has exactly these fields.
    check(len(items) == len(FIELDS) and all(key in FIELDS for key, _ in items) and len(obj := dict(items)) == len(items))
    return obj


def run(cmd, env=None, timeout=10, **opts):
    return subprocess.run(cmd, stderr=subprocess.DEVNULL, cwd="/", umask=0o077, start_new_session=True, env={"PATH": "/usr/bin:/bin"} if env is None else env, timeout=timeout, **opts)


def packet(args, action, reviewed=None):
    check(action in ("preview", "claim"))
    cmd = [str(args.spool), "--pool", str(args.pool), "bus", "--expect-pool",
           args.expect_pool, action, "--id", args.id]
    if action == "claim":
        cmd.extend(["--expect", args.expect])
    try:
        completed = run(cmd, env={}, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE)
    except (OSError, subprocess.TimeoutExpired, KeyboardInterrupt):
        raise Hold("engine_unavailable") from None
    # A Rust panic exits 101. It is a crash, not a refusal, and a claim may already be written.
    check(completed.returncode >= 0 and completed.returncode != 101, "engine_unavailable")
    check(completed.returncode == 0, "local_hold")
    check(len(completed.stdout) <= 32 * 1024)
    try:
        row = json.loads(completed.stdout.decode("utf-8"), object_pairs_hook=unique)
    except (ValueError, RecursionError):
        raise Hold("invalid_packet") from None
    if reviewed is not None:
        # The reviewed packet already passed every check below.
        check(row == reviewed and type(row["version"]) is int)
        return reviewed
    check(isinstance(row, dict) and type(row["version"]) is int and row["version"] == 1)
    check(row["pool_sha256"] == args.expect_pool and row["id"] == args.id
          and row["transport"] == "imessage" and row["workspace"] == "local"
          and row["target"] == args.target, "route_changed")
    check(isinstance(row["agent"], str) and KEY.fullmatch(row["agent"])
          and isinstance(row["expect"], str) and DIGEST.fullmatch(row["expect"]))
    body = row["text"]
    check(isinstance(body, str) and len(body) <= 4096 and body
          and not body.isspace()
          and (len(body) <= 1024 or body.isascii()
               or len(body.encode("utf-8", "surrogatepass")) <= 4096)
          and not re.search(INVISIBLE, body))
    # ASCII controls were checked above; printable characters need no category lookup.
    if not body.isprintable() and not body.isascii() and not (
            ("\t" in body or "\n" in body or "\r" in body)
            and body.translate({9: None, 10: None, 13: None}).isprintable()):
        seen = set()
        check(not any(unicodedata.category(char) in ("Cf", "Co", "Cn", "Zl", "Zp")
                      for char in body if char not in seen and not seen.add(char)
                      and not char.isascii() and not char.isprintable()))
    return row


def available(name):
    if sys.platform != "darwin":
        return False
    # A missing Shortcut must not consume the only claim.
    try:
        listed = run([SHORTCUTS, "list"], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE)
    except (OSError, subprocess.TimeoutExpired, KeyboardInterrupt):
        return False
    if listed.returncode != 0 or len(listed.stdout) > 1024 * 1024:
        return False
    exact = re.compile(rb"(?:\A|[\n\r])" + re.escape(name.encode("utf-8")) + rb"(?=[\n\r]|\Z)")
    if not (first := exact.search(listed.stdout)) or exact.search(listed.stdout, first.end()) or b"\x00" in listed.stdout:
        return False
    if not listed.stdout.isascii():
        try:
            decoder = codecs.getincrementaldecoder("utf-8")()
            decoder.decode(listed.stdout)
            decoder.decode(b"", final=True)
        except UnicodeDecodeError:
            return False
    return True


def bridge(args):
    check(KEY.fullmatch(args.id) and DIGEST.fullmatch(args.expect_pool)
          and ALIAS.fullmatch(args.target), "invalid_scope")
    if args.action != "preview":
        check(args.confirm == args.target and DIGEST.fullmatch(args.expect), "review_required")
    euid = parent = None
    for path in (args.spool, args.pool):
        check(path.root == "/" and ".." not in path.parts, "invalid_paths")
        try:
            if path.parent != parent:
                parent = path.parent
                try:
                    os.readlink(parent)
                except OSError:
                    pass
                else:
                    raise Hold("invalid_paths")
                parent_info = os.lstat(parent)
                if parent_info.st_uid != 0 and euid is None:
                    euid = os.geteuid()
                check(not stat.S_ISLNK(parent_info.st_mode)
                      and parent_info.st_uid in (0, euid)
                      and not parent_info.st_mode & (stat.S_IWGRP | stat.S_IWOTH), "invalid_paths")
            info = os.lstat(path)
            regular = stat.S_ISREG(info.st_mode)
            if regular and info.st_uid != 0 and euid is None:
                euid = os.geteuid()
        except (OSError, ValueError):
            raise Hold("invalid_paths") from None
        check(regular
              and info.st_uid in (0, euid)
              and not info.st_mode & (stat.S_IWGRP | stat.S_IWOTH), "invalid_paths")
        check(path != args.spool or (path.name == "spool"
              and not info.st_mode & (stat.S_ISUID | stat.S_ISGID)
              and os.access(path, os.X_OK)), "invalid_engine")
    name = "Spool iMessage - " + args.target
    if args.action == "preview":
        return 0, dict(packet(args, "preview"), state="preview", shortcut=name,
                       next=("Review the private text and Shortcut name. To send exactly "
                             "what was reviewed, run the same command using submit in place "
                             "of preview, passing this result's expect as --expect and its "
                             "target as --confirm after submit; otherwise do not submit."))

    reviewed = packet(args, "preview")
    check(reviewed["expect"] == args.expect, "preview_changed")
    # List Shortcuts only for a message that can still be claimed.
    check(available(name), "shortcuts_unavailable")
    # The engine writes the claim under its lock before returning the packet.
    # An interrupted or mismatching claim must never reach Shortcuts.
    try:
        claimed = packet(args, "claim", reviewed)
    except (Exception, KeyboardInterrupt) as error:
        if isinstance(error, Hold) and str(error) == "local_hold":
            raise
        return 2, {"state": "claim_uncertain", "check_local_receipt": True,
                   "next": ("The engine did not return the reviewed claim packet, so nothing was "
                            "sent but the claim may have been written. Check the local receipt "
                            "with SPOOL --pool POOL bus status. If no claim was written, submit "
                            "again. Otherwise do not retry the same message; queue it as a new "
                            "message regardless of identical copies in Messages, because this "
                            "run did not invoke the Shortcut.")}

    result = {"state": "submitted", "id": args.id, "shortcut": "uncertain"}
    try:
        if run([SHORTCUTS, "run", name], input=claimed["text"].encode("utf-8"),
               stdout=subprocess.DEVNULL, timeout=60).returncode == 0:
            return 0, dict(result, shortcut="completed")
    except (Exception, KeyboardInterrupt):
        pass
    return 2, dict(result, check_local_receipt=True, next=("The claim was written, but the Shortcut did not confirm completion, "
                      "so the message may or may not have been sent. Do not submit again. "
                      "Check the local receipt with SPOOL --pool POOL bus status, then look in Messages for a copy of "
                      "the reviewed text sent after the claim was written; queue it as a new message only if no such copy is present."))


def close(stream):
    # Closing keeps exit from flushing a broken pipe again; a missing stream has no close.
    try:
        stream.close()
    except (OSError, ValueError, AttributeError):
        pass


def main(argv=None):
    parser = Parser(prog="messages_bus.py", description=__doc__, allow_abbrev=False)
    parser.add_argument("--spool", type=Path, required=True, help="absolute path to trusted spool")
    parser.add_argument("--pool", type=Path, required=True, help="absolute path to pool.json")
    parser.add_argument("--expect-pool", required=True, help="reviewed pool_sha256")
    parser.add_argument("--id", required=True, help="queued operator message ID")
    parser.add_argument("--target", required=True, help="pinned local alias, never a contact address")
    commands = parser.add_subparsers(dest="action", required=True)
    commands.add_parser("preview", allow_abbrev=False,
                        help="display private text and the exact Shortcut name locally")
    submit = commands.add_parser("submit", allow_abbrev=False, help="release exactly one reviewed body")
    submit.add_argument("--expect", required=True, help="digest from preview")
    submit.add_argument("--confirm", required=True, help="repeat the exact reviewed local alias")
    args = parser.parse_args(argv)
    # SIGTERM takes the interrupt path: stop the child and say whether to retry.
    if signal.getsignal(signal.SIGTERM) == signal.SIG_DFL:
        signal.signal(signal.SIGTERM, signal.default_int_handler)
    try:
        code, result = bridge(args)
    except Hold as reason:
        code, result = 2, {"state": "held", "reason": str(reason), "check_local_receipt": True, "next": {
            "local_hold": ("The engine refused, so this run %s. To see why, run the trusted "
                           "binary given as --spool: SPOOL --pool POOL bus --expect-pool "
                           "POOL_SHA256 preview --id ID. If SPOOL --pool POOL bus status shows a claim "
                           "for this message, do not submit it again. Otherwise fix what the "
                           "engine reports, then run preview again."),
            "engine_unavailable": ("The engine could not be started, was interrupted, or did not answer in time, so this run %s. "
                                   "Confirm that the trusted spool binary runs, then retry."),
            "review_required": ("The reviewed values were not confirmed, so this run %s. "
                                "Run preview again, then pass its expect digest as --expect "
                                "and its target as --confirm after submit."),
            "preview_changed": ("The queued message no longer matches --expect, so this run %s. Run preview "
                                "again, review the current message, and pass the new expect digest as --expect after submit."),
            "shortcuts_unavailable": ("The Shortcut could not be verified before claiming, so no claim was "
                                      "written and nothing was sent. This bridge requires macOS. Confirm "
                                      "that /usr/bin/shortcuts list completes and prints exactly one line "
                                      "equal to 'Spool iMessage - %s'; create or rename one if needed, "
                                      "remove or rename any duplicates, keep the whole list valid UTF-8 of at most "
                                      "1 MiB with no null bytes, then submit again."),
            "invalid_paths": ("--spool and --pool must be absolute paths to existing regular files, not symlinks, "
                              "not writable by the group or others, and owned by the operator or root, so this run %s. "
                              "Their parent directories must not be symlinks, must be owned by the operator or root, "
                              "and must not be writable by the group or others. "
                              "Resolve both paths to real files with a single leading slash and no '..' components, ensure they are owned by the operator or root, "
                              "remove write permission for the group and others, then retry."),
            "invalid_engine": ("--spool must be the trusted executable file named 'spool', so this run %s. "
                               "Point --spool at that file, remove set-user-ID and set-group-ID permissions, make it executable if needed, then retry."),
            "invalid_scope": ("--id, --expect-pool, or --target is not a valid local scope, so this run %s. "
                              "Pass a message ID of 1 to 64 ASCII letters, digits, underscores, or hyphens "
                              "starting with a letter or digit; a 64-character lowercase hex pool_sha256; "
                              "and a lowercase local alias of 1 to 64 ASCII letters, digits, underscores, "
                              "or hyphens starting with a letter as --target, then retry."),
            "route_changed": ("The queued message no longer matches the pinned local iMessage route, so this run %s. "
                              "Verify the message's binding and --expect-pool, --id, and --target, then retry."),
            "invalid_packet": ("The engine returned a malformed or disallowed message packet, so this run %s. "
                               "Use an agent ID of 1 to 64 ASCII letters, digits, underscores, or hyphens "
                               "starting with a letter or digit. Confirm that --spool is a compatible spool binary and that the queued message "
                               "text is neither empty nor whitespace-only, stays within 4096 UTF-8 bytes, "
                               "has no invisible or private-use characters or characters newer than this "
                               "Python's Unicode data, and has no control characters other than tab, "
                               "line feed, or carriage return, then retry.")
        }[str(reason)] % (args.target if str(reason) == "shortcuts_unavailable" else "wrote no claim and sent nothing")}
    except (Exception, KeyboardInterrupt):
        code, result = 2, {
            "state": "unavailable", "check_local_receipt": True,
            "next": ("The bridge was interrupted or hit an unexpected local error. "
                     "Check the local receipt with SPOOL --pool POOL bus status before retrying; "
                     "if no claim was written, run the command again, otherwise do not retry the same message. "
                     "Look in Messages for a copy of the reviewed text sent after the claim was written; "
                     "queue it as a new message only if no such copy is present."),
        }
    try:
        if sys.stdout is None:  # print() silently discards output when started without stdout.
            raise OSError
        # A person reviews this text, so escape it only where the stream may not carry it.
        print(json.dumps(result, ensure_ascii=codecs.lookup(
            getattr(sys.stdout, "encoding", None) or "ascii").name != "utf-8"), flush=True)
    except (OSError, LookupError, ValueError, KeyboardInterrupt):
        code = 2
        close(sys.stdout)
        try:
            print("The result could not be written (state: %s). "
                  "Check the local receipt with SPOOL --pool POOL bus status before retrying. "
                  "A preview or held state means this run wrote no claim, so run it again with "
                  "a writable standard output. A submitted state means the claim was written, "
                  "so do not submit again. A claim_uncertain state means nothing was sent; if the "
                  "receipt shows the claim, queue it as a new message; if it shows no claim, submit again. "
                  "An unavailable state may have "
                  "written a claim; if the receipt shows none, run it again, otherwise do not retry "
                  "the same message, and queue it as a new message only if Messages has no copy of it."
                  % result["state"], file=sys.stderr, flush=True)
        except (OSError, ValueError, KeyboardInterrupt):
            close(sys.stderr)
    return code


if __name__ == "__main__":
    sys.exit(main())
