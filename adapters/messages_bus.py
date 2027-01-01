#!/usr/bin/env python3
"""Review or release one pinned operator message to a trusted macOS Shortcut.

Preview contains the private body. Submit consumes a durable bus claim before
running the Shortcut. A successful run provides no delivery receipt.
"""
import argparse
import json
import os
from pathlib import Path
import re
import stat
import subprocess
import sys
import unicodedata

SHORTCUTS = "/usr/bin/shortcuts"
ALIAS = r"[a-z][a-z0-9_-]{0,63}"
KEY = r"[a-zA-Z0-9][a-zA-Z0-9_-]{0,63}"
DIGEST = r"[a-f0-9]{64}"
FIELDS = {"version", "pool_sha256", "id", "agent", "transport", "workspace",
          "target", "text", "expect"}


# What nobody sees in a text, so it could hide another one.
HIDDEN = (r"[\x00-\x08\x0b\x0c\x0e-\x1f\x7f-\x9f\u034f\u17b4\u17b5\u180b-\u180d\u115f\u1160\u2800\u3164\ud800-\udfff"
          r"\ufe00-\ufe0f\uffa0\U000e0100-\U000e01ef]")
JOINER, LOOKS = "\u200d", ("\ufe0e", "\ufe0f")


class Hold(Exception):
    """Fixed local reason codes only. Never print subprocess diagnostics."""
    sign = None  # The one that keeps a text from going out.


def refuse(char):
    hold = Hold("invalid_packet")
    if not "\ud800" <= char <= "\udfff":  # Half a sign is a broken answer and no text.
        hold.sign = f"U+{ord(char):04X} {unicodedata.name(char, '')}".strip()
    raise hold


def seen(body):
    """The text without what only joins signs that can be seen, such as the parts of a family,
    or says how one looks, such as a red heart. Behind anything else these could hide a text."""
    if not any(mark in body for mark in (JOINER, *LOOKS)):
        return body

    signs = {}

    def sign(char):
        if char not in signs:
            signs[char] = "" if char == "\u2139" or char.isascii() else unicodedata.category(char)
        return char == "\u2139" or signs[char] in ("So", "Sm", "Sk", "Po", "Pd")

    def joinable(char):
        return ("\U0001f300" <= char <= "\U0001faff" and sign(char)
                and signs[char] in ("So", "Sk"))

    def element(char, selector):
        marked = char in ("\u2194", "\u2195", "\u2620", "\u2640", "\u2642", "\u2695",
                          "\u2696", "\u26a7", "\u2708", "\u2744", "\u2764", "\u27a1")
        return joinable(char) or char == "\u2b1b" or (marked and selector == "\ufe0f")

    kept = []
    last = base = ""
    for place, char in enumerate(body):
        if char in LOOKS:
            joined = (sign(last) or char == "\ufe0f" and last and last in "0123456789#*"
                      and body[place + 1:place + 2] == "\u20e3")
        elif char == JOINER:
            after = body[place + 1:place + 2]
            joined = element(base, last) and element(after, body[place + 2:place + 3])
        else:
            joined = False
        if not joined:
            kept.append(char)
        last = char
        if char != "\ufe0f":
            base = char
    return "".join(kept)


class Parser(argparse.ArgumentParser):
    def error(self, message):
        # argparse includes unrecognized arguments verbatim by default.
        try:
            self.exit(2, "Invalid arguments. Use --help and a local alias only.\n")
        except (OSError, ValueError):
            sys.exit(2)


def check(condition, reason="invalid_packet"):
    if not condition:
        raise Hold(reason)


def unique(items):
    obj = dict(items)
    check(len(obj) == len(items))
    return obj


def run(cmd, env=None, timeout=10, **opts):
    return subprocess.run(cmd, stderr=subprocess.DEVNULL, cwd="/", env={"PATH": "/usr/bin:/bin"} if env is None else env, timeout=timeout, **opts)


def capture(cmd, env=None):
    try:
        return run(cmd, env=env, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE)
    except (OSError, subprocess.TimeoutExpired):
        return None


