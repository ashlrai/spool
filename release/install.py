"""Verified user-local Spool installation. Python 3.9+, stdlib only."""

import argparse
import contextlib
import ctypes
import errno
import functools
import hashlib
import http.client
import json
import os
from os.path import lexists as exists
from pathlib import Path
import platform
import plistlib
import re
import shutil
import ssl
import stat
import struct
import subprocess
import sys
import tempfile
import time
from urllib.error import HTTPError, URLError
from urllib.parse import urlsplit
from urllib.request import HTTPRedirectHandler, HTTPSHandler, ProxyHandler, Request, build_opener
import uuid
import zipfile

# The Rust host prepends the trusted helper to stdin. Direct execution and
# isolated tests load only the adjacent source file.
EMBEDDED = "SourceBuild" in globals()
if not EMBEDDED:
    import importlib.util
    if Path(__file__).name != "install.py":
        raise RuntimeError("Missing embedded source builder")
    spec = importlib.util.spec_from_file_location("source_build", Path(__file__).with_name("source_build.py"))
    builder = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(builder)
    SourceBuild, SourceError = builder.SourceBuild, builder.SourceError

REPO = "ashlrai/spool"
REPO_ID = 1505198232
WORKFLOW = REPO + "/.github/workflows/release.yml"
PREDICATE = "https://slsa.dev/provenance/v1"
MAC = "aarch64-apple-darwin"
MAC_INTEL = "x86_64-apple-darwin"
LINUX = "x86_64-unknown-linux-gnu"
LINUX_ARM = "aarch64-unknown-linux-gnu"
WIN = "x86_64-pc-windows-msvc"
WIN_ARM = "aarch64-pc-windows-msvc"
MAC_CPU = {MAC: 0x0100000C, MAC_INTEL: 0x01000007}
WIN_CPU = {WIN: 0x8664, WIN_ARM: 0xAA64}
DEB_ARCH = {LINUX: "amd64", LINUX_ARM: "arm64"}
DESKTOP = {**dict.fromkeys(MAC_CPU, ".app.zip"), **dict.fromkeys(DEB_ARCH, ".deb"),
           **dict.fromkeys(WIN_CPU, "-setup.exe")}
# What Apple's technical note TN3127 asks of code signed with a Developer ID.
DEVELOPER_ID = ("=anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.6] exists"
                " and certificate leaf[field.1.2.840.113635.100.6.1.13] exists")
MIB = 1024 * 1024
# No room on the disk, none left for this person, or none for a file of this size.
FULL = (errno.ENOSPC, errno.EDQUOT, errno.EFBIG)
SLOTS = ("installed", "previous", "staged")
APPLICATIONS = Path("/Applications")
# Why nobody could be asked who built a file. None of these says that the proof is wrong.
UNASKED = ("gh_required", "gh_upgrade_required", "proof_unreachable")
# Files that another computer has checked and sent, in place of GitHub.
PARCEL = None


class Stop(Exception):
    """Only these fixed reason codes may leave the helper."""


def require(ok, reason):
    if not ok:
        raise Stop(reason)


def is_hex(value, length=64):
    return isinstance(value, str) and re.fullmatch(f"[0-9a-f]{{{length}}}", value)


def version(value):
    require(isinstance(value, str) and len(value) <= 63
            and re.fullmatch(r"(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)", value),
            "invalid_version")
    return tuple(map(int, value.split(".")))


def tag_version(tag):
    require(isinstance(tag, str) and tag.startswith("v"), "invalid_version")
    return version(tag[1:])


def mac_x64_host():
    # An x86 Python process under Rosetta can drive a native Apple silicon CLI.
    translated = ctypes.c_int()
    size = ctypes.c_size_t(ctypes.sizeof(translated))
    query = ctypes.CDLL(None, use_errno=True).sysctlbyname
    if query(b"sysctl.proc_translated", ctypes.byref(translated), ctypes.byref(size), None,
             ctypes.c_size_t(0)) != 0:
        return MAC_INTEL if ctypes.get_errno() == errno.ENOENT else None
    if size.value == ctypes.sizeof(translated):
        return {0: MAC_INTEL, 1: MAC}.get(translated.value)
    return None


def windows_host():
    # Python can be emulated or started with a minimal environment that omits
    # PROCESSOR_ARCHITECTURE. Ask Windows for the host machine directly.
    process, native = ctypes.c_ushort(), ctypes.c_ushort()
    query = ctypes.WinDLL("kernel32").IsWow64Process2
    if query(ctypes.c_void_p(-1), ctypes.byref(process), ctypes.byref(native)):
        return next((t for t, cpu in WIN_CPU.items() if cpu == native.value), None)
    return None


def host(kind="cli"):
    system = platform.system()
    if system == "Windows":
        try:
            return windows_host()
        except (AttributeError, OSError):
            return None
    arch = platform.machine().lower()
    arm = arch in ("arm64", "aarch64")
    if not arm and arch not in ("x86_64", "amd64"):
        return None
    if system == "Darwin":
        return MAC if arm else mac_x64_host()
    if system == "Linux":
        # Keep the release target names for older installers and managed state.
        # The standalone CLI is static; the desktop package still needs glibc.
        if kind == "desktop" and platform.libc_ver()[0] != "glibc":
            return None
        return LINUX_ARM if arm else LINUX
    return None


def names(kind, target, tag, source=False):
    tag_version(tag)
    cli = f"spool-{tag}-{target}" + (".exe" if target in WIN_CPU else "")
    app = f"Spool-{tag}-{target}{DESKTOP[target]}"
    asset = f"Spool-{tag}-source.tar.gz" if source else cli if kind == "cli" else app
    return asset, f"spool-{tag}.intoto.jsonl"


def unique(pairs):
    result = dict(pairs)
    require(len(result) == len(pairs), "invalid_metadata")
    return result


def parse(raw):
    try:
        return json.loads(raw, object_pairs_hook=unique)
    except (ValueError, RecursionError) as error:
        raise Stop("invalid_metadata") from error


class Redirects(HTTPRedirectHandler):
    def redirect_request(self, request, fp, code, msg, headers, url):
        parsed = urlsplit(url)
        require(parsed.scheme == "https" and parsed.netloc in {
            "github.com", "release-assets.githubusercontent.com", "objects.githubusercontent.com",
        }, "unexpected_redirect")
        return super().redirect_request(request, fp, code, msg, headers, url)


@functools.lru_cache(maxsize=None)
def trust():
    """Verify every certificate, without SSLKEYLOGFILE."""
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    context.load_default_certs()
    # Python from python.org comes to a Mac with no root certificates. Use the
    # set that macOS itself maintains, so a fresh computer can connect.
    if (
        sys.platform == "darwin"
        and not context.cert_store_stats()["x509_ca"]
        and not ssl.get_default_verify_paths().capath
    ):
        context.load_verify_locations("/etc/ssl/cert.pem")
    return context


def fetch(url, limit, file=None):
    # One extra byte distinguishes an exact fit from a longer download.
    limit = max(0, limit)
    if PARCEL:
        with (PARCEL["folder"] / url.rpartition("/")[2]).open("rb") as sent:
            while chunk := sent.read(min(MIB, limit + 1)):
                require(len(chunk) <= limit, "download_limit")
                file.write(chunk)
                limit -= len(chunk)
        return file.tell()
    # A slow line may take its time, but not one that stands still.
    deadline = time.monotonic() + 90
    request = Request(url, headers={"User-Agent": "Spool-public-release-check/1"})
    body = bytearray()
    total = 0
    try:
        with build_opener(ProxyHandler({}), HTTPSHandler(context=trust()), Redirects()).open(request, timeout=20) as response:
            require(response.status == 200, "network_error")
            # read() waits for the whole chunk, so a trickle would outlast the deadline.
            while chunk := response.read1(min(128 * 1024, limit - total + 1)):
                total += len(chunk)
                require(total <= limit, "download_limit")
                require(time.monotonic() < deadline, "network_error")
                if total // MIB > (total - len(chunk)) // MIB:
                    deadline = time.monotonic() + 90
                if file is None:
                    body.extend(chunk)
                else:
                    file.write(chunk)
            # read1() reports a connection closed too early as an ordinary end.
            require(file is not None or response.headers.get("Content-Length") in (None, str(total)),
                    "network_error")
    except HTTPError as error:
        if error.code == 404 and file is None and "/releases/" in url:
            return None
        raise Stop("rate_limited" if error.code in (403, 429) else "network_error") from error
    except (URLError, TimeoutError, OSError, http.client.HTTPException) as error:
        raise Stop("disk_full" if getattr(error, "errno", None) in FULL else "network_error") from error
    if file is not None:
        return total
    # Only a 404 says that a release is gone.
    data = parse(body)
    require(data is not None, "invalid_metadata")
    return data


@functools.lru_cache(maxsize=None)
def api(path):
    return fetch(f"https://api.github.com/repos/{REPO}{path}", 2 * MIB)


def published(kind, target, tag=None, source=False):
    """The newest release, or the one with this tag. None if it is not public."""
    if PARCEL:
        key = f"{kind} {tag or 'latest'}"
        rows = PARCEL.get("rows")
        require(isinstance(rows, dict), "invalid_metadata")
        require(key in rows, "not_sent")
        row = rows[key]
        require(row is None or isinstance(row, dict), "invalid_metadata")
        if row is not None:
            require(row.keys() == {"tag", "sha", "source", "asset", "asset_size", "bundle", "bundle_size"}
                    and row["source"] is False and is_hex(row["sha"], 40) and is_hex(row["asset"])
                    and is_hex(row["bundle"])
                    and type(row["asset_size"]) is int and 0 < row["asset_size"] <= 192 * MIB
                    and type(row["bundle_size"]) is int and 0 < row["bundle_size"] <= 2 * MIB,
                    "invalid_metadata")
            tag_version(row["tag"])
            require(tag is None or row["tag"] == tag, "tag_mismatch")
        return row
    wanted = tag
    try:
        repository = api("")
        require(repository.get("id") == REPO_ID and repository.get("full_name") == REPO
                and repository.get("private") is False and repository.get("default_branch") == "main",
                "unexpected_repository")
        release = api("/releases/" + (f"tags/{wanted}" if wanted else "latest"))
        if release is None:
            return None
        # A release that was withdrawn still says what somebody installed.
        require(release["draft"] is False and (wanted or release["prerelease"] is False)
                and release["published_at"], "not_stable")
        tag = release["tag_name"]
        tag_version(tag)
        require(wanted in (None, tag), "tag_mismatch")
        ref = api(f"/git/ref/tags/{tag}")
        require(ref["ref"] == f"refs/tags/{tag}", "tag_mismatch")
        obj = ref["object"]
        if obj["type"] == "tag":
            require(is_hex(obj["sha"], 40), "invalid_metadata")
            annotated = api("/git/tags/" + obj["sha"])
            require(annotated["tag"] == tag, "tag_mismatch")
            obj = annotated["object"]
        require(obj["type"] == "commit" and re.fullmatch("[0-9a-f]{40}", obj["sha"]),
                "tag_mismatch")
        row = {"tag": tag, "sha": obj["sha"], "source": source}
        for key, name in zip(("asset", "bundle"), names(kind, target, tag, source)):
            items = [a for a in release["assets"] if a["name"] == name]
            require(len(items) == 1 and items[0]["state"] == "uploaded", "asset_missing")
            item = items[0]
            maximum = (2 if key == "bundle" else 32 if source else 192) * MIB
            require(type(item["size"]) is int and 0 < item["size"] <= maximum, "download_limit")
            require(re.fullmatch("sha256:[a-f0-9]{64}", item["digest"] or ""), "digest_missing")
            row[key] = item["digest"][7:]
            row[key + "_size"] = item["size"]
        return row
    except (AttributeError, KeyError, TypeError) as error:
        raise Stop("invalid_metadata") from error


