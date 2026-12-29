#!/usr/bin/env python3
"""One private, host-wide compute sample. Run with python3 -I -S - < compute.py."""

from __future__ import annotations

import ctypes as c
import errno
import io
import json
import math
import os
import re
import shutil
import stat
import subprocess
from pathlib import Path
import sys
import threading
import time
try:
    import winreg
except ImportError:
    winreg = None

SAMPLE_SECONDS = 0.25
GIB = 1024**3
UINT, U64, SIZE = c.c_uint32, c.c_uint64, c.c_size_t

PROBE_ENV = {"PATH": "/usr/bin:/bin:/usr/sbin:/sbin"}

SPOOL_VERSION = re.compile(
    r"[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?"
    r"(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?")

# Programs that keep models in memory for others, by how their command starts.
SERVERS = {"ollama": "Ollama", "omlx": "oMLX", "llama-server": "llama-server", "mlx_lm": "MLX LM",
           "vllm": "vLLM", "lm studio": "LM Studio", ".lmstudio": "LM Studio",
           "ollama_llama_server": "Ollama"}
SERVER = re.compile(r"(?:\S*/)?(?:python[\d.]*t?[ \t]+(?:(?:(?:-X|-W|--check-hash-based-pycs)[ \t]+[^- \t]\S*|-(?![bdeiopqrsuv]*(?:c|m\S))\S+)[ \t]+)*(?:-m|\S*/)?)?(ollama(?:_llama_server)?|omlx|llama-server|mlx_lm|vllm)(?![\w:.-]*\.py(?:[ \t]|$))"
                    r"(?:[-.:][\w:.-]*)?(?:[ \t]|$)|(?:\S*/)?(lm studio)\.(?:app/|exe$)|\S*/(\.lmstudio)/", re.I)
SERVER_BYTES = re.compile(SERVER.pattern.replace(r"\w", r"\S").encode("ascii"), re.I)
SERVER_NAMES = re.compile(b"|".join(re.escape(name.encode("ascii")) for name in SERVERS), re.I)
PS_FIELDS = re.compile(rb"\s*(\S+)\s+(\S+)\s+")
CPU_TIME = re.compile(rb"(?:([0-9]+)-)?((?:[0-9]+:){1,2}[0-9]+(?:\.[0-9]+)?)")


class ExplainedError(ValueError):
    pass


def optional(fn, *args):
    try:
        return fn(*args)
    except (OSError, LookupError, TypeError, ValueError, ArithmeticError, AttributeError, RuntimeError, StopIteration,
            c.ArgumentError, subprocess.SubprocessError):
        return None


def pages(value, size):
    return value * size if value is not None and value >= 0 and size and size > 0 else None


def within(value, total):
    return value if value is not None and total is not None and 0 <= value <= total else None