def packet(args, action, reviewed=None):
    check(action in ("preview", "claim"))
    cmd = [str(args.spool), "--pool", str(args.pool), "bus", "--expect-pool",
           args.expect_pool, action, "--id", args.id]
    if action == "claim":
        cmd.extend(["--expect", args.expect])
    completed = capture(cmd, env={})
    check(completed is not None and completed.returncode >= 0, "engine_unavailable")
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
    check(isinstance(row, dict) and row.keys() == FIELDS and type(row["version"]) is int
          and row["version"] == 1)
    check(row["pool_sha256"] == args.expect_pool and row["id"] == args.id
          and row["transport"] == "imessage" and row["workspace"] == "local"
          and row["target"] == args.target, "route_changed")
    check(isinstance(row["agent"], str) and re.fullmatch(KEY, row["agent"])
          and isinstance(row["expect"], str) and re.fullmatch(DIGEST, row["expect"]))
    body = row["text"]
    check(isinstance(body, str) and len(body) <= 4096 and body)
    ascii_body = body.isascii()
    if not ascii_body and len(body) > 1024:
        try:
            check(len(body.encode("utf-8")) <= 4096)
        except UnicodeEncodeError:
            raise Hold("invalid_packet") from None
    check(not body.isspace())
    text = body if ascii_body else seen(body)
    hidden = re.search(HIDDEN, text)
    if hidden:
        refuse(hidden[0])
    if not ascii_body:
        # Printable characters need no category lookup; the rest are looked up once each.
        if not text.isprintable() and not text.translate({9: None, 10: None, 13: None}).isprintable():
            for char in set(char for char in text if not char.isascii()):
                if not char.isprintable() and unicodedata.category(char) in ("Cf", "Co", "Cn", "Zl", "Zp"):
                    refuse(char)
    return row


def available(name):
    if sys.platform != "darwin":
        return False
    # A missing Shortcut must not consume the only claim.
    listed = capture([SHORTCUTS, "list"])
    if listed is None or listed.returncode != 0 or len(listed.stdout) > 1024 * 1024:
        return False
    exact = re.compile(rb"(?:\A|[\n\r])" + re.escape(name.encode("utf-8")) + rb"(?=[\n\r]|\Z)")
    first = re.search(exact, listed.stdout)
    return bool(first) and exact.search(listed.stdout, first.end()) is None


def bridge(args):
    check(re.fullmatch(KEY, args.id) and re.fullmatch(DIGEST, args.expect_pool)
          and re.fullmatch(ALIAS, args.target), "invalid_scope")
    for path in (args.spool, args.pool):
        check(path.is_absolute() and ".." not in path.parts, "invalid_paths")
        try:
            info = os.lstat(path)
            valid = (stat.S_ISREG(info.st_mode)
                     and info.st_uid in (0, os.geteuid())
                     and not info.st_mode & (stat.S_IWGRP | stat.S_IWOTH | stat.S_ISUID | stat.S_ISGID))
        except (OSError, ValueError):
            valid = False
        check(valid, "invalid_paths")
    check(args.spool.name == "spool" and os.access(args.spool, os.X_OK), "invalid_engine")
    name = "Spool iMessage - " + args.target
    if args.action == "preview":
        return 0, dict(packet(args, "preview"), state="preview", shortcut=name)

    check(args.action == "submit" and args.confirm == args.target
          and re.fullmatch(DIGEST, args.expect), "review_required")
    reviewed = packet(args, "preview")
    check(reviewed["expect"] == args.expect, "preview_changed")
    # List Shortcuts only for a message that can still be claimed.
    check(available(name), "shortcuts_unavailable")
    # The engine writes the claim under its lock before returning the packet.
    # An interrupted or mismatching claim must never reach Shortcuts.
    try:
        claimed = packet(args, "claim", reviewed)
    except (Exception, KeyboardInterrupt):
        return 2, {"state": "claim_uncertain", "check_local_receipt": True,
                   "next": ("The engine did not return the reviewed claim packet, so nothing was "
                            "sent but the claim may have been written. Check the local receipt "
                            "in the deliveries listed by SPOOL --pool POOL bus status. Use the "
                            "same --spool and --pool paths. Submit again only if you can confirm "
                            "that no claim was written. Otherwise, do not retry the same message.")}

    result = {"state": "submitted", "id": args.id, "shortcut": "uncertain"}
    outcome = ("the Shortcut did not confirm completion, "
               "so the message may or may not have been sent.")
    try:
        if run([SHORTCUTS, "run", name], input=claimed["text"].encode("utf-8"),
               stdout=subprocess.DEVNULL, timeout=60).returncode == 0:
            return 0, dict(result, shortcut="completed")
    except (FileNotFoundError, PermissionError) as error:
        missing = isinstance(error, FileNotFoundError)
        outcome = ("a missing file prevented the Shortcut from starting" if missing
                   else "permission was denied before the Shortcut could start")
        outcome += ", so this run sent nothing. Confirm that %s list works again." % SHORTCUTS
    except (Exception, KeyboardInterrupt):
        pass
    result["next"] = ("The claim was written, but " + outcome + " Do not submit again. "
                      "Check the local receipt, then look in Messages for the reviewed text; "
                      "queue it as a new message only if it is absent.")
    return 2, dict(result, check_local_receipt=True)