def regular(path):
    info = path.lstat()
    require(stat.S_ISREG(info.st_mode) and not reparse(info), "unsafe_file")
    return info


def reparse(info):
    return bool(getattr(info, "st_file_attributes", 0) & 0x400)


def digest(path):
    regular(path)
    result = hashlib.sha256()
    with path.open("rb") as file:
        for chunk in iter(lambda: file.read(4 * MIB), b""):
            result.update(chunk)
    return result.hexdigest()


def cache_matches(path, row, key):
    # Local builds and interrupted adoptions may have only a checksum.
    size = row.get(key + "_size")
    return (size is None or regular(path).st_size == size) and digest(path) == row[key]


def directory(path, create=False):
    if create:
        path.mkdir(mode=0o700, exist_ok=True)
    info = path.lstat()
    require(stat.S_ISDIR(info.st_mode) and not reparse(info), "unsafe_directory")


def tree(home, folder, create=False):
    # Outside the home folder only the folder itself is a matter of Spool.
    path = home if home in folder.parents else folder.parent
    for child in folder.relative_to(path).parts:
        path /= child
        if not create and not exists(path):
            return False
        directory(path, create)
    return True


def write(path, data):
    write_file(path, lambda file: file.write(json.dumps(data, separators=(",", ":")).encode("ascii")))


def write_file(path, fill):
    file = tempfile.NamedTemporaryFile(dir=path.parent, delete=False)
    try:
        with file:
            fill(file)
            file.flush()
            os.fsync(file.fileno())
        os.replace(file.name, path)
    finally:
        with contextlib.suppress(FileNotFoundError):
            Path(file.name).unlink()
    sync_dir(path.parent)


def sync_file(path):
    # Windows implements fsync via _commit. FlushFileBuffers needs write
    # access even when the producer has already closed the staged file.
    # Keep read-only access for signed Unix bundle contents.
    with path.open("r+b" if os.name == "nt" else "rb") as stream:
        os.fsync(stream.fileno())


def sync_dir(path):
    if os.name != "nt":
        descriptor = os.open(path, os.O_RDONLY)
        try:
            os.fsync(descriptor)
        finally:
            os.close(descriptor)


def execute(argv, reason, timeout=20, extra=None, codes=(0,), late=None, stderr=subprocess.DEVNULL):
    # No profile, provider variables or local GitHub credentials. The signed
    # bundle lets gh verify without a GitHub login or repository checkout.
    with tempfile.TemporaryDirectory(prefix="spool-verify-") as temp:
        env = {k: os.environ[k] for k in ("PATH", "SystemRoot", "WINDIR", "TEMP", "TMP")
               if k in os.environ}
        env.update(HOME=temp, USERPROFILE=temp, GH_CONFIG_DIR=temp, GH_HOST="github.com",
                   GH_PROMPT_DISABLED="1", GH_NO_UPDATE_NOTIFIER="1", GH_NO_EXTENSION_UPDATE_NOTIFIER="1")
        env.update(extra or {})
        try:
            with tempfile.TemporaryFile() as output:
                proc = subprocess.run(argv, env=env, cwd=temp, timeout=timeout, stdin=subprocess.DEVNULL,
                                      stdout=output, stderr=stderr)
                require(proc.returncode in codes and output.tell() <= 4 * MIB, reason)
                output.seek(0)
                return proc.returncode, output.read()
        except subprocess.TimeoutExpired as error:
            raise Stop(late or reason) from error
        except OSError as error:
            raise Stop(reason) from error


def github():
    """GitHub's command line. Nothing here is as strong a proof as what it checks."""
    # What the system itself starts, such as a service, has a short PATH.
    usual = "/opt/homebrew/bin", "/usr/local/bin", str(Path.home() / ".local/bin")
    program = shutil.which("gh") or shutil.which("gh", path=os.pathsep.join(usual))
    require(program and Path(program).is_absolute()
            and (os.name != "nt" or Path(program).suffix.lower() == ".exe"), "gh_required")
    _, info = execute([program, "--version"], "gh_required")
    found = re.match(rb"gh version ([0-9]+)\.([0-9]+)\.([0-9]+)", info)
    require(found and tuple(map(int, found.groups())) >= (2, 88, 1), "gh_upgrade_required")
    return program


def roots(program):
    """Stop with a word of its own if gh cannot get what it checks every proof against.

    It has an empty home here, so it fetches that each time. Without it, it ends with 1, as it
    does for a proof that is wrong."""
    code, said = execute([program, "attestation", "trusted-root"], "attestation_failed", timeout=60, codes=(0, 1),
                         late="proof_unreachable", stderr=subprocess.STDOUT)
    # It prints one after the other, first the one for public repositories, so a part is enough. And
    # one that says nothing or does not know this command is no excuse for a proof that it refused.
    require(code == 0 or not said or said.startswith((b"{", b"unknown ")), "proof_unreachable")


def verify(path, bundle, row):
    require(regular(path).st_size == row["asset_size"]
            and regular(bundle).st_size == row["bundle_size"]
            and digest(path) == row["asset"] and digest(bundle) == row["bundle"], "digest_mismatch")
    if PARCEL:
        return  # The computer that sent it has asked who built it.
    program = github()
    try:
        _, result = execute([
            program, "attestation", "verify", path, "--bundle", bundle, "--repo", REPO,
            "--signer-workflow", WORKFLOW, "--source-ref", "refs/heads/main",
            "--source-digest", row["sha"], "--deny-self-hosted-runners",
            "--predicate-type", PREDICATE, "--format", "json",
        ], "attestation_failed", timeout=60, late="proof_unreachable")
    except Stop as error:
        if str(error) == "attestation_failed":
            roots(program)
        raise
    valid = False
    try:
        attestations = parse(result)
        require(isinstance(attestations, list), "invalid_metadata")
        for attestation in attestations:
            statement = attestation["verificationResult"]["statement"]
            if statement["predicateType"] != PREDICATE:
                continue
            for subject in statement["subject"]:
                if (subject["name"] == path.name
                        and subject["digest"].get("sha256") == row["asset"]):
                    valid = True
    except (AttributeError, KeyError, TypeError) as error:
        raise Stop("invalid_metadata") from error
    require(valid, "subject_mismatch")
    require(digest(path) == row["asset"], "digest_mismatch")


def windows_signature(path, app, expected):
    powershell = Path(os.environ["SystemRoot"]) / "System32/WindowsPowerShell/v1.0/powershell.exe"
    script = (
        "$ErrorActionPreference='Stop';"
        "$s=Get-AuthenticodeSignature -LiteralPath $env:SPOOL_VERIFY_FILE;"
        "[Console]::WriteLine($s.Status.ToString());"
        "if ($env:SPOOL_VERIFY_APP -eq '1') {"
        "[Console]::WriteLine((Get-Item -LiteralPath $env:SPOOL_VERIFY_FILE).VersionInfo.ProductVersion)}"
    )
    # A cold Authenticode check exceeded the generic 20s subprocess budget
    # on Windows 11 ARM. Limit module discovery to the built-in cmdlets.
    _, body = execute(
        [powershell, "-NoProfile", "-NonInteractive", "-Command", script],
        "signature_check_failed", timeout=90,
        extra={"PSModulePath": str(powershell.parent / "Modules"),
               "SPOOL_VERIFY_FILE": str(path), "SPOOL_VERIFY_APP": "1" if app else "0"},
    )
    lines = body.decode("ascii").splitlines()
    require(lines and lines[0] in ("Valid", "NotSigned"), "invalid_os_signature")
    if app:
        require(len(lines) == 2 and lines[1] in (expected, expected + ".0"), "version_mismatch")


def mach_matches(stream, header, size, cpu):
    def thin(data, length):
        # mach_header_64: little-endian magic, CPU type, subtype, MH_EXECUTE.
        return (length >= 32 and len(data) >= 32
                and struct.unpack_from("<II4xI", data) == (0xFEEDFACF, cpu, 2))

    magic, count = struct.unpack_from(">II", header)
    if magic not in (0xCAFEBABE, 0xCAFEBABF):
        return thin(header, size)
    # A universal executable must contain the requested slice. Check its
    # thin header too, rather than trusting a CPU label in the fat table.
    row = struct.Struct(">IIIII" if magic == 0xCAFEBABE else ">IIQQII")
    start = 8 + count * row.size
    if not 1 <= count <= 32 or start > size:
        return False
    stream.seek(8)
    table = stream.read(count * row.size)
    if len(table) != count * row.size:
        return False
    found = False
    for arch, _, offset, length, *_ in row.iter_unpack(table):
        if offset < start or not length or offset + length > size:
            return False
        if arch == cpu:
            stream.seek(offset)
            if found or not thin(stream.read(32), length):
                return False
            found = True
    return found


def pe_matches(stream, header, size, cpu, *, nsis):
    offset, = struct.unpack_from("<I", header, 60)
    if header[:2] != b"MZ" or not 64 <= offset <= size - 26:
        return False
    stream.seek(offset)
    data = stream.read(26)
    if len(data) != 26:
        return False
    magic, machine, optional_size, flags, width = struct.unpack("<4sH14xHHH", data)
    if (magic != b"PE\0\0" or not flags & 2 or flags & 0x2000
            or optional_size < 2 or offset + 24 + optional_size > size):
        return False
    # NSIS may use an x86 launcher even for 64-bit payloads. Its own
    # machine field cannot establish the architecture of the installed app.
    if nsis and machine == 0x014C:
        return width == 0x10B
    return machine == cpu and width == 0x20B


def check_header(stream, target, size, *, nsis=False):
    # Shared with tests/desktop_bundle.py. A successful --version alone
    # could be an emulated executable with the wrong target label.
    require(target in DESKTOP and (not nsis or target in WIN_CPU), "unsupported_platform")
    header = stream.read(64)
    require(size >= 64 and len(header) == 64, "invalid_executable")
    if target in MAC_CPU:
        valid = mach_matches(stream, header, size, MAC_CPU[target])
    elif target in DEB_ARCH:
        # ELF64 little endian, ET_EXEC or PIE (ET_DYN).
        kind, machine = struct.unpack_from("<HH", header, 16)
        valid = (header[:7] == b"\x7fELF\x02\x01\x01" and kind in (2, 3)
                 and machine == (62 if target == LINUX else 183))
    else:
        valid = pe_matches(stream, header, size, WIN_CPU[target], nsis=nsis)
    require(valid, "invalid_executable")


def check_binary(path, target, *, nsis=False):
    regular(path)
    with path.open("rb") as stream:
        check_header(stream, target, os.fstat(stream.fileno()).st_size, nsis=nsis)


def mac_signature(path, *options):
    """Check a Mac signature and say whether a Developer ID made it or only a local build."""
    # codesign answers 3 when the signature is intact and just not from a Developer ID.
    code, _ = execute(["/usr/bin/codesign", "--verify", *options, "--strict", "-R", DEVELOPER_ID, path],
                      "invalid_os_signature", codes=(0, 3))
    return "local" if code else "developer_id"