def busy(first, last):
    # Both samples are cumulative (busy, idle). Regressions and stale samples
    # do not mean a machine is idle.
    if first is None or last is None:
        return None
    work, idle = last[0] - first[0], last[1] - first[1]
    ticks = work + idle
    if min(work, idle) < 0 or not ticks:
        return None
    return (work * 10000 + ticks // 2) // ticks


def rate(first, last, seconds):
    if first is None or last is None or last < first or seconds <= 0:
        return None
    return round((last - first) / seconds)


def memory_signal(total, available):
    if not total or available is None or not 0 <= available <= total:
        return "unknown"
    if available < min(total / 20, 2 * GIB):
        return "critical"
    if available < min(3 * total / 20, 8 * GIB):
        return "elevated"
    return "normal"


def disk_signal(total, free, available):
    # User-writable bytes on the home volume. A percentage alone marks
    # large healthy SSDs as full, so cap the thresholds in absolute bytes.
    # macOS gives deleted files back only when it needs the room, and that
    # takes a moment. Nearly nothing free is critical whatever it could give.
    if not total or free is None or available is None or not 0 <= free <= available <= total:
        return "unknown"
    if available < min(total / 20, 5 * GIB) or free < min(total / 100, 2 * GIB):
        return "critical"
    if available < min(total / 10, 20 * GIB):
        return "elevated"
    return "normal"


def core_foundation():
    cf, ref = c.CDLL("/System/Library/Frameworks/CoreFoundation.framework/CoreFoundation"), c.c_void_p
    cf.CFNumberGetValue.restype = c.c_bool
    cf.CFNumberGetValue.argtypes = [ref, c.c_long, ref]
    cf.CFRelease.argtypes, cf.CFRelease.restype = [ref], None
    return cf, ref


def mac_available(path):
    # What macOS would free for something important, such as the deleted files
    # that local Time Machine snapshots still hold. statvfs counts those as used.
    lib, ref = core_foundation()
    lib.CFURLCreateFromFileSystemRepresentation.restype = ref
    lib.CFURLCreateFromFileSystemRepresentation.argtypes = [ref, c.c_char_p, c.c_long, c.c_bool]
    lib.CFURLCopyResourcePropertyForKey.restype = c.c_bool
    lib.CFURLCopyResourcePropertyForKey.argtypes = [ref, ref, ref, ref]
    raw = os.fsencode(path)
    url = lib.CFURLCreateFromFileSystemRepresentation(None, raw, len(raw), True)
    if not url:
        return None
    number, value = ref(), c.c_int64()
    try:
        key = ref.in_dll(lib, "kCFURLVolumeAvailableCapacityForImportantUsageKey")
        if (lib.CFURLCopyResourcePropertyForKey(url, key, c.byref(number), None) and number
                and lib.CFNumberGetValue(number, 4, c.byref(value))):  # kCFNumberSInt64Type
            return value.value
    finally:
        if number:
            lib.CFRelease(number)
        lib.CFRelease(url)


def mac_idle():
    cf, ref = core_foundation()
    iokit = c.CDLL("/System/Library/Frameworks/IOKit.framework/IOKit")
    cf.CFStringCreateWithCString.restype = ref
    cf.CFStringCreateWithCString.argtypes = [ref, c.c_char_p, c.c_uint32]
    iokit.IOServiceMatching.restype = ref
    iokit.IOServiceMatching.argtypes = [c.c_char_p]
    iokit.IOServiceGetMatchingService.restype = UINT
    iokit.IOServiceGetMatchingService.argtypes = [UINT, ref]
    iokit.IORegistryEntryCreateCFProperty.restype = ref
    iokit.IORegistryEntryCreateCFProperty.argtypes = [UINT, ref, ref, UINT]
    iokit.IOObjectRelease.argtypes = [UINT]
    key = service = number = None
    value = c.c_int64()
    try:
        key = cf.CFStringCreateWithCString(None, b"HIDIdleTime", 0x08000100)
        service = iokit.IOServiceGetMatchingService(0, iokit.IOServiceMatching(b"IOHIDSystem"))
        if not key or not service:
            raise ValueError
        number = iokit.IORegistryEntryCreateCFProperty(service, key, None, 0)
        if not number or not cf.CFNumberGetValue(number, 4, c.byref(value)) or value.value < 0:
            raise ValueError
        return value.value // 10**9
    finally:
        if number:
            cf.CFRelease(number)
        if key:
            cf.CFRelease(key)
        if service:
            iokit.IOObjectRelease(service)


def home():
    # HOME comes from the environment. A relative one would measure the
    # volume of the current directory, which may belong to a job.
    path = Path.home()
    if not path.is_absolute():
        raise ValueError
    return path


def strongest(*levels):
    return max(levels, key=("unknown", "normal", "elevated", "critical").index)


# Keys and files that name a person or a machine. Never open or keep them.
PRIVATE = re.compile(
    r"serial|uuid|udid|username|user.?name|host.?name|computer.?name|registered.?owner|"
    r"[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}|"
    r"(?<![0-9a-f])(?:[0-9a-f]{32}|[0-9a-f]{2}(?:[:-][0-9a-f]{2}){5})(?![0-9a-f])|"
    r"\S+@\S+|logon|login|account.?name|password|(?:api|private).?key|token|secret|product_serial|board_serial|chassis_serial|product_uuid",
    re.I)
BLANK = re.compile(
    r"^((to be filled by )?o\.?e\.?m\.?|default string|system manufacturer|system product name|not specified|not applicable|not available|"
    r"none|n/?a|unknown|null|0+)$",
    re.I)


def label(text, limit=80):
    # A name a person knows. Anything that looks private is dropped whole.
    if not isinstance(text, str) or limit < 1:
        return None
    text = text.strip()
    if any(separator in text for separator in "\n\r\v\f\x1c\x1d\x1e\x85\u2028\u2029"):
        return None
    most = int((limit + 1) // 2)
    parts = text.split(None, most)
    if len(parts) > most:
        return None
    text = " ".join(parts)
    if (not text or len(text) > limit or PRIVATE.search(text) or BLANK.match(text)
            or not text.isprintable()):
        return None
    return text


def named(model, chip):
    model, chip = label(model), label(chip)
    if chip and chip.lower().startswith("apple "):
        chip = chip[6:].strip() or chip
    if model and chip and chip.lower() not in model.lower():
        return label(model + ", " + chip) or model
    return model or chip


def read_label(path):
    raw = optional(read_unfollowed, path, 4096)
    return label(raw.decode("utf-8", "replace")) if raw else None


def text_lines(raw, **kwargs):
    return io.StringIO(raw, **kwargs) if isinstance(raw, str) else (raw or ())


def linux_processor(raw):
    refused = set()  # Every core repeats its line.
    for line in text_lines(raw, newline=None):
        separator = line.find(":")
        if separator < 0:
            continue
        if line[:separator].strip().lower() in ("model name", "cpu model", "hardware"):
            value = line[separator + 1:]
            if value in refused:
                continue
            found = label(value)
            if found:
                return found
            refused.add(value)
    return None


def linux_identity(root=Path("/")):
    # product_name is the model. Serial, UUID and asset tags stay unread.
    model = read_label(root / "sys/class/dmi/id/product_name")
    vendor = read_label(root / "sys/class/dmi/id/sys_vendor") if model else None
    if vendor and vendor.lower() not in model.lower() and vendor.lower() not in (
            "qemu", "bochs", "xen", "innotek gmbh", "vmware, inc.", "microsoft corporation"):
        model = label(vendor + " " + model) or model
    processor = None
    try:
        with (root / "proc/cpuinfo").open(encoding="utf-8", errors="replace") as lines:
            processor = linux_processor(lines)
    except OSError:
        pass
    return dict(model=named(model, processor), processor=processor)


def mac_profile(text):
    # Only the lines a person uses to name the Mac. Serial and UUID lines are skipped.
    found = {}
    for match in re.finditer(r"[^\n\r\v\f\x1c-\x1e\x85\u2028\u2029]+", text or ""):
        key, _, value = match.group().partition(":")
        key = key.strip()
        if key in ("Model Name", "Chip", "Processor Name"):
            found[key] = label(value)
    return found


def mac_identity(sysctl=None, profile=None):
    said = mac_profile(profile)
    model = said.get("Model Name")
    chip = (said.get("Chip") or said.get("Processor Name")
            or label(optional(sysctl, "machdep.cpu.brand_string") if sysctl else None))
    if chip and chip.lower().startswith("apple "):
        chip = chip[6:].strip() or chip
    if not model:
        # The identifier is not the name a person knows, but it is better than nothing.
        model = label(optional(sysctl, "hw.model") if sysctl else None)
    return dict(model=named(model, chip), processor=chip)


def windows_identity(read=None):
    # BIOS product name and the processor. Serial, owner and user stay unread.
    def value(path, name):
        return label(read(path, name) if read else None)
    bios = r"HARDWARE\DESCRIPTION\System\BIOS"
    cpu = r"HARDWARE\DESCRIPTION\System\CentralProcessor\0"
    model = value(bios, "SystemProductName")
    maker = value(bios, "SystemManufacturer") if model else None
    processor = value(cpu, "ProcessorNameString")
    if maker and model and maker.lower() not in model.lower() and maker.lower() != "microsoft corporation":
        model = label(maker + " " + model) or model
    return dict(model=named(model, processor), processor=processor)


def pressure(memory, cpu, load, threads):
    if memory == "critical":
        return memory
    saturated = cpu is not None and (cpu >= 9500 or (load is not None and load >= threads and cpu >= 9000))
    if memory == "elevated" or saturated:
        return "elevated"
    return memory if cpu is not None else "unknown"


def model_servers(programs):
    # Only names from the list above leave this computer, never a command. One
    # that holds little is not worth a word.
    found, names = {}, {}
    for memory, seconds, command in programs:
        if command not in names:
            match = SERVER.match(command)
            names[command] = SERVERS[match[match.lastindex].lower()] if match else None
        name = names[command]
        if name:
            row = found.setdefault(name, [0, 0])
            row[0] += memory
            row[1] += seconds * 1000
    return [dict(name=name, memory_bytes=memory, cpu_ms=round(ms))
            for name, (memory, ms) in sorted(found.items()) if memory >= GIB]


def running():
    # Memory in KiB, and the time as [days-][hours:]minutes:seconds.
    # Without -ww, macOS cuts long lines when there is no terminal.
    command = ["ps", "-A", "-ww", "-o", "rss=", "-o", "time=", "-o", "args="]
    # Every command line of the computer can be long. Never hold them all.
    # A pipe asks for blocks of 4 KiB. Many programs would take a call for each.
    known = {}  # Workers of one server repeat its command.
    timer = None
    try:
        with subprocess.Popen(command, bufsize=64 * 1024, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                              stderr=subprocess.DEVNULL, env=PROBE_ENV, start_new_session=True) as ps:
            def kill():
                # A helper can hold the output open after ps ends.
                optional(lambda: os.killpg(ps.pid, 9))
                ps.kill()

            timer = threading.Timer(5, kill)
            timer.start()
            # A command can be megabytes long. Its program is named at the start.
            while line := ps.stdout.readline(16 * 1024):
                rest = line
                while len(rest) == 16 * 1024 and not rest.endswith(b"\n"):
                    rest = ps.stdout.readline(16 * 1024)
                fields = PS_FIELDS.match(line)
                if not fields:
                    continue
                if not SERVER_NAMES.search(line, fields.end()):
                    continue
                end = len(line.rstrip(b"\r\n"))
                match = SERVER_BYTES.match(line, fields.end(), end)
                if not match:
                    continue
                raw = line[fields.end():match.end()]
                if raw not in known:
                    command = raw.decode("utf-8", "replace").rstrip(" ")
                    known[raw] = command if SERVER.match(command) else None
                command = known[raw]
                if not command:
                    continue
                try:
                    # BusyBox ps shortens large sizes, as in 1.5g.
                    size = fields[1]
                    power = {b"m": 2, b"g": 3, b"t": 4}.get(size[-1:])
                    if not re.fullmatch(rb"[0-9]+(?:\.[0-9]+)?" if power else rb"[0-9]+", size[:-1] if power else size):
                        continue
                    memory_bytes = int(float(size[:-1]) * 1024**power) if power else int(size.decode("ascii")) * 1024
                    clock = CPU_TIME.fullmatch(fields[2])
                    if not clock:
                        continue
                    parts = clock[2].split(b":")
                    if int(parts[-1].split(b".", 1)[0]) >= 60 or (len(parts) == 3 and int(parts[1]) >= 60):
                        continue
                    seconds = 0
                    for part in parts:
                        seconds = seconds * 60 + float(part)
                    seconds += int(clock[1] or 0) * 86400
                except (ValueError, OverflowError):
                    continue
                if memory_bytes < 0 or not math.isfinite(seconds * 1000):
                    continue
                yield memory_bytes, seconds, command
    finally:
        if timer is not None:
            timer.cancel()
    if ps.returncode:
        raise subprocess.CalledProcessError(ps.returncode, "ps")


def proc(name):
    # /proc asks for blocks of 1 KiB. The counters of many cores would take a call for each.
    file = (Path("/proc") / name).open("rb", buffering=64 * 1024)

    def lines():
        read = 0
        with file:
            while line := file.readline(1024 * 1024 + 1 - read):
                read += len(line)
                if read > 1024 * 1024:
                    raise ValueError
                yield line.decode("ascii")

    return lines()


def linux_cpu(raw, selected=None):
    # Linux accounts guest time in user/nice. Include steal time as unavailable
    # capacity. I/O wait is idle CPU time, not additional user/system time.
    wanted = {"cpu"} if selected is None else {f"cpu{n}" for n in selected}
    if not wanted:
        return None
    work = idle = 0
    for line in text_lines(raw):
        start = 0
        while start < len(line) and line[start].isspace():
            start += 1
        if not line.startswith("cpu", start):
            break
        end = start + 3
        while end < len(line) and not line[end].isspace():
            end += 1
        name = line[start:end]
        if name not in wanted:
            continue
        numbers = list(map(int, line.split(None, 9)[1:9]))
        if len(numbers) < 4 or min(numbers) < 0:
            return None
        idle += sum(numbers[3:5])
        work += sum(numbers[:3]) + sum(numbers[5:])
        wanted.remove(name)
        if not wanted:
            return work, idle
    return None


def linux_counters(raw, names, unit, size):
    # Bytes for each name, in order. Stop reading once all are found.
    values = {}
    try:
        for line in text_lines(raw):
            start = 0
            while start < len(line) and line[start].isspace():
                start += 1
            if not line.startswith(names, start):
                continue
            parts = line.split(None, len(unit) + 2)
            if len(parts) < 2 or parts[0] not in names:
                continue
            if parts[1].isdigit() and parts[2:] == unit:
                value = optional(int, parts[1])
                if value is None:
                    continue
                values[parts[0]] = value
                if len(values) == len(names):
                    break
    except (OSError, ValueError):
        # A later read failure does not erase counters already observed.
        if not values:
            raise
    return [pages(values.get(name), size) for name in names]


def linux_memory(raw):
    ram, available, total, free = linux_counters(
        raw, ("MemTotal:", "MemAvailable:", "SwapTotal:", "SwapFree:"), ["kB"], 1024)
    used = total - free if total is not None and free is not None and free <= total else None
    return dict(ram_total_bytes=ram, ram_available_bytes=available,
                swap_total_bytes=total, swap_used_bytes=used)


def linux_stalls(raw):
    # Use the kernel's 10-second PSI averages, not its cumulative stall time.
    some = 0
    try:
        for line in text_lines(raw):
            parts = line.split(None, 2)
            if len(parts) >= 2 and parts[0] in ("some", "full") and parts[1].startswith("avg10="):
                percentage = optional(float, parts[1][6:])
                if percentage is not None and 0 <= percentage <= 100:
                    if parts[0] == "some":
                        some = max(some, percentage)
                    if parts[0] == "full" and percentage >= 1:
                        return "critical"
    except (OSError, ValueError):
        # A later read failure does not erase an observed stall.
        if some < 1:
            raise
    return "elevated" if some >= 1 else "unknown"


class Linux:
    platform = "linux"
    supplies = Path("/sys/class/power_supply")

    def __init__(self):
        cpus = optional(lambda: os.sched_getaffinity(0))
        count = os.cpu_count()
        self.threads = len(cpus) if cpus else count
        self.selected = cpus if cpus and (count is None or len(cpus) < count) else None
        self.page = optional(os.sysconf, "SC_PAGE_SIZE")

    def snapshot(self):
        cpu = optional(lambda: linux_cpu(proc("stat"), self.selected))
        swap = optional(lambda: linux_counters(proc("vmstat"), ("pswpin", "pswpout"), [], self.page))
        return (cpu, *(swap or [None, None]))

    def memory(self):
        values = optional(lambda: linux_memory(proc("meminfo"))) or linux_memory("")
        signal = memory_signal(values["ram_total_bytes"], values["ram_available_bytes"])
        stalls = optional(lambda: linux_stalls(proc("pressure/memory"))) if signal != "critical" else None
        values["memory_pressure"] = strongest(signal, stalls or "unknown")
        return values

    def on_battery(self):
        def told(supply, name):
            return optional(lambda: (supply / name).read_text().strip())
        # The battery of a mouse has the scope Device.
        unknown = False
        try:
            for supply in self.supplies.iterdir():
                kind = told(supply, "type")
                if kind is None:
                    unknown = True
                if kind != "Battery":
                    continue
                status = told(supply, "status")
                if (status in ("Charging", "Full", "Not charging") or told(supply, "scope") == "Device"
                        or told(supply, "present") == "0"):
                    continue
                if status == "Discharging":
                    return True
                unknown = True
        except FileNotFoundError:
            return False
        return None if unknown else False

    def identity(self):
        return linux_identity()


class MachVM(c.Structure):
    # mach/vm_statistics.h, vm_statistics64 rev2. The first four counts
    # precede nine uint64 lifetime event counters.
    _fields_ = [("free", UINT), ("active", UINT), ("inactive", UINT), ("wired", UINT),
                ("events", U64 * 9), ("purgeable", UINT), ("speculative", UINT),
                ("decompressed", U64), ("compressed", U64), ("swapins", U64), ("swapouts", U64),
                ("compressor", UINT), ("throttled", UINT), ("external", UINT), ("internal", UINT),
                ("uncompressed", U64), ("swapped", U64)]


class MachSwap(c.Structure):
    _fields_ = [("total", U64), ("available", U64), ("used", U64), ("page_size", UINT),
                ("encrypted", UINT)]


def mac_memory(total, vm, page_size, swap, level):
    # The Mach free count already includes speculative pages. Inactive is
    # an estimate of reclaimable pages. Native pressure takes precedence.
    available = pages(vm.free + vm.inactive, page_size) if vm else None
    signal = {1: "normal", 2: "elevated", 4: "critical", 8: "critical"}.get(level)
    return dict(ram_total_bytes=total, ram_available_bytes=available,
                swap_total_bytes=swap.total if swap else None, swap_used_bytes=swap.used if swap else None,
                compressed_bytes=pages(vm.compressor, page_size) if vm else None,
                memory_pressure=signal or memory_signal(total, available))


def ask(argv):
    # The reply of a system tool. It sees a fixed environment and gets five seconds.
    expired = []
    timer = None
    try:
        with subprocess.Popen(argv, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                              stderr=subprocess.DEVNULL, env=PROBE_ENV, start_new_session=True) as probe:
            def kill():
                expired.append(True)
                # A helper of the probe can hold its output open. End the whole group (SIGKILL).
                optional(lambda: os.killpg(probe.pid, 9))
                probe.kill()

            timer = threading.Timer(5, kill)
            timer.start()
            reply = probe.stdout.read(64 * 1024 + 1)
            if len(reply) > 64 * 1024:
                kill()
                raise ValueError
    finally:
        # A probe can close its output and go on. The limit covers the wait for its end.
        if timer is not None:
            timer.cancel()
    if expired:
        raise subprocess.TimeoutExpired(argv, 5, output=reply)
    if probe.returncode:
        raise subprocess.CalledProcessError(probe.returncode, argv, output=reply)
    return reply


class Mac:
    platform = "macos"

    def __init__(self):
        self.lib = c.CDLL(None)
        self.threads = os.cpu_count()
        self.page = optional(os.sysconf, "SC_PAGE_SIZE")
        self.lib.mach_host_self.restype = UINT
        self.host = self.lib.mach_host_self()
        self.vm = None

    def close(self):
        task = UINT.in_dll(self.lib, "mach_task_self_")
        self.lib.mach_port_deallocate(task, UINT(self.host))

    def sysctl(self, name, record):
        size = SIZE(c.sizeof(record))
        if self.lib.sysctlbyname(name, c.byref(record), c.byref(size), None, SIZE(0)) != 0:
            return None
        return record if size.value == c.sizeof(record) else None

    def sysctl_text(self, name):
        size = SIZE(0)
        key = name if isinstance(name, bytes) else name.encode()
        if self.lib.sysctlbyname(key, None, c.byref(size), None, SIZE(0)) != 0 or not size.value:
            return None
        buf = c.create_string_buffer(size.value)
        if self.lib.sysctlbyname(key, buf, c.byref(size), None, SIZE(0)) != 0:
            return None
        return label(buf.value.decode("utf-8", "replace").rstrip("\x00"))

    def identity(self):
        said = optional(lambda: ask(["system_profiler", "-detailLevel", "mini", "SPHardwareDataType"]).decode("utf-8", "replace"))
        return mac_identity(self.sysctl_text, said)

    def statistics(self, fn, flavor, record, minimum):
        count = UINT(c.sizeof(record) // c.sizeof(UINT))
        result = fn(UINT(self.host), flavor, c.byref(record), c.byref(count))
        return record if result == 0 and count.value >= minimum else None

    def snapshot(self):
        ticks = optional(self.statistics, self.lib.host_statistics, 3, (UINT * 4)(), 4)
        cpu = (ticks[0] + ticks[1] + ticks[3], ticks[2]) if ticks is not None else None
        # Rev1 includes swap and compressor counts. A shorter record lacks
        # the requested counters, so never interpret its zero padding as data.
        self.vm = optional(self.statistics, self.lib.host_statistics64, 4, MachVM(), 38)
        if self.vm is None:
            return cpu, None, None
        return cpu, pages(self.vm.swapins, self.page), pages(self.vm.swapouts, self.page)

    def memory(self):
        total = optional(self.sysctl, b"hw.memsize", U64())
        level = optional(self.sysctl, b"kern.memorystatus_vm_pressure_level", UINT())
        swap = optional(self.sysctl, b"vm.swapusage", MachSwap())
        return mac_memory(total.value if total is not None else None, self.vm, self.page, swap,
                          level.value if level is not None else None)

    def on_battery(self):
        lib = c.CDLL("/System/Library/Frameworks/IOKit.framework/IOKit")
        lib.IOPSGetTimeRemainingEstimate.restype = c.c_double
        # Only kIOPSTimeRemainingUnlimited is outside power. Unknown (-1) is a
        # battery whose time macOS still estimates, as just after unplugging.
        return lib.IOPSGetTimeRemainingEstimate() != -2

    def idle(self):
        """Seconds since somebody used the keyboard or the mouse, also when asked over SSH."""
        direct = optional(mac_idle)
        if direct is not None:
            return direct
        said = ask(["ioreg", "-c", "IOHIDSystem", "-d", "4", "-r"])
        return min(map(int, re.findall(rb'"HIDIdleTime" = (\d+)', said))) // 10**9


class Performance(c.Structure):
    # psapi.h PERFORMANCE_INFORMATION. All memory counts are in pages.
    _fields_ = [("cb", UINT), ("committed", SIZE), ("limit", SIZE), ("peak", SIZE),
                ("physical", SIZE), ("available", SIZE), ("cache", SIZE), ("kernel", SIZE),
                ("paged", SIZE), ("nonpaged", SIZE), ("page_size", SIZE), ("other", UINT * 3)]


class ProcessMemory(c.Structure):
    # psapi.h PROCESS_MEMORY_COUNTERS.
    _fields_ = [("cb", UINT), ("faults", UINT), ("peak", SIZE), ("used", SIZE), ("other", SIZE * 6)]


class PageFile(c.Structure):
    # psapi.h ENUM_PAGE_FILE_INFORMATION. All sizes are in pages.
    _fields_ = [("cb", UINT), ("reserved", UINT), ("total", SIZE), ("used", SIZE), ("peak", SIZE)]


class MemoryStatus(c.Structure):
    # MEMORYSTATUSEX's last six fields include commit limits. Never expose
    # those values as the size or usage of the backing page files.
    _fields_ = [("length", UINT), ("load", UINT), ("physical", U64), ("available", U64),
                ("unused", U64 * 5)]


class LastInput(c.Structure):
    _fields_ = [("cb", UINT), ("time", UINT)]


def windows_memory(stats, pagefiles):
    total, available, limit, used = (pages(count, stats.page_size) for count in
                                     (stats.physical, stats.available, stats.limit, stats.committed))
    signal = memory_signal(total, available)
    if limit and used is not None and used <= limit:
        signal = strongest(signal, memory_signal(limit, limit - used))
    # A dynamic commit limit can change during the read. Preserve the
    # remaining observations if the pair is temporarily inconsistent.
    used = within(used, limit)
    swap_total, swap_used = (pages(count, stats.page_size) for count in pagefiles or (None, None))
    return dict(ram_total_bytes=total, ram_available_bytes=available,
                swap_total_bytes=swap_total, swap_used_bytes=swap_used,
                commit_limit_bytes=limit, commit_used_bytes=used, memory_pressure=signal)


class Windows:
    platform = "windows"

    def __init__(self):
        self.kernel = c.WinDLL("kernel32")
        self.threads = optional(lambda: self.kernel.GetActiveProcessorCount(0xFFFF)) or os.cpu_count()

    def snapshot(self):
        # GetSystemTimes includes idle in kernel and reports just one
        # processor group on machines above 64 logical CPUs.
        idle, kernel, user = U64(), U64(), U64()
        cpu = None
        if self.threads and self.threads <= 64:
            ok = optional(self.kernel.GetSystemTimes, c.byref(idle), c.byref(kernel), c.byref(user))
            if ok and kernel.value >= idle.value:
                cpu = kernel.value - idle.value + user.value, idle.value
        return cpu, None, None

    def pagefiles(self):
        totals = [0, 0]

        # Do not decode filenames. The callback receives the unused name
        # as an opaque pointer, and only retains aggregate page counts.
        @c.WINFUNCTYPE(c.c_int, c.c_void_p, c.POINTER(PageFile), c.c_void_p)
        def count(_context, info, _name):
            if not totals or not info or info.contents.cb < c.sizeof(PageFile):
                totals.clear()
                return 0
            totals[0] += info.contents.total
            totals[1] += info.contents.used
            return 1

        ok = self.kernel.K32EnumPageFilesW(count, None)
        return totals if ok and totals else None

    def memory(self):
        stats = Performance()
        stats.cb = c.sizeof(stats)
        if optional(lambda: self.kernel.K32GetPerformanceInfo(c.byref(stats), stats.cb)):
            return windows_memory(stats, optional(self.pagefiles))
        fallback = MemoryStatus()
        fallback.length = c.sizeof(fallback)
        total = available = None
        if optional(self.kernel.GlobalMemoryStatusEx, c.byref(fallback)):
            total, available = fallback.physical, fallback.available
        return dict(ram_total_bytes=total, ram_available_bytes=available,
                    swap_total_bytes=None, swap_used_bytes=None, memory_pressure=memory_signal(total, available))

    def on_battery(self):
        status = (c.c_ubyte * 12)()  # SYSTEM_POWER_STATUS starts with ACLineStatus.
        ok = self.kernel.GetSystemPowerStatus(status)
        if ok and status[1] == 128:  # No system battery.
            return False
        return status[0] == 0 if ok and status[0] in (0, 1) else None

    def idle(self):
        user32 = c.WinDLL("user32")
        user32.GetLastInputInfo.argtypes = [c.POINTER(LastInput)]
        self.kernel.GetTickCount.restype = UINT
        info = LastInput(cb=c.sizeof(LastInput))
        if not user32.GetLastInputInfo(c.byref(info)):
            raise OSError
        return ((self.kernel.GetTickCount() - info.time) & 0xFFFFFFFF) // 1000

    def running(self):
        count, size, handle = 16384, UINT(), c.c_void_p
        self.kernel.OpenProcess.restype = handle
        while True:
            ids = (UINT * count)()
            if not self.kernel.K32EnumProcesses(ids, UINT(c.sizeof(ids)), c.byref(size)):
                return
            # A full buffer can mean that Windows left processes out.
            if size.value < c.sizeof(ids):
                break
            count *= 2
        path, length, memory = c.create_unicode_buffer(1024), UINT(), ProcessMemory()
        memory.cb = c.sizeof(memory)
        made, ended, kernel, user = U64(), U64(), U64(), U64()
        known = {}  # Many processes run the same file.
        for pid in ids[:size.value // c.sizeof(UINT)]:
            # PROCESS_QUERY_LIMITED_INFORMATION. Those of others stay closed.
            program = handle(self.kernel.OpenProcess(UINT(0x1000), 0, UINT(pid)))
            if not program:
                continue
            try:
                length.value = 1024
                if self.kernel.QueryFullProcessImageNameW(program, UINT(0), path, c.byref(length)):
                    file = path.value
                    if file not in known:
                        folder, _, name = file.rpartition("\\")
                        command = "/.lmstudio/" if "\\.lmstudio\\" in f"\\{folder}\\".lower() else name
                        known[file] = command if SERVER.match(command) else None
                    command = known[file]
                    if command \
                            and self.kernel.K32GetProcessMemoryInfo(program, c.byref(memory), memory.cb) \
                            and self.kernel.GetProcessTimes(program, *map(c.byref, (made, ended, kernel, user))):
                        yield memory.used, (kernel.value + user.value) / 1e7, command
            finally:
                self.kernel.CloseHandle(program)

    def disk(self, path):
        # shutil reports the free bytes of the whole volume. A quota can
        # leave this user less, so ask for what the caller may write.
        available, total, whole = U64(), U64(), U64()
        if not self.kernel.GetDiskFreeSpaceExW(str(path), c.byref(available), c.byref(total), c.byref(whole)):
            raise OSError
        return shutil._ntuple_diskusage(total.value, total.value - whole.value, available.value)

    def identity(self):
        keys = {}

        def read(path, name):
            if path not in keys:
                keys[path] = optional(lambda: winreg.OpenKey(winreg.HKEY_LOCAL_MACHINE, path))
            key = keys[path]
            return optional(lambda: winreg.QueryValueEx(key, name)[0]) if key is not None else None

        try:
            return windows_identity(read)
        finally:
            for key in keys.values():
                if key is not None:
                    optional(winreg.CloseKey, key)


def disk_fields(machine):
    platform = machine.platform if machine is not None else None
    usage = machine.disk if platform == "windows" else shutil.disk_usage
    folder = optional(home)
    disk = optional(usage, folder) if folder else None
    size, free = (disk.total, disk.free) if disk else (None, None)
    room = optional(mac_available, folder) if disk and platform == "macos" else None
    room = min(size, max(free, room or 0)) if disk else None
    storage = disk_signal(size, free, room)
    if storage == "unknown":
        size = free = room = None
    return dict(disk_total_bytes=size, disk_free_bytes=free,
                disk_available_bytes=room, disk_pressure=storage)


def sample(machine):
    before = machine.snapshot()
    # Time only the gap between the readings. A slow first reading must not
    # shorten it, or one tick of work would look like a saturated machine.
    # Nor may it count as part of the gap, or the rates would be too low.
    start = time.monotonic()
    time.sleep(SAMPLE_SECONDS)
    end = time.monotonic()
    after = machine.snapshot()
    elapsed = end - start
    memory = machine.memory()
    total = memory.get("ram_total_bytes") or optional(
        lambda: pages(os.sysconf("SC_PHYS_PAGES"), os.sysconf("SC_PAGE_SIZE")))
    missing = []
    if not machine.threads or machine.threads < 1:
        missing.append("CPU thread count")
    if not total or total < 1:
        missing.append("total memory")
    if missing:
        print(f"Compute sampling could not read {' or '.join(missing)}. "
              "Check that system counters are readable (such as /proc on Linux) and try again.", file=sys.stderr)
        raise ExplainedError
    memory["ram_total_bytes"] = total
    available = memory["ram_available_bytes"] = within(memory.get("ram_available_bytes"), total)
    if memory.get("memory_pressure") == "unknown":
        memory["memory_pressure"] = memory_signal(total, available)
    memory["swap_used_bytes"] = within(memory.get("swap_used_bytes"), memory.get("swap_total_bytes"))
    load = optional(lambda: os.getloadavg()[0]) if machine.platform != "windows" else None
    if load is not None and (not math.isfinite(load) or load < 0):
        load = None
    # A sleep/wake boundary can make a short sample stale. Keep current
    # memory, discard rates outside the observation window. A saturated
    # machine wakes this process late, so leave room to still report it.
    timely = 0.2 <= elapsed <= 2
    cpu = busy(before[0], after[0]) if timely else None
    disk = disk_fields(machine)
    storage = disk["disk_pressure"]
    host = pressure(memory["memory_pressure"], cpu, load, machine.threads)
    # Windows has no ps.
    programs = getattr(machine, "running", running)
    return {
        "version": 1, "platform": machine.platform, "observed_at": int(time.time()),
        "sample_ms": round(elapsed * 1000), "cpu_threads": machine.threads, "cpu_busy_bps": cpu,
        "load_1m": round(load, 3) if load is not None else None,
        "compressed_bytes": None, "commit_limit_bytes": None, "commit_used_bytes": None,
        "swap_in_bytes_per_sec": rate(before[1], after[1], elapsed) if timely else None,
        "swap_out_bytes_per_sec": rate(before[2], after[2], elapsed) if timely else None,
        **disk,
        "pressure": strongest(host, storage) if storage in ("critical", "elevated") else host,
        "model_servers": optional(lambda: model_servers(programs())) or [],
        "on_battery": optional(lambda: machine.on_battery()),
        "idle_seconds": optional(lambda: machine.idle()),
        "model": None, "processor": None,
        **{k: v for k, v in (optional(getattr(machine, "identity", lambda: {})) or {}).items()
           if k in ("model", "processor")},
        **memory,
    }


def collect(disk_only=False):
    if sys.platform == "darwin":
        machine = Mac()
    elif sys.platform == "win32":
        machine = Windows()
    elif sys.platform.startswith("linux"):
        machine = None if disk_only else Linux()
    else:
        if not disk_only:
            # The fixed reply looks like a failed reading, which invites a retry.
            print(f"Compute sampling does not support the {sys.platform} system. "
                  "Retrying will not help. Use a macOS, Linux or Windows computer.", file=sys.stderr)
            raise ExplainedError
        machine = None
    try:
        return disk_fields(machine) if disk_only else sample(machine)
    finally:
        if isinstance(machine, Mac):
            optional(machine.close)


def open_unfollowed(path):
    flags = os.O_RDONLY | getattr(os, "O_BINARY", 0) | getattr(os, "O_NONBLOCK", 0)
    nofollow = getattr(os, "O_NOFOLLOW", 0)
    if nofollow:
        return os.open(path, flags | nofollow)
    # Windows has no such flag. It can open a link itself, never what it points to.
    kernel = c.WinDLL("kernel32")
    import msvcrt
    kernel.CreateFileW.restype = c.c_void_p
    kernel.CreateFileW.argtypes = [c.c_wchar_p, UINT, UINT, c.c_void_p, UINT, UINT, c.c_void_p]
    # GENERIC_READ, shared with all, OPEN_EXISTING, FILE_FLAG_OPEN_REPARSE_POINT.
    handle = kernel.CreateFileW(str(path), 0x80000000, 7, None, 3, 0x00200000, None)
    if handle == c.c_void_p(-1).value:
        raise OSError
    try:
        return msvcrt.open_osfhandle(handle, flags)
    except OSError:
        kernel.CloseHandle(c.c_void_p(handle))
        raise


def read_unfollowed(path, limit, seen=None):
    # All bytes of a small regular file. With seen, it has to be that same file.
    with os.fdopen(open_unfollowed(path), "rb") as file:
        found = os.fstat(file.fileno())
        if not stat.S_ISREG(found.st_mode) or (seen and not os.path.samestat(seen, found)):
            raise ValueError
        raw = file.read(limit + 1)
    if len(raw) > limit:
        raise ValueError
    return raw


def spool():
    # What Spool's own updater wrote down about the command line here.
    # Open the regular file that was seen, never a symlink put in its place.
    path = home() / ".local/share/spool/updates/auto.json"
    before = os.stat(path, follow_symlinks=False)
    if not stat.S_ISREG(before.st_mode):
        raise ValueError
    raw = read_unfollowed(path, 64 * 1024, before)
    try:
        record = json.loads(raw)
    except ValueError:
        message = ("Compute sampling could not read the Spool update record because it is not valid JSON. "
                   "Update or reinstall Spool to replace it and try again.")
        optional(lambda: print(message, file=sys.stderr))
        raise
    for place in record["places"].values():
        if not isinstance(place, dict) or place.get("kind") != "cli":
            continue
        version = place.get("version")
        if (isinstance(version, str) and len(version) <= 64 and SPOOL_VERSION.fullmatch(version)
                and not PRIVATE.search(version)):
            return {"spool": version}
    return {}


def main(argv=()):
    # With no error stream, print would put its words into the report.
    sys.stderr = sys.stderr or io.StringIO()
    try:
        if list(argv) == ["--disk-only"]:
            report = collect(disk_only=True)
        elif argv:
            print("Compute sampling does not understand its arguments. "
                  "Run it with no arguments, or with --disk-only for only disk data.", file=sys.stderr)
            raise ExplainedError
        else:
            report = {**collect(), **(optional(spool) or {})}
        if report.get("disk_pressure") == "unknown":
            optional(lambda: print("Compute sampling could not read the disk of the home folder. "
                                   "Check that HOME (USERPROFILE on Windows) is the full path of a "
                                   "readable folder and try again.", file=sys.stderr))
        payload = json.dumps(report, separators=(",", ":"), allow_nan=False)
        status = 0
    except Exception as error:
        if not isinstance(error, ExplainedError):
            if isinstance(error, MemoryError):
                message = "Compute sampling ran out of memory. Free memory or raise the memory limit and try again."
            elif isinstance(error, OSError) and error.errno in (errno.EMFILE, errno.ENFILE):
                message = "Compute sampling reached an open-file limit. Close unused programs or raise the open-file limit and try again."
            else:
                message = "Compute sampling failed. Check that system counters are readable and try again."
            optional(lambda: print(message, file=sys.stderr))
        payload, status = '{"version":1,"error":"compute_unavailable"}', 1
    try:
        print(payload)
        sys.stdout.flush()
    except (OSError, ValueError, AttributeError) as error:  # A closed descriptor leaves stdout as None.
        denied = "permission to write the output was denied. Choose a writable output destination and try again"
        reason = ("the reader closed the pipe. Try again with a reader that stays open until the report is written"
                  if isinstance(error, BrokenPipeError) or (
                      # Windows can report a closed pipe as an invalid argument.
                      sys.platform == "win32" and getattr(error, "errno", None) == errno.EINVAL) else {
                      errno.EFBIG: "the output file reached its size limit. Choose another output file or raise the file size limit and try again",
                      errno.ENOSPC: "the output device is full. Free space on that device and try again",
                      getattr(errno, "EDQUOT", -1): "the output quota is exhausted. Free space within your quota or choose another output destination and try again",
                      errno.EROFS: "the output filesystem is read-only. Choose an output destination on a writable filesystem and try again",
                      errno.EACCES: denied, errno.EPERM: denied,
                  }.get(getattr(error, "errno", None),
                        "the output is not writable. Choose a writable output destination and try again"))
        optional(lambda: print(f"Compute sampling could not write its report because {reason}.",
                               file=sys.stderr))
        optional(lambda: sys.stdout.close())
        return 1
    return status


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