def main(argv=None):
    parser = Parser(description=__doc__, allow_abbrev=False)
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
    try:
        code, result = bridge(args)
    except Hold as reason:
        code, result = 2, {"state": "held", "reason": str(reason), "check_local_receipt": True}
        guidance = {
            "local_hold": ("The engine refused and this run sent nothing. To see why, run the trusted "
                           "binary given as --spool: SPOOL --pool POOL bus --expect-pool "
                           "POOL_SHA256 preview --id ID"),
            "engine_unavailable": ("The engine could not be started or did not answer in time, so this run "
                                   "wrote no claim and sent nothing. Confirm that the trusted spool binary "
                                   "runs, then retry."),
            "review_required": ("The reviewed values were not confirmed, so this run sent nothing. "
                                "Run preview again, then pass its expect digest as --expect "
                                "and its target as --confirm."),
            "preview_changed": ("The queued message no longer matches --expect, so this run wrote "
                                "no claim and sent nothing. Run preview again, review the current "
                                "message, and submit with the new expect digest."),
            "shortcuts_unavailable": ("The Shortcut could not be verified before claiming, so no claim was "
                                      "written and nothing was sent. This bridge requires macOS. Confirm "
                                      "that /usr/bin/shortcuts list completes and prints exactly one line "
                                      "equal to 'Spool iMessage - %s'; create or rename one if needed, "
                                      "remove or rename any duplicates, then submit again." % args.target),
            "invalid_paths": ("--spool and --pool must be absolute paths to existing regular files, "
                              "not symlinks, not writable by the group or others, not setuid or setgid, "
                              "and owned by the operator or root, so this run wrote no claim and sent "
                              "nothing. Resolve both paths to real files, ensure they are owned by the "
                              "operator or root, remove write permission for the group and others, "
                              "and clear the setuid and setgid bits, then retry."),
            "invalid_engine": ("--spool must be the trusted executable file named 'spool', so this "
                               "run wrote no claim and sent nothing. Point --spool at that file, "
                               "make it executable if needed, then retry."),
            "invalid_scope": ("--id, --expect-pool, or --target is not a valid local scope, so this "
                              "run wrote no claim and sent nothing. Use a 64-character lowercase hex "
                              "pool_sha256 for --expect-pool. For --id and --target, use 1 to 64 "
                              "ASCII letters, digits, hyphens or underscores. Start --id with a letter "
                              "or digit. For --target, use a lowercase local alias starting with a "
                              "letter, then retry."),
            "route_changed": ("The queued message no longer matches the pinned local iMessage route, "
                              "so this run wrote no claim and sent nothing. Verify the message's "
                              "binding and --expect-pool, --id, and --target, then retry."),
            "invalid_packet": ("The engine returned a malformed or disallowed message packet, so this "
                               "run wrote no claim and sent nothing. Confirm that --spool is a "
                               "compatible spool binary and that the queued message text is neither empty "
                               "nor whitespace-only, stays within 4096 UTF-8 bytes, and has no invisible or "
                               "private-use characters, characters unknown to this Python's Unicode data, "
                               "or control characters other than tab, line feed, or carriage "
                               "return, then retry.")
        }
        result["next"] = guidance[str(reason)]
        if reason.sign:
            result["next"] += f" The sign in the way is {reason.sign}."
    except (Exception, KeyboardInterrupt):
        code, result = 2, {
            "state": "unavailable", "check_local_receipt": True,
            "next": ("The bridge was interrupted or hit an unexpected local error. "
                     "Check the local receipt in the deliveries listed by "
                     "SPOOL --pool POOL bus status using the same --spool and --pool paths "
                     "before retrying; if no claim was written, "
                     "run the command again, otherwise do not retry the same message."),
        }
    for fallback in (False, True):
        stream = sys.stderr if fallback else sys.stdout
        try:
            if stream is None or stream.closed:
                continue
            if not fallback:
                print(json.dumps(result), file=stream, flush=True)
                return code
            print("Output closed before the result was written (state: %s). Check the local receipt "
                  "in the deliveries listed by SPOOL --pool POOL bus status using the same --spool "
                  "and --pool paths before retrying; if no claim was written, run the command again, "
                  "otherwise do not retry the same message." % result["state"],
                  file=stream, flush=True)
        except (OSError, ValueError):
            try:
                stream.close()  # Otherwise exit flushes the broken pipe again.
            except (OSError, ValueError):
                pass
    return 2


if __name__ == "__main__":
    sys.exit(main())