def lasts(old, new):
    """Whether macOS takes the new program for the old one, so that what a person allowed it still holds."""
    _, said = execute(["/usr/bin/codesign", "-d", "-r-", old], "invalid_os_signature")
    needs = said.decode().partition("designated => ")[2].strip()
    require(needs, "invalid_os_signature")
    code, _ = execute(["/usr/bin/codesign", "--verify", *(["--deep"] if new.is_dir() else []), "--strict",
                       "-R", "=" + needs, new], "invalid_os_signature", codes=(0, 3))
    return code == 0


def approved(path):
    """Whether Apple notarized this app, so that macOS opens it without asking."""
    # spctl answers 3 when it looked and said no.
    code, _ = execute(["/usr/sbin/spctl", "--assess", "--type", "execute", path], "os_not_approved", codes=(0, 3))
    return code == 0


def check_cli(path, target, expected):
    check_binary(path, target)
    signature = None
    if target in MAC_CPU:
        signature = mac_signature(path)
    elif target in WIN_CPU:
        windows_signature(path, False, expected)
    _, body = execute([path, "--version"], "executable_check_failed", timeout=10)
    require(body.strip() == ("spool " + expected).encode("ascii"), "version_mismatch")
    return signature


def check_info(data, expected):
    try:
        info = plistlib.loads(data)
    except Exception as error:
        raise Stop("invalid_app") from error
    require(isinstance(info, dict)
            and info.get("CFBundleIdentifier") == "ai.ashlr.spool"
            and info.get("CFBundleExecutable") == "spool-desktop"
            and info.get("CFBundlePackageType") == "APPL"
            and info.get("CFBundleShortVersionString") == expected, "invalid_app")


def inspect_package(path, target, expected):
    require(target in DESKTOP, "unsupported_platform")
    if target in WIN_CPU:
        check_binary(path, target, nsis=True)
        windows_signature(path, True, expected)
    elif target in DEB_ARCH:
        for key, values in (("Package", ("spool", "spool-desktop")), ("Version", (expected,)),
                            ("Architecture", (DEB_ARCH[target],))):
            _, value = execute(["/usr/bin/dpkg-deb", "--field", path, key], "invalid_deb")
            require(value.removesuffix(b"\n") in (v.encode("ascii") for v in values), "invalid_deb")
    else:
        try:
            with zipfile.ZipFile(path) as package:
                entries = package.infolist()
                require(len(entries) <= 4096 and sum(i.file_size for i in entries) <= 512 * MIB,
                        "invalid_app")
                seen = set()
                for entry in entries:
                    name = entry.filename
                    pieces = name.rstrip("/").split("/")
                    mode = entry.external_attr >> 16
                    kind = stat.S_IFMT(mode)
                    require(pieces[0] == "Spool.app" and "\\" not in name and ":" not in name
                            and not {"..", ".", ""}.intersection(pieces) and name.casefold() not in seen
                            and kind in (0, stat.S_IFREG, stat.S_IFDIR)
                            # ditto restores these modes. No other user may change or borrow the app.
                            and not mode & 0o6022, "invalid_app")
                    seen.add(name.casefold())
                required = ["Spool.app/Contents/Info.plist", "Spool.app/Contents/MacOS/spool",
                            "Spool.app/Contents/MacOS/spool-desktop"]
                metadata, *binaries = map(package.getinfo, required)
                require(metadata.file_size < MIB, "invalid_app")
                check_info(package.read(metadata), expected)
                for binary in binaries:
                    with package.open(binary) as stream:
                        check_header(stream, target, binary.file_size)
        except (zipfile.BadZipFile, KeyError) as error:
            raise Stop("invalid_app") from error


def processes():
    """The program file of every process on a Mac that this person may look at."""
    if sys.platform != "darwin":
        return
    lib = ctypes.CDLL(None)
    ids = (ctypes.c_int * (lib.proc_listallpids(None, 0) + 256))()
    count = lib.proc_listallpids(ids, ctypes.sizeof(ids))
    require(count > 0, "processes_unknown")
    name = ctypes.create_string_buffer(4096)
    for number in ids[:count]:
        if lib.proc_pidpath(number, name, len(name)) > 0:
            yield Path(os.fsdecode(name.value))


def denied():
    """The word for a file that nobody may write. One `sudo spool` leaves root what Spool keeps here."""
    kept = Path.home() / ".local/share/spool/updates"
    ours = [path for path in (kept.parent, kept, kept / "auto.lock") if exists(path)]
    return "not_yours" if os.name != "nt" and not all(os.access(path, os.W_OK) for path in ours) else "destination_busy"


def in_use(path):
    """Whether this app is open. On Windows, whether anybody runs this program."""
    if os.name != "nt" or path.suffix == ".app":
        return path / "Contents/MacOS/spool-desktop" in processes()
    # Nobody may write to a program that runs there. An app is two of them.
    for file in {path, path.with_name(path.name.replace("-desktop", ""))}:
        with contextlib.suppress(FileNotFoundError):
            try:
                file.open("r+b").close()
            except PermissionError:
                return True
    return False


def mac_replace(source, destination, swap):
    # Darwin renamex_np supports a single atomic swap, including whole app
    # bundles. Fail closed if the volume cannot perform this operation.
    rename = ctypes.CDLL(None, use_errno=True).renamex_np
    rename.argtypes = [ctypes.c_char_p, ctypes.c_char_p, ctypes.c_uint]
    rename.restype = ctypes.c_int
    flag = 0x2 if swap else 0x4  # RENAME_SWAP or RENAME_EXCL
    require(rename(os.fsencode(source), os.fsencode(destination), flag) == 0, "swap_failed")


def room(folder, row):
    # An app takes about three times its download once it is unpacked.
    require(shutil.disk_usage(folder).free > 4 * row["asset_size"] + 256 * MIB, "disk_full")


@contextlib.contextmanager
def exclusive(path, wait=0):
    if exists(path):
        regular(path)
    end = time.monotonic() + wait
    with path.open("a+b") as lock:
        while True:
            try:
                if os.name == "nt":
                    import msvcrt
                    lock.seek(0)
                    msvcrt.locking(lock.fileno(), msvcrt.LK_NBLCK, 1)
                else:
                    import fcntl
                    fcntl.flock(lock.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)
                break
            except OSError as error:
                if time.monotonic() >= end:
                    raise Stop("update_busy") from error
                time.sleep(0.2)
        yield


def broken_off(folder):
    """Remove what somebody began to write here more than a day ago. Such a file never got its own name."""
    for path in list(folder.iterdir()):
        if not re.fullmatch("tmp[a-z0-9_]{8}", path.name):
            continue
        with contextlib.suppress(Stop, OSError):
            info = path.lstat()
            if info.st_mtime > time.time() - 86400:
                continue
            if stat.S_ISDIR(info.st_mode):
                directory(path)
                shutil.rmtree(path)
            else:
                regular(path)
                path.unlink()


def owned(info, executable=False):
    if os.name != "nt":
        require(info.st_uid == os.getuid() and not info.st_mode & 0o022
                and (not executable or info.st_mode & 0o100), "unsafe_file")


def fingerprint(path, *, private=False):
    if not exists(path):
        return None
    if not path.is_dir():
        return digest(path)
    directory(path)
    if private:
        owned(path.lstat())
    result = hashlib.sha256()
    count = 0
    size = 0
    def walk(folder):
        nonlocal count, size
        for child in sorted(folder.iterdir()):
            count += 1
            require(count <= 4096, "invalid_app")
            result.update(os.fsencode(child.relative_to(path)) + b"\x00")
            if private:
                owned(child.lstat())
            if child.is_dir():
                directory(child)
                result.update(b"D")
                walk(child)
            else:
                info = regular(child)
                size += info.st_size
                require(size <= 512 * MIB, "invalid_app")
                result.update(f"F{info.st_mode & 0o111}:{digest(child)}".encode("ascii"))
    walk(path)
    return result.hexdigest()


def local_payload(path, desktop):
    binaries = (path / "Contents/MacOS/spool", path / "Contents/MacOS/spool-desktop") if desktop else (path,)
    for binary in binaries:
        info = regular(binary)
        require(0 < info.st_size <= 192 * MIB, "invalid_executable")
        owned(info, executable=True)
    return fingerprint(path, private=True)


def sync_app(folder):
    for path in folder.iterdir():
        if path.is_dir():
            directory(path)
            sync_app(path)
        else:
            regular(path)
            sync_file(path)
    sync_dir(folder)


def probe(path, kind, target, tag, *, development=False):
    app = None
    if kind == "desktop":
        directory(path)
        check_info((path / "Contents/Info.plist").read_bytes(), tag[1:])
        check_binary(path / "Contents/MacOS/spool-desktop", target)
        app = mac_signature(path, "--deep")
        # Local builds are never launched here. macOS controls the user's launch.
        require(development or approved(path), "os_not_approved")
        path = path / "Contents/MacOS/spool"
    engine = check_cli(path, target, tag[1:])
    return app or engine


class Installer:
    def __init__(self, home, kind, target, current, destination=None):
        self.home = home
        self.kind = kind
        self.target = target
        self.current = current
        local = self.home / ".local/share/spool"
        self.base = local / "updates" / kind
        self.destination = None
        if kind == "cli":
            self.destination = local / "bin" / ("spool.exe" if target in WIN_CPU else "spool")
        elif target in MAC_CPU:
            self.destination = home / "Applications/Spool.app"
        if destination not in (None, self.destination):
            # Everyone has a record of their own. The managed ones keep theirs.
            self.destination = destination
            name = hashlib.sha256(os.fsencode(destination)).hexdigest()[:16]
            self.base = self.base.with_name(f"{kind}-{name}")
        self.record = self.base / "state.json"
        self.state = {"version": 1, "target": target, "kind": kind, "pending": None, **dict.fromkeys(SLOTS)}
        self.managed = False
        self.newest = None
        self.signature = None
        self.lasting = True

    def probe(self, path, tag, **options):
        self.signature = probe(path, self.kind, self.target, tag, **options)

    def result(self, status, row=None, path=None, verified=False, reason=None):
        def label(item):
            return item["tag"][1:] if item else None
        source = bool(row and row.get("source"))
        adopted = bool(row and row.get("adopted"))
        asset = self.paths(row)[0].name if adopted else (
            names(self.kind, self.target, row["tag"], source)[0] if row else None)
        return {
            "version": 1, "status": status, "kind": self.kind, "target": self.target,
            "current": self.current, "latest": label(self.newest),
            "tag": row["tag"] if row else None, "sha": row.get("sha") if row else None,
            "asset": asset,
            "path": str(path) if path else None, "verified": verified and not adopted, "reason": reason,
            "source": source, "adopted": adopted, "signature": self.signature,
            "source_sha256": row["asset"] if source else None,
            "local_sha256": row.get("local") if row else None,
            "installed_sha": (self.state["installed"] or {}).get("sha"),
            "installed_sha256": self.state["installed"]["payload"] if self.managed else None,
            "installed_adopted": bool(self.managed and self.state["installed"].get("adopted")),
            "installed_source": bool((self.state["installed"] or {}).get("source")),
            "staged_sha": (self.state["staged"] or {}).get("sha"),
            "destination": str(self.destination) if self.destination else None,
            "managed": self.managed, "pending": self.state["pending"] is not None,
            **{key: label(self.state[key]) for key in SLOTS},
        }

    def tree(self, folder, create=False):
        return tree(self.home, folder, create)

    def load(self):
        if not self.tree(self.base) or not exists(self.record):
            require(not any(self.state[k] for k in (*SLOTS, "pending")), "state_changed")
            return
        require(regular(self.record).st_size <= 16384, "invalid_state")
        data = parse(self.record.read_bytes())
        require(isinstance(data, dict) and data.keys() == self.state.keys() and data["version"] == 1
                and data["kind"] == self.kind, "invalid_state")
        try:
            for key in SLOTS:
                row = data[key]
                if row is None:
                    continue
                require(isinstance(row, dict), "invalid_state")
                tag_version(row["tag"])
                adopted = row.get("adopted", False)
                source = row.get("source", False)
                require(type(adopted) is bool and type(source) is bool and is_hex(row["slot"], 32)
                        and type(row["asset_size"]) is int and 0 < row["asset_size"] <= 192 * MIB
                        and is_hex(row["asset"]) and (key == "staged" or is_hex(row["payload"])), "invalid_state")
                if self.kind == "desktop" and key != "staged":
                    require(is_hex(row["engine_sha256"]) and is_hex(row["desktop_sha256"]), "invalid_state")
                if adopted:
                    require(not source and key != "staged" and self.destination and row["local"] == row["asset"]
                            and "sha" not in row and "bundle" not in row, "invalid_state")
                    continue
                require(is_hex(row["sha"], 40) and is_hex(row["bundle"])
                        and type(row["bundle_size"]) is int and 0 < row["bundle_size"] <= 2 * MIB, "invalid_state")
                if source:
                    require(self.kind == "desktop" and self.target == MAC and is_hex(row["local"]), "invalid_state")
            pending = data["pending"]
            if pending is not None:
                require(isinstance(pending, dict) and self.destination
                        and is_hex(pending["slot"], 32) and is_hex(pending["payload"]), "invalid_state")
                if "local_slot" in pending:
                    require((not data["installed"] or data["installed"].get("adopted"))
                            and is_hex(pending["local_slot"], 32) and is_hex(pending["local_asset"]), "invalid_state")
        except (KeyError, TypeError) as error:
            raise Stop("invalid_state") from error
        require(data["target"] == self.target, "other_computer")
        self.state = data
        active = data["installed"]
        self.managed = bool(active and self.destination and self.tree(self.destination.parent)
                            and fingerprint(self.destination) == active["payload"])

    def save(self, **updates):
        data = {**self.state, **updates}
        write(self.record, data)
        self.state = data

    def paths(self, row):
        folder = self.base / ("cache-" + row["slot"])
        if row.get("adopted"):
            return folder / (self.destination.name + (".zip" if self.kind == "desktop" else "")), None
        return tuple(folder / name for name in names(self.kind, self.target, row["tag"], row.get("source")))

    def package(self, row):
        asset = self.paths(row)[0]
        return asset.with_name("Spool.app.zip") if row.get("source") else asset

    def cached(self, row):
        asset, bundle = self.paths(row)
        files = [(asset, "asset"), (bundle, "bundle")]
        if row.get("source"):
            files.append((self.package(row), "local"))
        return files

    def staged_for(self, number):
        row = self.state["staged"]
        if row and row["tag"] == "v" + number and all(exists(path) for path, _ in self.cached(row)):
            return row
        return None

    def discard(self, row):
        if not row or any(self.state[k] and self.state[k]["slot"] == row["slot"] for k in SLOTS):
            return
        asset = self.paths(row)[0]
        with contextlib.suppress(OSError, Stop):
            directory(asset.parent)
            for path, key in self.cached(row):
                if path and cache_matches(path, row, key):
                    path.unlink()
            asset.parent.rmdir()

    def stage(self, row):
        old = self.state["staged"]
        fresh = True
        if old and all(old.get(key) == value for key, value in row.items()):
            # Intact files of this exact release need no second download or build.
            with contextlib.suppress(OSError, Stop):
                directory(self.paths(old)[0].parent)
                fresh = not all(cache_matches(path, old, key) for path, key in self.cached(old))
        row = {**row, "slot": uuid.uuid4().hex} if fresh else old
        asset, bundle = self.paths(row)
        if fresh:
            room(self.base, row)
            asset.parent.mkdir(mode=0o700)
        try:
            for file, key in ((asset, "asset"), (bundle, "bundle")) if fresh else ():
                url = f"https://github.com/{REPO}/releases/download/{row['tag']}/{file.name}"
                with file.open("xb") as out:
                    size = row[key + "_size"]
                    # A line that broke off can end like a whole file.
                    require(fetch(url, size, out) == size, "network_error")
                    out.flush()
                    os.fsync(out.fileno())
            verify(asset, bundle, row)
            package = self.package(row)
            if row.get("source"):
                if fresh:
                    row["local"] = SourceBuild.build(self.home, asset, row, package)
                require(digest(package) == row["local"], "digest_mismatch")
                sync_file(package)
                self.check_local_package(package, row["tag"])
            if self.kind == "cli":
                asset.chmod(0o700)
                self.probe(asset, row["tag"])
            elif not row.get("source"):
                inspect_package(asset, self.target, row["tag"][1:])
            require(digest(asset) == row["asset"], "digest_mismatch")
            sync_dir(asset.parent)
            if fresh:
                self.save(staged=row)
                self.discard(old)
        finally:
            if self.state["staged"] != row:
                shutil.rmtree(asset.parent, ignore_errors=True)
        status = "staged" if self.destination else "manual"
        return self.result(status, row, package, verified=True)

    def register(self, row):
        """Take in what a person installed, if it is an untouched copy of this release.

        That needs the files of the release. They are also the way back later."""
        if self.kind == "cli" and digest(self.destination) != row["asset"]:
            return False
        self.stage(row)
        row = self.state["staged"]
        payload = row["asset"]
        if self.kind == "desktop":
            payload = self.check_local_package(self.package(row), row["tag"])
            nested = self.destination / "Contents/MacOS"
            row = dict(row, engine_sha256=digest(nested / "spool"), desktop_sha256=digest(nested / "spool-desktop"))
        before = [self.state[key] for key in ("installed", "previous")]
        self.managed = payload == fingerprint(self.destination)
        self.save(staged=None, **(dict(installed=dict(row, payload=payload), previous=None) if self.managed else {}))
        for old in (row, *before):
            self.discard(old)
        return self.managed

    def check_local_package(self, package, tag, expected=None, development=True, old=None):
        inspect_package(package, self.target, tag[1:])
        with tempfile.TemporaryDirectory(dir=package.parent) as tmp:
            output = Path(tmp)
            execute(["/usr/bin/ditto", "-x", "-k", package, output], "invalid_app")
            path = output / "Spool.app"
            payload = fingerprint(path)
            require(expected is None or payload == expected, "digest_mismatch")
            self.probe(path, tag, development=development)
            if old:
                self.lasting = lasts(old, path)
            require(payload == fingerprint(path), "digest_mismatch")
            return payload

    def local_cache(self, row):
        asset, _ = self.paths(row)
        require(exists(asset.parent), "missing_local_cache")
        directory(asset.parent)
        owned(asset.parent.lstat())
        require(exists(asset) and regular(asset).st_size == row["asset_size"]
                and digest(asset) == row["asset"], "digest_mismatch")
        owned(regular(asset), executable=self.kind == "cli")
        return asset

    def rollback_ready(self, active):
        # A matching destination alone cannot guarantee a usable rollback.
        backup = self.local_cache(active)
        if self.kind == "desktop":
            folder = self.destination / "Contents/MacOS"
            require(digest(folder / "spool") == active["engine_sha256"]
                    and digest(folder / "spool-desktop") == active["desktop_sha256"],
                    "destination_changed")
            self.check_local_package(backup, active["tag"], active["payload"])
        else:
            require(active["asset"] == active["payload"], "digest_mismatch")
            self.probe(backup, active["tag"], development=True)

    def adopt(self, running, checksum, desktop_checksum, *, replace=None):
        # Only register a trusted executable already running for the operator.
        # The Rust caller supplies its own canonical path and byte identity.
        # Never infer trust from an unrelated file found at the destination.
        tag = "v" + self.current
        app = self.kind == "desktop"
        path = self.destination
        active = self.state["installed"]
        if replace is None:
            require(not active, "already_managed")
        else:
            require(active and active.get("adopted"), "not_adopted")
            # An older staged release can no longer be installed, so it must not block this.
            staged = self.state["staged"]
            require(not staged or tag_version(tag) > tag_version(staged["tag"]), "update_staged")
            require(self.managed and active["payload"] == replace, "destination_changed")
            require(tag_version(tag) > tag_version(active["tag"]), "version_not_newer")
            if app:
                require(not in_use(path), "desktop_running")
            require(local_payload(path, app) == replace, "destination_changed")
        existing = self.tree(path.parent) and exists(path)
        require(running and checksum and re.fullmatch("[0-9a-f]{64}", checksum),
                "missing_executable_identity")
        binary = Path(running)
        require(binary.is_absolute() and binary.resolve(strict=True) == binary
                and digest(binary) == checksum, "identity_mismatch")
        owned(regular(binary))
        source = binary
        if app:
            require(len(binary.parents) >= 3, "identity_mismatch")
            source = binary.parents[2]
            require(existing and (source == path if replace is None else source.name == "Spool.app")
                    and binary == source / "Contents/MacOS/spool" and desktop_checksum
                    and digest(binary.with_name("spool-desktop")) == desktop_checksum,
                    "identity_mismatch")
        else:
            require(not desktop_checksum, "invalid_arguments")
            require(replace is not None or not existing or digest(path) == checksum, "destination_changed")
        if replace is not None:
            require(existing and not source.samefile(path) and not source.is_relative_to(path)
                    and not source.is_relative_to(self.base), "identity_mismatch")

            def trusted_source():
                payload = local_payload(source, app)
                require((digest(binary) if app else payload) == checksum
                        and (not app or digest(binary.with_name("spool-desktop")) == desktop_checksum),
                        "identity_mismatch")
                return payload

            original = trusted_source()
            require(original != replace, "identity_mismatch")
            self.rollback_ready(active)
            require(trusted_source() == original, "identity_mismatch")
        else:
            original = fingerprint(path) if app else checksum
        self.probe(source, tag, development=True)
        row = {"tag": tag, "slot": uuid.uuid4().hex, "adopted": True}
        asset, _ = self.paths(row)
        asset.parent.mkdir(mode=0o700)
        try:
            if app:
                execute(["/usr/bin/ditto", "-c", "-k", "--keepParent", source, asset], "invalid_app")
                require(self.check_local_package(asset, tag, original) == original, "digest_mismatch")
            else:
                shutil.copyfile(binary, asset)
                asset.chmod(0o700)
                require(digest(asset) == checksum, "digest_mismatch")
            size = regular(asset).st_size
            require(0 < size <= 192 * MIB, "download_limit")
            row.update(asset_size=size, asset=digest(asset) if app else checksum)
            row["local"] = row["asset"]
            sync_file(asset)
            sync_dir(asset.parent)
            if replace is not None:
                row["payload"] = original

                def recheck():
                    require(trusted_source() == original, "identity_mismatch")
                    self.local_cache(active)
                    self.local_cache(row)

                recheck()
                return self.activate(row, False, replacement=recheck)
            if not existing:
                return self.activate(row, False)
            require(original == fingerprint(path), "destination_changed")
            row["payload"] = original
            if app:
                row.update(engine_sha256=checksum, desktop_sha256=desktop_checksum)
            staged = self.state["staged"]
            keep = staged if staged and tag_version(staged["tag"]) > tag_version(row["tag"]) else None
            self.save(installed=row, staged=keep)
            self.discard(staged)
            self.managed = True
            return self.result("adopted", row, path)
        finally:
            if not self.state["pending"] and (self.state["installed"] or {}).get("slot") != row["slot"]:
                shutil.rmtree(asset.parent, ignore_errors=True)

    def transaction(self, slot):
        return self.destination.parent / (".spool-update-" + slot)

    def recover(self, undo=False):
        pending = self.state["pending"]
        active = self.state["installed"]
        if pending is None:
            return self.result("ready", active)
        path = self.destination
        self.tree(path.parent)
        folder = self.transaction(pending["slot"])
        old = active["payload"] if active else None
        actual = fingerprint(path)
        left, done = active, {}
        back = self.state["previous"] if pending.get("back") and not undo else None
        if back and actual == back["payload"]:
            # A person went back, and that version is in its place and whole. Only the note is missing.
            active, done = back, {"installed": back, "previous": None}
        elif actual != old:
            # An interrupted journal write can leave no folder, but then
            # the destination never changed and needs nothing from it.
            require(actual == pending["payload"] and exists(folder), "recovery_conflict")
            directory(folder)
            if self.kind == "desktop":
                require(not in_use(path), "desktop_running")
            if old is None:
                # Initial installation has no previous executable to restore.
                backup = folder / "unconfirmed"
                require(not exists(backup), "recovery_conflict")
                path.rename(backup)
            else:
                backup = folder / ("Spool.app" if self.kind == "desktop" else "previous")
                require(fingerprint(backup) == old, "recovery_conflict")
                if self.kind == "desktop":
                    mac_replace(backup, path, True)
                else:
                    os.replace(backup, path)
            sync_dir(path.parent)
        require(fingerprint(path) == (active["payload"] if active else None), "recovery_conflict")
        self.save(pending=None, **done)
        self.discard(left)
        self.managed = active is not None
        if "local_slot" in pending:
            self.discard({"adopted": True, "slot": pending["local_slot"], "asset": pending["local_asset"]})
        # A crashed transaction may contain unfamiliar files. Only remove
        # known leftovers whose identity still matches the journal.
        with contextlib.suppress(OSError, Stop):
            directory(folder)
            for name in ("Spool.app", "spool", "spool.exe", "unconfirmed", "previous"):
                child = folder / name
                if exists(child) and fingerprint(child) in (old, pending["payload"]):
                    if child.is_dir():
                        shutil.rmtree(child)
                    else:
                        child.unlink()
            folder.rmdir()
        return self.result("recovered", active, path if active else None, verified=self.managed)

    def activate(self, row, rollback, *, replacement=None):
        asset, bundle = self.paths(row)
        directory(asset.parent)
        adopted = bool(row.get("adopted"))
        if adopted:
            require(regular(asset).st_size == row["asset_size"] and digest(asset) == row["asset"],
                    "digest_mismatch")
        else:
            try:
                verify(asset, bundle, row)
            except Stop as error:
                # What is not adopted was proven before it came into the record, and has the size and the
                # checksum from there. A way back has to be open without a network, so that is enough
                # where nobody can be asked again. What is new always needs its proof.
                require(rollback and str(error) in UNASKED, str(error))
        if row.get("source"):
            asset = self.package(row)
            require(digest(asset) == row["local"], "digest_mismatch")
        path = self.destination
        if not path:
            return self.result("manual", row, asset, verified=True)
        app = self.kind == "desktop"
        if app and in_use(path):
            require(replacement is None and not rollback, "desktop_running")
            return self.result("staged", row, asset, verified=True, reason="desktop_running")
        old = self.state["installed"]
        expected = old["payload"] if old else None

        def measure(path):
            return local_payload(path, app) if replacement else fingerprint(path)

        self.tree(path.parent, create=True)
        require(old or not exists(path), "destination_changed")
        require(measure(path) == expected, "destination_changed")
        # Whoever already opened an app that Apple did not notarize gets the next
        # one too, because an app that stays old is less safe. GitHub still vouches
        # for it. Such an app never replaces an approved one.
        local = bool(adopted or row.get("source") or app and old and not approved(path))
        slot = uuid.uuid4().hex
        folder = self.transaction(slot)
        room(path.parent, row)
        folder.mkdir(mode=0o700)
        candidate = folder / ("Spool.app" if app else path.name)
        try:
            if app:
                inspect_package(asset, self.target, row["tag"][1:])
                execute(["/usr/bin/ditto", "-x", "-k", asset, folder], "invalid_app")
            else:
                shutil.copy2(asset, candidate)
                # Whoever could start the old one can start the new one. Nobody else may write to it.
                candidate.chmod(0o700 | (path.stat().st_mode & 0o055 if old else 0))
                sync_file(candidate)
                if old:
                    os.link(path, folder / "previous")
            payload = measure(candidate)
            require(payload and (app or payload == row["asset"])
                    and (not (rollback or replacement) or payload == row["payload"]), "digest_mismatch")
            self.probe(candidate, row["tag"], development=local)
            if app:
                sync_app(candidate)
            sync_dir(folder)
            sync_dir(path.parent)
            # The old receipt stays active until the replacement passes at
            # its final path. Interruption always recovers the prior state.
            pending = {"slot": slot, "payload": payload}
            if rollback:
                pending["back"] = True
            if adopted and not rollback:
                pending.update(local_slot=row["slot"], local_asset=row["asset"])
            self.save(pending=pending)
            if replacement:
                replacement()
            require(measure(path) == expected and measure(candidate) == payload,
                    "destination_changed")
            if app:
                require(not in_use(path), "desktop_running")
                mac_replace(candidate, path, bool(old))
            elif old:
                os.replace(candidate, path)
            else:
                os.link(candidate, path)
            sync_dir(path.parent)
            require(measure(path) == payload, "destination_changed")
            self.probe(path, row["tag"], development=local)
            if replacement:
                replacement()
            require(measure(path) == payload, "digest_mismatch")
            previous = self.state["previous"]
            staged = self.state["staged"]
            installed = dict(row, payload=payload)
            if app:
                # A confirmed desktop exit can compare the paired executables
                # before handing a staged update to an independent process.
                nested = path / "Contents/MacOS"
                installed.update(engine_sha256=digest(nested / "spool"),
                                 desktop_sha256=digest(nested / "spool-desktop"))
            self.save(installed=installed, previous=None if rollback else old, pending=None,
                      # Keep a staged release only if it can still be installed later.
                      staged=staged if rollback or adopted and not replacement
                      and staged and tag_version(staged["tag"]) > tag_version(row["tag"]) else None)
            self.managed = True
            self.discard(old if rollback else previous)
            self.discard(staged)
            status = "rolled_back" if rollback else "adopted" if adopted else "installed"
            return self.result(status, installed, path, verified=True)
        except Exception:
            if self.state["pending"]:
                self.recover(undo=True)
            raise
        finally:
            if not self.state["pending"]:
                shutil.rmtree(folder, ignore_errors=True)

    def upgrades(self, tag):
        # A newly upgraded sidecar may be finishing a staged CLI update
        # after a crash. Compare each managed target to its own version.
        proposed, active = tag_version(tag), self.state["installed"]
        return proposed >= version(self.current) and (not active or proposed > tag_version(active["tag"]))

    def run(self, action, tag, *, source=False, running=None, checksum=None, desktop_checksum=None,
            expect_installed=None, failed=False, state=None):
        version(self.current)
        require(self.kind in ("cli", "desktop"), "invalid_arguments")
        require(tag is None or action in ("stage", "install", "build"), "invalid_arguments")
        require(not source or action == "install", "invalid_arguments")
        require(not (checksum or desktop_checksum) or action in ("adopt", "replace-local"), "invalid_arguments")
        if action == "replace-local":
            require(is_hex(expect_installed), "invalid_arguments")
            require(self.destination and self.target in DESKTOP, "unsupported_platform")
        else:
            require(expect_installed is None, "invalid_arguments")
        if action == "build" or source:
            require(self.kind == "desktop", "invalid_arguments")
            require(tag is not None, "tag_required")
            if self.target != MAC:
                return self.result("unsupported", reason="unsupported_platform")
        if action == "adopt" and not self.destination:
            return self.result("unsupported", reason="unsupported_platform")
        if tag is not None:
            tag_version(tag)
        if self.target not in DESKTOP or (self.target in DEB_ARCH and self.kind == "desktop"
                                          and not Path("/usr/bin/dpkg-deb").is_file()):
            return self.result("unsupported", reason="unsupported_platform")
        self.load()
        if action == "status":
            staged = self.state["staged"]
            path = self.package(staged) if staged else self.destination if self.managed else None
            return self.result("ready", staged or self.state["installed"], path)
        if action == "recover" and not self.state["pending"]:
            return self.result("ready", self.state["installed"])
        if action != "recover":
            require(self.state["pending"] is None, "recovery_required")
        if action == "install":
            require(tag is not None, "tag_required")
        elif action in ("stage", "check", "build"):
            self.newest = published(self.kind, self.target, source=action == "build")
            if self.newest is None:
                return self.result("no_release")
            require(tag is None or tag == self.newest["tag"], "tag_mismatch")
            newer = self.upgrades(self.newest["tag"])
            if action == "check":
                # The running version may be staged as a first installation, but it is no update.
                newer = newer and (self.state["installed"] or self.newest["tag"] != "v" + self.current)
                return self.result("available" if newer else "current", self.newest)
            require(newer, "version_not_newer")
        if action == "replace-local":
            require(self.state["installed"] and self.state["installed"].get("adopted"), "not_adopted")
        elif action in ("stage", "build", "adopt"):
            self.tree(self.base, create=True)
        else:
            require(self.tree(self.base), "no_previous" if action == "rollback" else "not_staged")
        with exclusive(self.base / "lock"):
            self.load()
            if action == "recover":
                return self.recover()
            require(self.state["pending"] is None, "recovery_required")
            if action in ("adopt", "replace-local"):
                return self.adopt(running, checksum, desktop_checksum, replace=expect_installed)
            if action == "rollback":
                require(self.destination and self.state["previous"], "no_previous")
                require(not in_use(self.destination),
                        "desktop_running" if self.kind == "desktop" else "destination_busy")
                left, back = (self.state[key]["tag"][1:] for key in ("installed", "previous"))
                keeper = Keeper(self.home, self.target, state=state)
                # Nobody has an app if the new one did not open, so that waits for no agent.
                with contextlib.nullcontext() if failed else keeper.rest(keeper.BRIEF, "end_work"):
                    # Written first, so that no pass by itself undoes what a person chose.
                    before = keeper.hold(self.destination, back, left, "did_not_open" if failed else None)
                    try:
                        return self.activate(self.state["previous"], True)
                    except Exception:
                        keeper.hold(self.destination, left, *before)
                        raise
            if action == "install":
                row = self.state["staged"]
                require(row, "not_staged")
                require(row["tag"] == tag, "tag_mismatch")
                require(source == row.get("source", False), "source_mode_mismatch")
            else:
                require(action in ("stage", "build"), "invalid_arguments")
                row = self.newest
            require(self.upgrades(row["tag"]), "version_not_newer")
            if action in ("stage", "build"):
                return self.stage(row)
            return self.activate(row, False)


def here(kind, path, target):
    """The version of the Spool at this place. None for anything else."""
    with contextlib.suppress(Exception):
        if kind == "desktop" and target in MAC_CPU:
            data = (path / "Contents/Info.plist").read_bytes()
            found = plistlib.loads(data)["CFBundleShortVersionString"]
            check_info(data, found)
            # That file says nothing about the chip.
            check_binary(path / "Contents/MacOS/spool-desktop", target)
        else:
            path = path.with_name("spool" + path.suffix) if kind == "desktop" else path
            check_binary(path, target)
            _, body = execute([path, "--version"], "executable_check_failed", timeout=10)
            found = re.fullmatch("spool (.*)", body.decode("ascii").strip())[1]
        version(found)
        return found
    return None


def other_chip(kind, path, target):
    """The version of a Spool here that is made for another chip of this system.

    A Mac with an Apple chip runs what an Intel Mac left behind, and Windows for Arm does the same."""
    chips = next((group for group in (MAC_CPU, WIN_CPU, DEB_ARCH) if target in group), ())
    return next(filter(None, (here(kind, path, other) for other in chips if other != target)), None)


def around(program):
    """The app that this program is a part of."""
    if program.parts[-3:-1] == ("Contents", "MacOS"):
        return program.parents[2]
    shell = program.with_name("spool-desktop" + program.suffix)
    return shell if shell.is_file() else None


def because(error):
    """One word for it, as what the system says can hold a path."""
    if isinstance(error, Stop):
        return str(error)
    return ("destination_busy" if isinstance(error, PermissionError)
            else "disk_full" if error.errno in FULL else "invalid_or_unavailable")


def registry_identity(info):
    # Windows lstat and fstat may report different ctime meanings. Compare
    # handle ctime only to another handle reading, and path ctime to path ctime.
    require(info.st_ino != 0, "unsafe_file")
    return info.st_dev, info.st_ino


def registry_stamp(info):
    return (*registry_identity(info), info.st_mode, reparse(info), info.st_nlink,
            info.st_size, info.st_mtime_ns, info.st_ctime_ns)


def factory_states(registry):
    """Discover leases without confusing an unknown registration with idle work."""
    try:
        # An absent registry is normal. Both directory aliases and unreadable
        # directories are unknown; glob can silently omit the latter.
        parent = registry.parent.lstat()
        require(stat.S_ISDIR(parent.st_mode) and not reparse(parent), "unsafe_settings")
        before = registry.lstat()
    except FileNotFoundError:
        return set()
    require(stat.S_ISDIR(before.st_mode) and not reparse(before), "unsafe_settings")
    states = set()
    with contextlib.ExitStack() as stack:
        folder = None
        if os.name == "posix":
            folder = os.open(registry, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
            stack.callback(os.close, folder)
            require(registry_identity(os.fstat(folder)) == registry_identity(before), "unsafe_directory")
        def names():
            return sorted(os.listdir(folder if folder is not None else registry))
        initial = names()
        for name in initial:
            if not name.endswith(".json"):
                continue
            path = registry / name
            info = regular(path)
            require(info.st_nlink == 1 and info.st_size <= MIB, "unsafe_file")
            flags = os.O_RDONLY | getattr(os, "O_BINARY", 0)
            if folder is not None:
                flags |= os.O_NOFOLLOW | os.O_NONBLOCK
            fd = os.open(name if folder is not None else path, flags, dir_fd=folder)
            with os.fdopen(fd, "rb") as stream:
                opened = os.fstat(stream.fileno())
                require(stat.S_ISREG(opened.st_mode) and not reparse(opened)
                        and opened.st_nlink == 1
                        and registry_identity(opened) == registry_identity(info)
                        and opened.st_size == info.st_size
                        and opened.st_mtime_ns == info.st_mtime_ns, "unsafe_file")
                raw = stream.read(MIB + 1)
                require(len(raw) == opened.st_size
                        and registry_stamp(os.fstat(stream.fileno())) == registry_stamp(opened)
                        and registry_stamp(regular(path)) == registry_stamp(info), "unsafe_file")
            pool = parse(raw)["pool"]
            require(isinstance(pool, str) and "\0" not in pool, "invalid_metadata")
            pool = Path(pool)
            require(pool.is_absolute() and ".." not in pool.parts, "invalid_metadata")
            states.add(pool.with_name(".spool"))
        require(names() == initial and registry_stamp(registry.lstat()) == registry_stamp(before),
                "unsafe_directory")
        final_parent = registry.parent.lstat()
        require(stat.S_ISDIR(final_parent.st_mode) and not reparse(final_parent)
                and registry_identity(final_parent) == registry_identity(parent), "unsafe_directory")
    return states


class Keeper:
    """Keeps what a person installed at the newest release, without being asked.

    Only an untouched copy of a release is replaced, and only by a newer one with
    the same proof. All this is about one person on one computer, so every app,
    service and command line there shares one record and one lock.
    """
    EVERY = 6 * 3600
    # What is short may end first.
    BRIEF = 10
    # So long the copies of a program stay after it is gone.
    MONTH = 30 * 86400
    # An app that ends takes a moment. One that is open looks once a minute
    # whether the agents make a pause.
    ENDS = {"finish": 60, "pause": 90}

    def __init__(self, home, target, running=None, registered=(), source=False, peers=False, state=None):
        self.home = home
        self.target = target
        self.running = running
        # Builds of one's own that somebody registered and a policy hands over.
        self.registered = registered
        self.source = source
        # Other computers only get something from an untouched release.
        self.peers = peers
        # The folder beside the pool of whoever asks. That one can be a new factory.
        self.state = state
        self.base = home / ".local/share/spool/updates"
        self.record = self.base / "auto.json"
        self.data = {}
        self.seen = {}
        self.fresh = False
        self.missing = None

    def load(self):
        # A missing record is normal. A damaged one may hide a rollback hold.
        with contextlib.suppress(FileNotFoundError):
            require(regular(self.record).st_nlink == 1, "unsafe_file")
            data = parse(self.record.read_bytes())
            require(isinstance(data, dict), "invalid_state")
            self.data = data
        if not isinstance(self.data.get("places"), dict):
            self.data["places"] = {}

    def save(self, **updates):
        self.data.update(updates, version=1)
        write(self.record, self.data)

    def hold(self, path, now, left, reason):
        """Take nothing up to the version that was left by itself. Says what was held until now."""
        with exclusive(self.base / "auto.lock", 30):
            self.load()
            before = self.data.get("held"), self.data.get("held_for")
            for name, old in self.data["places"].items():
                if name == str(path):
                    row = {"kind": old["kind"], "version": now, "state": "current"}
                    if left and version(left) > version(now):
                        row.update(state="held", to=left, **({"reason": reason} if reason else {}))
                    self.data["places"][name] = row
            self.save(held=left, held_for=reason, next_at=0)
            return before

    def off(self):
        """Whoever said no is left alone for good, also where no Spool heard it yet."""
        off = self.base / "off"
        if os.environ.get("DISABLE_UPDATES") == "1" and not exists(off):
            tree(self.home, self.base, create=True)
            off.write_text("DISABLE_UPDATES=1 was set")
        return exists(off)

    @property
    def app(self):
        """The app whose command line asks."""
        return around(self.running) if self.running else None

    def places(self):
        """Where the documented ways put Spool, and the program that asks. Apps first."""
        name = "spool.exe" if self.target in WIN_CPU else "spool"
        apps, tools = [], [self.home / ".local/share/spool/bin" / name, self.home / ".local/bin" / name]
        if self.target in WIN_CPU:
            local = os.environ.get("LOCALAPPDATA") or self.home / "AppData/Local"
            tools[1] = Path(local) / "Programs/Spool" / name
        if self.target in MAC_CPU:
            apps = [self.home / "Applications/Spool.app", APPLICATIONS / "Spool.app"]
        found = {path.resolve(): "desktop" for path in apps if exists(path)}
        if self.running and self.running not in tools:
            tools.append(self.running)
        for path in filter(exists, tools):
            # A link can lead into an app, and that one changes as a whole.
            path = path.resolve()
            app = around(path)
            found.setdefault(app or path, "desktop" if app else "cli")
        return sorted(found.items(), key=lambda place: place[1] == "cli")

    def place(self, kind):
        """The one of this kind that a person uses. None is the managed one."""
        # Packaged apps share one staging record wherever they are installed.
        if kind == "desktop" and self.target not in MAC_CPU:
            return None
        found = [path for path, each in self.places() if each == kind]
        own = self.app if kind == "desktop" else None if self.app else self.running
        return own if own in found else found[0] if found else None

    def held(self, number):
        left = self.data.get("held")
        return bool(number and left and version(number) <= version(left))

    def look(self, current):
        """What another computer has to know before it sends anything."""
        off = self.off()
        if off or self.target not in DESKTOP:
            return {"version": 1, "status": "off" if off else "unsupported", "target": self.target, "places": []}
        self.load()
        places = []
        held = self.held(current)
        working = functools.cache(self.works)
        for path, kind in self.places():
            found = here(kind, path, self.target)
            if found is None:
                other = other_chip(kind, path, self.target)
                if other and version(other) < version(current):
                    places.append({"kind": kind, "version": other, "state": "manual", "reason": "other_chip",
                                   "to": current, "behind": False, "known": False, "busy": False, "staged": False})
                continue
            packaged = kind == "desktop" and self.target not in MAC_CPU
            app = Installer(self.home, kind, self.target, found, None if packaged else path)
            with contextlib.suppress(Stop):
                app.load()
            old = self.data["places"].get(str(path), {})
            own = bool(old.get("own")) and old["own"] == (digest(path) if path.is_file() else fingerprint(path))
            row = {key: old[key] for key in ("reason", "to") if old.get(key)} if old.get("version") == found else {}
            state = "own" if own else old.get("state", "current") if row else "current"
            behind = version(found) < version(current) and not own and not (
                row.get("to") == current and state in ("failed", "manual", "held"))
            # A rollback can come before the first automatic check of this copy.
            if behind and held:
                row, state, behind = {"to": current}, "held", False
                if self.data.get("held_for"):
                    row["reason"] = self.data["held_for"]
            busy = in_use(path) or working()
            places.append({
                **row, "kind": kind, "version": found, "state": state,
                "behind": behind,
                "known": app.managed, "busy": busy,
                "staged": bool(app.staged_for(current))})
        return {"version": 1, "status": "busy" if worker_active() else "ready", "target": self.target, "places": places}

    @contextlib.contextmanager
    def rest(self, wait, busy="at_work"):
        """Go on only while nobody works, and let nobody begin until this is done.

        Whoever calls an agent shares a lock in the folder of the factory, and a
        shift has one of its own there.
        """
        settings = Path(os.environ.get("XDG_CONFIG_HOME") or (
            os.environ["APPDATA"] if os.name == "nt" else self.home / ".config"))
        end = time.monotonic() + wait
        delay = 0.2
        while True:
            states = {self.state} if self.state else set()
            try:
                states.update(factory_states(settings / "spool/factories"))
            except (Stop, OSError, ValueError, KeyError, TypeError) as error:
                # A link stays one, so only what can pass by itself is looked at again soon.
                linked = str(error) == "unsafe_settings"
                raise Stop("unsafe_settings" if linked else "factory_registry_unreadable") from error
            with contextlib.ExitStack() as held:
                try:
                    # A factory can keep its work on another disk, with a link to there.
                    for state in sorted({Path(os.path.realpath(state)) for state in states}):
                        # An old registration can outlive its folders. Where they still
                        # exist, take the locks even before the first shift or worker.
                        for path in (state / "software.lock", state / "queue/worker.lock"):
                            try:
                                directory(path.parent)
                            except FileNotFoundError:
                                continue
                            held.enter_context(exclusive(path))
                    # An agent of the computer that sent this can have come since.
                    require(not (PARCEL and worker_active()), "at_work")
                except (Stop, OSError) as error:
                    # Wait only for contention, not an unsafe or unreadable path.
                    if not isinstance(error, Stop) or str(error) in ("unsafe_directory", "unsafe_file"):
                        raise Stop("factory_closed") from error
                    if str(error) != "update_busy" or time.monotonic() >= end:
                        raise Stop(busy) from error
                else:
                    yield
                    return
            # Do not keep an idle factory from starting while another is busy.
            # All reservations are reacquired for the actual exchange.
            time.sleep(min(delay, max(0, end - time.monotonic())))
            delay = min(1.0, delay * 2)

    def works(self):
        with contextlib.suppress(Stop), self.rest(0):
            return False
        return True

    def report(self, status):
        fields = ("places", "latest", "notes", "checked_at", "next_at", "held", "held_for", "reason", "updated")
        return {"version": 1, "status": status,
                **{key: self.data[key] for key in fields if key in self.data}}

    def run(self, when):
        if self.off():
            return self.report("off")
        tree(self.home, self.base, create=True)
        self.ends = self.ENDS.get(when, 0)
        self.asked = when == "now"
        with exclusive(self.base / "auto.lock", 120 if when == "finish" else 0):
            self.load()
            now = int(time.time())
            if self.target not in DESKTOP:
                self.save(reason="unsupported_platform", next_at=now + self.EVERY)
                return self.report("unsupported")
            places = self.data["places"]
            waits = any(row.get("state") == "ready" for row in places.values())
            # A clock that was set back must not keep this waiting for long.
            due = not now < self.data.get("next_at", 0) <= now + 2 * self.EVERY
            if not (when in ("now", "check", "sent") or due and when != "finish" or waits and when != "due"):
                return self.report("not_due")
            if when in ("now", "check"):
                for row in places.values():
                    # Its day begins again, too, or the next pass would forget what follows.
                    row.pop("tries", None)
                    row.pop("since", None)
                # A person who only looks has not taken back that they left a version. One that did
                # not open was nobody's choice, so then looking is trying again.
                if when == "now" or self.data.get("held_for"):
                    self.data.update(held=None, held_for=None)
            # GitHub is asked again before every exchange, but not twice in a row.
            asked = 0 <= now - self.data.get("checked_at", 0) < 900
            self.fresh = waits and asked and when in ("due", "pause", "finish")
            # If this breaks off, the next pass comes soon, but not at once.
            self.save(next_at=now + 900)
            reason = None
            try:
                if not self.fresh:
                    self.ask(now)
                try:
                    if not PARCEL:
                        github()
                except Stop as error:
                    self.missing = reason = str(error)
                for path, kind in self.places():
                    row = self.visit(kind, path, now)
                    if row:
                        self.seen[str(path)] = row
            except Stop as error:
                # Such as no network. What was known still holds.
                reason, self.seen = str(error), places
            told = {reason} | {row.get("reason") for row in self.seen.values()}
            wait = (300 if told & {"in_use", "at_work", "with_app", "factory_registry_unreadable"}
                    else 900 if told & {"network_error", "proof_unreachable", "rate_limited", "update_busy"}
                    else self.EVERY)
            self.save(places=self.seen, reason=reason, next_at=now + wait)
            self.tidy()
            return self.report("complete")

    def ask(self, now):
        row = published("cli", self.target)
        notes = PARCEL.get("notes") if PARCEL else changes("latest")
        require(isinstance(notes, list) and len(notes) <= 40 and all(
                isinstance(line, str) and len(line) <= 200 and line.isprintable() for line in notes), "invalid_metadata")
        self.save(checked_at=now, latest=row["tag"][1:] if row else None,
                  notes=notes)

    def visit(self, kind, path, now):
        """Bring one program up to date, as far as nobody is in its way."""
        found = here(kind, path, self.target)
        other = None if found else other_chip(kind, path, self.target)
        if not found and not other:
            return None
        old = self.data["places"].get(str(path), {})
        row = {"kind": kind, "version": found or other}
        brew = "Cellar" in path.parts
        if brew or other:
            # Homebrew replaces what it brought, and no release for this chip is an update of one for another.
            self.plan(row, old, now)
            if self.peers and not other:
                self.compare(row, old, path)
            reason = "homebrew" if brew else "other_chip"
            return {**row, "state": "manual", "reason": reason} if "to" in row else {**row, "state": "current"}
        packaged = kind == "desktop" and self.target not in MAC_CPU
        app = Installer(self.home, kind, self.target, found, None if packaged else path)
        try:
            if not packaged:
                require(os.access(path.parent, os.W_OK)
                        and (os.name == "nt" or path.stat().st_uid == os.getuid()), "not_writable")
            tree(self.home, app.base, create=True)
            with exclusive(app.base / "lock"):
                try:
                    app.load()
                    pending = app.state["pending"]
                    if pending:
                        # Restoring the previous program is an exchange too.
                        with self.rest(self.BRIEF):
                            app.recover()
                    # Another install may have finished before we took the lock.
                    if pending or (app.managed and app.state["installed"]["tag"] != "v" + found):
                        row["version"] = here(kind, path, self.target)
                        if row["version"] is None:
                            return None
                except Stop as error:
                    # A missing backup can leave the unconfirmed update in place. Keep its journal.
                    if str(error) == "recovery_conflict" and fingerprint(path) == pending["payload"]:
                        return {**row, "state": "waiting", "reason": str(error)}
                    # A person put this file there since, or the record came from another computer. So it
                    # is about nothing that is here, and this file is compared with its release anew.
                    require(str(error) in ("other_computer", "recovery_conflict"), str(error))
                    app.record.unlink()
                    app = Installer(self.home, kind, self.target, found, None if packaged else path)
                self.sweep(app)
                self.plan(row, old, now)
                return self.renew(app, path, row, old, now)
        except (Stop, OSError) as error:
            self.plan(row, old, now)
            reason = because(error)
            state = ("current" if "to" not in row and not app.state["pending"]
                     else "manual" if reason == "not_writable" else "waiting")
            return {**row, "state": state, "reason": reason}

    def plan(self, row, old, now):
        latest = self.data.get("latest")
        if latest and version(latest) > version(row["version"]):
            same = old if old.get("to") == latest else {}
            since = same.get("since", now)
            tries = same.get("tries", 0)
            # It lies ahead if the clock was ahead when this was written.
            if now < since or tries >= 2 and now - since >= 86400:
                since, tries = now, 0
            row.update(to=latest, since=since, tries=tries)

    def compare(self, row, old, path):
        """Whether Homebrew's copy is the one of the release. Only then it renews other computers."""
        with contextlib.suppress(Stop, OSError):  # The next look asks again.
            payload = digest(path)
            if old.get("compared") != payload:
                release = published("cli", self.target, "v" + row["version"])
                old = {"exact": bool(release) and release["asset"] == payload}
            row.update(compared=payload, exact=old["exact"])

    def exact(self, app, path, found):
        """Whether a release brought this, so that the next one may replace it."""
        active = app.state["installed"] if app.managed else None
        if active:
            return not (active.get("adopted") or active.get("source")) or app.kind in self.registered
        if app.kind == "desktop" and self.target in DEB_ARCH:
            return True  # Only the package manager replaces that one.
        row = published(app.kind if app.destination else "cli", self.target, "v" + found)
        if row and app.destination:
            return app.register(row)
        return bool(row) and digest(path.with_name("spool.exe")) == row["asset"]

    def renew(self, app, path, row, old, now):
        kind = app.kind
        number = row.get("to")
        still = self.held(number)
        if not number or still:
            # Nothing to do, also when what was staged has been withdrawn since.
            staged = app.state["staged"]
            if staged:
                app.save(staged=None)
                app.discard(staged)
            row["state"] = "held" if still else "current"
            if still and self.data.get("held_for"):
                row["reason"] = self.data["held_for"]
            if not self.peers or self.missing:
                return row
        payload = digest(path) if path.is_file() else fingerprint(path)
        own = old.get("own") == payload and kind not in self.registered
        require(own or not self.missing, self.missing)
        if not own and not PARCEL and old.get("reason") == "proof_unreachable" and old.get("state") != "failed":
            # What nobody could check the last time is not fetched again for nothing.
            roots(github())
        # A build of one's own stays, and is not compared again until it changes.
        if own or not self.exact(app, path, row["version"]):
            return {**row, "state": "own", "own": payload}
        row["exact"] = True
        if "state" in row:
            return row
        if row["tries"] >= 2:
            return {**row, "state": "failed", "reason": old.get("reason")}
        source = bool(self.source and kind == "desktop" and (app.state["installed"] or {}).get("source"))
        staged = app.staged_for(number)
        # Another computer sends nothing twice. What it asks for is what it checked.
        newest = (staged if (self.fresh or PARCEL) and staged
                  else published(kind, self.target, source=source))
        require(newest and newest["tag"] == "v" + number, "tag_mismatch")
        known = bool(staged and staged["slot"] == old.get("slot") and old["version"] == row["version"]
                     and old.get("reason") != "digest_mismatch"
                     and all(staged.get(key) == value for key, value in newest.items()))
        # What was checked and only waits is checked again when it is exchanged.
        if not known:
            app.stage(newest)
            staged = app.state["staged"]
            if kind == "desktop" and app.destination:
                # An app only ends for an exchange that has been tried beside it.
                app.check_local_package(app.package(staged), "v" + number,
                                        development=source or not approved(path), old=path)
            elif self.target in MAC_CPU and any(self.home.glob("Library/LaunchAgents/ai.ashlr.spool.*.plist")):
                # What the system starts asks for itself. Elsewhere the terminal or the app has the permission.
                app.lasting = lasts(path, app.package(staged))
        asks = old.get("asks") if known else not app.lasting
        row.update(slot=staged["slot"], asks=asks, agreed=bool(asks and (self.asked or known and old.get("agreed"))))
        if app.destination is None and self.target in DEB_ARCH:
            return {**row, "state": "manual", "reason": "package", "package": str(app.package(staged))}
        if asks and not row["agreed"]:
            # Until somebody answers macOS, the new one would only hang.
            return {**row, "state": "manual", "reason": "asks_again"}
        ready = {**row, "state": "ready", "reason": "in_use"}
        # An older app has the command line do this when it ends.
        if self.ends and in_use(path) and self.app in (None, path):
            # The app reads this, and ends if nobody uses it.
            self.save(places={**self.data["places"], str(path): ready})
            end = time.monotonic() + self.ends
            while in_use(path) and time.monotonic() < end:
                time.sleep(0.5)
        if in_use(path):
            return ready
        if kind == "cli" and now - row["since"] < 86400 and any(
                other["kind"] == "desktop" and other["state"] == "ready" and other["to"] == number
                for other in self.seen.values()):
            # Both read the same files, so they change together.
            return {**ready, "reason": "with_app"}
        require(not exists(self.base / "off"), "off")
        # Written first, so that a computer that fails in between does not go on for ever.
        tried = {**row, "tries": row["tries"] + 1, "state": "waiting", "reason": "interrupted"}
        try:
            with self.rest(self.BRIEF):
                self.save(places={**self.data["places"], str(path): tried})
                self.exchange(app, path, number)
        except (Stop, OSError) as error:
            reason = because(error)
            # Somebody opened it again. On Windows nobody can write to a program that runs.
            runs = kind == "cli" and self.target in WIN_CPU and isinstance(error, PermissionError)
            if runs or reason == "desktop_running":
                return ready
            if reason in ("factory_registry_unreadable", "unsafe_settings", "factory_closed"):
                # A pause cannot repair what nobody can read. Try again when due.
                return {**ready, "state": "waiting", "reason": reason}
            if reason == "at_work":
                return {**ready, "reason": reason}
            return {**tried, "state": "failed" if tried["tries"] >= 2 else "waiting", "reason": reason}
        self.save(updated={"from": row["version"], "to": number, "at": now})
        return {"kind": kind, "version": number, "state": "current", "exact": True}

    def exchange(self, app, path, number):
        if app.destination:
            require(app.activate(app.state["staged"], False)["status"] == "installed", "desktop_running")
            return
        asset, bundle = app.paths(app.state["staged"])
        verify(asset, bundle, app.state["staged"])
        room(path.parent, app.state["staged"])
        # The setup program finds the folders of this person through these.
        folders = {k: v for k, v in os.environ.items() if k in ("USERPROFILE", "LOCALAPPDATA", "APPDATA")}
        execute([asset, "/S", "/UPDATE"], "setup_failed", timeout=600, extra=folders)
        require(here("desktop", path, self.target) == number, "setup_failed")

    def sweep(self, app):
        """Remove what a pass left behind that broke off long ago."""
        keep = {"cache-" + app.state[key]["slot"] for key in SLOTS if app.state[key]}
        beside = app.destination.parent.iterdir() if app.destination else ()
        for folder in [*app.base.iterdir(), *beside]:
            prefix = "cache-" if folder.parent == app.base else ".spool-update-"
            if (folder.name.startswith(prefix) and is_hex(folder.name[len(prefix):], 32)
                    and folder.name not in keep and folder.lstat().st_mtime < time.time() - 86400):
                directory(folder)
                shutil.rmtree(folder, ignore_errors=True)
            elif (folder.parent != app.base and re.fullmatch(r"\.spool-new-[A-Za-z0-9]+", folder.name)
                    and folder.lstat().st_mtime < time.time() - 86400):
                # The install line was ended by force.
                with contextlib.suppress(OSError):
                    shutil.rmtree(folder) if folder.is_dir() and not folder.is_symlink() else folder.unlink()

    def tidy(self):
        """Remove files for other computers that nobody needs any more."""
        parcels = self.base / "parcels"
        with contextlib.suppress(Stop, OSError):
            directory(parcels)
            for path in parcels.iterdir():
                with contextlib.suppress(Stop, OSError):
                    if regular(path).st_mtime < time.time() - 86400:
                        path.unlink()
        broken_off(self.base)
        known = {Installer(self.home, kind, self.target, None, path).base.name: path for path, kind in self.places()}
        for folder in list(self.base.iterdir()):
            if not re.fullmatch("(cli|desktop)(-[0-9a-f]{16})?", folder.name):
                continue
            # Whoever holds the lock works there.
            with contextlib.suppress(Stop, OSError, ValueError, KeyError, TypeError):
                directory(folder)
                with exclusive(folder / "lock"):
                    broken_off(folder)
                    if "-" not in folder.name or not self.gone(folder, known.get(folder.name)):
                        continue
                    for copy in list(folder.iterdir()):
                        if re.fullmatch("cache-[0-9a-f]{32}", copy.name):
                            directory(copy)
                            shutil.rmtree(copy)
                # The note goes last, so that the next look ends what breaks off here.
                for name in ("state.json", "lock", "place.json"):
                    with contextlib.suppress(FileNotFoundError):
                        (folder / name).unlink()
                folder.rmdir()

    def gone(self, folder, path):
        """Whether the program of these copies has been gone for a month. Writes down where it was.

        A disk that is not connected takes the folder of a program along, or another folder shows
        in its place. Then nobody knows whether the program is gone."""
        note = folder / "place.json"
        old = parse(note.read_bytes()) if exists(note) and regular(note) else {}
        if not path and not old:
            return False  # An older Spool did not say whose copies these are.
        path = path or Path(old["path"])
        require(folder.name.endswith(hashlib.sha256(os.fsencode(path)).hexdigest()[:16]), "invalid_state")
        try:
            path.lstat()
            there = True
        except FileNotFoundError:
            there = False
        beside = None
        with contextlib.suppress(FileNotFoundError):
            info = path.parent.stat()
            # A disk can have another number after each start. Whether it is the one with this folder stays.
            beside = [info.st_ino, 0 if info.st_dev == folder.stat().st_dev else info.st_dev]
        now = int(time.time())
        new = {"path": str(path), "beside": beside if there else old["beside"]}
        if not there and beside and beside == old["beside"]:
            since = old.get("gone", now)
            new["gone"] = min(since, now)
            state = folder / "state.json"
            if now - since >= self.MONTH and not (exists(state) and parse(state.read_bytes())["pending"]):
                return True
        if new != old:
            write(note, new)
        return False


def changes(tag):
    """What is new, one line each. The list of changes comes first in the notes."""
    body = (api("/releases/" + tag) or {}).get("body") or ""
    lines = []
    for line in body.split("\n---")[0].splitlines():
        if line.lstrip().startswith(("- ", "* ")):
            lines.append(line.strip()[2:])
            if len(lines) == 40:
                break
    # The app and a terminal show plain text. A bold beginning says it all, and a link keeps its words.
    lines = [re.sub(r"\[([^]]*)\]\([^)]*\)|[*`]+", r"\1", re.sub(r"^\*\*(.+?)\*\*.*", r"\1", line)) for line in lines]
    return ["".join(c for c in line if c.isprintable())[:200] for line in lines]


def worker_active():
    """Whether an agent works on this computer for some other one. A small Linux has no ps."""
    if sys.platform == "linux":
        for entry in Path("/proc").glob("[0-9]*/cmdline"):
            with contextlib.suppress(OSError):
                if b"spool-home/worker.py" in entry.read_bytes():
                    return True
        return False
    called = execute(["ps", "-ax", "-o", "args="], "processes_unknown")[1]
    return b"spool-home/worker.py" in called


def pack(home, target, needs, number):
    """Fetch and check what another computer lacks. Rust sends the files on."""
    require(target in DESKTOP, "invalid_arguments")
    folder = home / ".local/share/spool/updates/parcels"
    tree(home, folder, create=True)
    rows = {"cli latest": published("cli", target)}
    # It can have been withdrawn since this computer took it.
    require((rows["cli latest"] or {}).get("tag") == "v" + number, "tag_mismatch")
    paths = []

    @functools.cache
    def packed(kind, tag):
        row = published(kind, target, tag)
        if row is None:
            return None  # Nobody published that one, so over there it is a build of one's own.
        files = [folder / name for name in names(kind, target, tag)]
        for file, key in zip(files, ("asset", "bundle")):
            size = row[key + "_size"]
            with contextlib.suppress(FileNotFoundError):
                if cache_matches(file, row, key):
                    continue
            room(folder, row)
            url = f"https://github.com/{REPO}/releases/download/{tag}/{file.name}"
            write_file(file, lambda out: require(fetch(url, size, out) == size, "download_incomplete"))
        verify(*files, row)
        paths.extend(str(file) for file in files if str(file) not in paths)
        return row

    for need in needs:
        kind, _, old = need.partition("@")
        tag = "v" + (old or number)
        rows[f"{kind} {tag if old else 'latest'}"] = packed(kind, tag)
    return {"version": 1, "status": "packed", "rows": rows, "notes": changes("tags/v" + number), "paths": paths}


def receive(folder):
    """The other end of `pack`: one line of JSON, then each of the files."""
    global PARCEL
    header = sys.stdin.buffer.readline(MIB + 1)
    require(len(header) <= MIB, "invalid_metadata")
    parcel = parse(header)
    files = parcel.get("files") if isinstance(parcel, dict) else None
    require(isinstance(files, list) and len(files) <= 32, "invalid_metadata")
    seen = set()
    for item in files:
        require(isinstance(item, list) and len(item) == 2
                and isinstance(item[0], str) and item[0] not in (".", "..")
                and re.fullmatch("[A-Za-z0-9._-]+", item[0])
                and item[0].casefold() not in seen
                and type(item[1]) is int and 0 < item[1] <= 192 * MIB, "invalid_metadata")
        seen.add(item[0].casefold())
    require(shutil.disk_usage(folder).free > 2 * sum(size for _, size in files) + 256 * MIB, "disk_full")
    for name, size in files:
        with (folder / name).open("xb") as file:
            while size:
                chunk = sys.stdin.buffer.read(min(size, MIB))
                require(chunk, "download_incomplete")
                file.write(chunk)
                size -= len(chunk)
    PARCEL = {**parcel, "folder": folder}


class Parser(argparse.ArgumentParser):
    def error(self, message):
        raise Stop("invalid_arguments")


def main():
    app, stopped = None, "error"
    try:
        parser = Parser(description=__doc__, allow_abbrev=False)
        parser.add_argument("action", choices=("check", "stage", "build", "adopt", "replace-local", "install",
                                               "rollback", "recover", "status", "keep", "look", "pack", "receive"))
        parser.add_argument("--kind", choices=("cli", "desktop"))
        parser.add_argument("--when", choices=("due", "pause", "now", "check", "finish"), default="due")
        parser.add_argument("--registered", action="append", choices=("cli", "desktop"), default=[])
        parser.add_argument("--peers", action="store_true")
        parser.add_argument("--failed", action="store_true")
        parser.add_argument("--target")
        parser.add_argument("--need", action="append", default=[])
        parser.add_argument("--current", required=True)
        parser.add_argument("--tag")
        parser.add_argument("--source", action="store_true")
        parser.add_argument("--running-cli")
        parser.add_argument("--state", type=Path)
        parser.add_argument("--running-sha256")
        parser.add_argument("--desktop-sha256")
        parser.add_argument("--expect-installed")
        args = parser.parse_args()
        if args.action in ("look", "receive"):
            stopped = "stopped"  # After an error it would seem that this computer does not answer.
        require(sys.version_info >= (3, 9), "python_required")
        require(args.action != "replace-local" or EMBEDDED, "use_running_spool")
        version(args.current)
        home = Path.home().resolve()
        running = Path(args.running_cli).resolve() if args.running_cli else None
        keeper = Keeper(home, host(), running, args.registered, args.source, args.peers, args.state)
        if args.action == "keep":
            return keeper.run(args.when)
        if args.action == "look":
            return keeper.look(args.current)
        if args.action == "pack":
            return pack(home, args.target, args.need, args.current)
        if args.action == "receive":
            require(not keeper.off(), "off")
            require(not worker_active(), "agent_works")
            tree(home, keeper.base, create=True)
            with tempfile.TemporaryDirectory(dir=keeper.base) as folder:
                receive(Path(folder))
                return keeper.run("sent")
        require(args.kind, "invalid_arguments")
        place = keeper.place(args.kind) if args.action in ("status", "rollback", "recover") else None
        app = Installer(home, args.kind, host(args.kind), args.current, place)
        return app.run(args.action, args.tag, source=args.source, running=args.running_cli,
                       checksum=args.running_sha256, desktop_checksum=args.desktop_sha256,
                       expect_installed=args.expect_installed, failed=args.failed, state=args.state)
    except (Stop, SourceError) as error:
        reason = str(error)
    except PermissionError:
        reason = denied()
    except OSError as error:
        reason = because(error)
    except Exception:
        # OS diagnostics, provider URLs and malformed public input stay local.
        reason = "invalid_or_unavailable"
    if app:
        row = app.state["staged"] if reason == "source_mode_mismatch" else None
        return app.result("error", row, reason=reason)
    return {"version":1,"status":stopped,"reason":reason}


if __name__ == "__main__":
    report = main()
    print(json.dumps(report, separators=(",", ":")))
    sys.exit(2 if report["status"] == "error" else 0)
