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
import subprocess
from functools import cached_property, lru_cache
from itertools import groupby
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
SERVER_BYTES = re.compile(rb"ollama|omlx|llama-server|mlx_lm|vllm|lm studio|\.lmstudio/", re.I)
SERVER = re.compile(r"(?:\S*/)?(?:python[\d.]* (?:-\S+ )*(?:\S*/)?)?(ollama(?:_llama_server)?|omlx|llama-server|mlx_lm|vllm)"
                    r"(?:[-.:][\w:.-]*)?(?: |$)|(?:\S*/)?(lm studio)\.(?:app/|exe$)|\S*/(\.lmstudio)/", re.I)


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
    lib, ref = c.CDLL("/System/Library/Frameworks/CoreFoundation.framework/CoreFoundation"), c.c_void_p
    lib.CFNumberGetValue.restype = c.c_bool
    lib.CFNumberGetValue.argtypes = [ref, c.c_long, ref]
    lib.CFRelease.argtypes, lib.CFRelease.restype = [ref], None
    return lib, ref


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
        if lib.CFURLCopyResourcePropertyForKey(url, key, c.byref(number), None) and number:
            if not lib.CFNumberGetValue(number, 4, c.byref(value)):  # kCFNumberSInt64Type
                return None
    finally:
        if number:
            lib.CFRelease(number)
        lib.CFRelease(url)
    return value.value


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
        if not key:
            raise ValueError
        matching = iokit.IOServiceMatching(b"IOHIDSystem")
        if not matching:
            raise ValueError
        service = iokit.IOServiceGetMatchingService(0, matching)
        if not service:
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
    r"(?:[0-9a-f]{2}[:-]){5}[0-9a-f]{2}|(?:[0-9a-f]{4}\.){2}[0-9a-f]{4}|"
    r"[0-9a-f]{32}|[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}|"
    r"\S+@(?:[\w-]+\.)+[a-z]{2,}|[/\\](?:home|users)[/\\]|"
    r"serial|\bs/n\b|uuid|udid|(?:asset|service).?tag|"
    r"(?:\b|_)(?:user|owner|host|api[ _-]?key|key|password|passwd|token|secret)\s*[:=]|"
    r"user.?name|host.?name|computer.?name|(?:device|machine).?name|registered.?owner|log[io]n|account.?name",
    re.I)
BLANK = re.compile(
    r"^(to be filled by o\.?e\.?m\.?|default string|system product name|not specified|"
    r"none|n/?a|unknown|null|0+)$",
    re.I)


def label(text, limit=80):
    # A name a person knows. Anything that looks private is dropped whole.
    if not isinstance(text, str):
        return None
    text = text.strip()
    if len(text.splitlines()) > 1:
        return None
    text = " ".join(text.split())
    if not text or len(text) > limit or PRIVATE.search(text) or BLANK.match(text):
        return None
    if not text.isprintable() or "\ufffd" in text:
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
    return label(optional(Path(path).read_text, "utf-8", "replace"))


def linux_processor(raw):
    lines = raw.splitlines() if isinstance(raw, str) else raw or ()
    for line in lines:
        key, _, value = line.partition(":")
        if key.strip().lower() in ("model name", "cpu model", "hardware"):
            found = label(value)
            if found:
                return found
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
    for line in (text or "").splitlines():
        key, _, value = line.partition(":")
        key = key.strip()
        if key in ("Model Name", "Chip", "Processor Name"):
            found[key] = label(value)
    return found


def mac_identity(sysctl=None, profile=None):
    said = mac_profile(profile) if profile is not None else {}
    model = said.get("Model Name")
    chip = said.get("Chip") or said.get("Processor Name")
    if not chip:
        chip = label(sysctl("machdep.cpu.brand_string") if sysctl else None)
    if chip and chip.lower().startswith("apple "):
        chip = chip[6:].strip() or chip
    if not model:
        # The identifier is not the name a person knows, but it is better than nothing.
        model = label(sysctl("hw.model") if sysctl else None)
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
    if maker and maker.lower() not in model.lower() and maker.lower() not in (
            "microsoft corporation", "o.e.m.", "to be filled by o.e.m."):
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
    @lru_cache(maxsize=64)
    def server_match(command):
        return SERVER.match(command)

    found = {}
    for memory, seconds, command in programs:
        match = server_match(command)
        if not match:
            continue
        row = found.setdefault(SERVERS[match[match.lastindex].lower()], [0, 0])
        row[0] += memory
        row[1] += seconds * 1000
    return [dict(name=name, memory_bytes=memory, cpu_ms=round(ms))
            for name, (memory, ms) in sorted(found.items()) if memory >= GIB]


def running():
    # Memory in KiB, and the time as [days-][hours:]minutes:seconds.
    # Without -ww, macOS cuts long lines when there is no terminal.
    command = ["ps", "-A", "-ww", "-o", "rss=", "-o", "time=", "-o", "args="]
    # Every command line of the computer can be long. Never hold them all.
    timer = None
    last_command = match = None

    @lru_cache(maxsize=64)
    def cpu_seconds(clock):
        days, sep, rest = clock.rpartition("-")
        value = 0
        for part in rest.split(":"):
            value = value * 60 + float(part)
        if sep:
            value += int(days) * 86400
        return value

    @lru_cache(maxsize=64)
    def server_match(command):
        return SERVER.match(command)

    try:
        with subprocess.Popen(command, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                              stderr=subprocess.DEVNULL, env=PROBE_ENV) as ps:
            timer = threading.Timer(5, ps.kill)
            timer.start()
            for line, copies in groupby(ps.stdout):
                if not SERVER_BYTES.search(line):
                    continue
                text = line.decode("utf-8", "replace").rstrip("\r\n")
                memory, clock, command = (text.split(None, 2) + ["", ""])[:3]
                if command != last_command:
                    last_command, match = command, server_match(command)
                if not match:
                    continue
                try:
                    memory_bytes = int(memory) * 1024
                    seconds = cpu_seconds(clock)
                except (ValueError, OverflowError):
                    continue
                if memory_bytes < 0 or not math.isfinite(seconds) or seconds < 0:
                    continue
                for _ in copies:
                    yield memory_bytes, seconds, command
    finally:
        if timer is not None:
            timer.cancel()
    if ps.returncode:
        raise subprocess.CalledProcessError(ps.returncode, "ps")


def proc(name):
    file = (Path("/proc") / name).open("rb")

    def lines():
        read = 0
        with file:
            while line := optional(file.readline, 1024 * 1024 + 1 - read):
                read += len(line)
                if read > 1024 * 1024:
                    return
                yield line.decode("ascii", "replace")

    return lines()


def linux_lines(raw):
    return io.StringIO(raw) if isinstance(raw, str) else (raw or ())


FIRST_FIELD = re.compile(r"\S+")


def linux_cpu(raw, selected=None):
    # Linux accounts guest time in user/nice. Include steal time as unavailable
    # capacity. I/O wait is idle CPU time, not additional user/system time.
    wanted = {"cpu"} if selected is None else {f"cpu{n}" for n in selected}
    if not wanted:
        return None
    work = idle = 0
    for line in linux_lines(raw):
        # A small affinity mask can leave most CPUs outside the sample.
        match = FIRST_FIELD.search(line)
        if not match or match[0] not in wanted:
            continue
        parts = line.split()
        counters = parts[1:9]
        if len(counters) < 4 or any(len(value) > 20 or not value.isdecimal() for value in counters):
            return None
        numbers = list(map(int, counters))
        if max(numbers) >= 2**64:
            return None
        idle += sum(numbers[3:5])
        work += sum(numbers[:3]) + sum(numbers[5:])
        wanted.remove(parts[0])
        if not wanted:
            return work, idle
    return None


def linux_counters(raw, names, unit, size):
    # Bytes for each name, in order. Stop reading once all are found.
    values = {}
    names = tuple(names)
    for line in linux_lines(raw):
        if not line.lstrip().startswith(names):
            continue
        parts = line.split()
        if len(parts) > 1 and parts[0] in names and parts[1].isdigit() and parts[2:] == unit:
            # A 64-bit counter needs at most 20 decimal digits.
            value = within(pages(int(parts[1]), size), 2**64 - 1) if len(parts[1]) <= 20 else None
            if value is None:
                continue
            values[parts[0]] = value
            if len(values) == len(names):
                break
    return [values.get(name) for name in names]


def linux_memory(raw):
    ram, available, total, free = linux_counters(
        raw, ("MemTotal:", "MemAvailable:", "SwapTotal:", "SwapFree:"), ["kB"], 1024)
    used = total - free if total is not None and free is not None and free <= total else None
    return dict(ram_total_bytes=ram, ram_available_bytes=available,
                swap_total_bytes=total, swap_used_bytes=used)


def linux_stalls(raw):
    # Use the kernel's 10-second PSI averages, not its cumulative stall time.
    levels = {}
    for line in linux_lines(raw):
        parts = line.split()
        if len(parts) >= 2 and parts[1].startswith("avg10="):
            percentage = optional(float, parts[1][6:])
            if percentage is not None and 0 <= percentage <= 100:
                levels[parts[0]] = percentage
    if levels.get("full", 0) >= 1:
        return "critical"
    if levels.get("some", 0) >= 1:
        return "elevated"
    return "unknown"


class Linux:
    platform = "linux"
    supplies = Path("/sys/class/power_supply")

    def __init__(self):
        cpus = optional(lambda: os.sched_getaffinity(0))
        self.threads = len(cpus) if cpus else os.cpu_count()
        self.selected = cpus if cpus and self.threads != os.cpu_count() else None
        self.page = optional(os.sysconf, "SC_PAGE_SIZE")

    def snapshot(self):
        cpu = optional(lambda: linux_cpu(proc("stat"), self.selected))
        if self.page is None or self.page <= 0:
            return cpu, None, None
        swap = optional(lambda: linux_counters(proc("vmstat"), ("pswpin", "pswpout"), [], self.page))
        return (cpu, *(swap or [None, None]))

    def memory(self):
        values = optional(lambda: linux_memory(proc("meminfo"))) or linux_memory("")
        signal = memory_signal(values["ram_total_bytes"], values["ram_available_bytes"])
        if signal != "critical":
            stalls = optional(lambda: linux_stalls(proc("pressure/memory")))
            signal = strongest(signal, stalls or "unknown")
        values["memory_pressure"] = signal
        return values

    def on_battery(self):
        def told(supply, name):
            return optional(lambda: (supply / name).read_text().strip())
        # The battery of a mouse has the scope Device.
        result = False
        for supply in self.supplies.iterdir():
            kind = told(supply, "type")
            if kind != "Battery":
                if kind in (None, "", "Unknown") and told(supply, "scope") != "Device":
                    result = None
                continue
            status = told(supply, "status")
            if status in ("Charging", "Full", "Not charging") or told(supply, "scope") == "Device":
                continue
            if status == "Discharging":
                return True
            result = None
        return result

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
    result = subprocess.run(argv, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                            timeout=5, env=PROBE_ENV)
    result.check_returncode()
    return result.stdout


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
        return lib.IOPSGetTimeRemainingEstimate() != -2  # kIOPSTimeRemainingUnlimited

    def idle(self):
        """Seconds since somebody used the keyboard or the mouse, also when asked over SSH."""
        direct = optional(mac_idle)
        if direct is not None:
            return direct
        argv = ["ioreg", "-c", "IOHIDSystem", "-d", "4", "-r"]
        said = ask(argv)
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
    _fields_ = [("cb", UINT), ("reserved", UINT), ("total", SIZE), ("used", SIZE), ("peak", SIZE)]


class MemoryStatus(c.Structure):
    # MEMORYSTATUSEX's last six fields include commit limits. Never expose
    # those values as the size or usage of the backing page files.
    _fields_ = [("length", UINT), ("load", UINT), ("physical", U64), ("available", U64),
                ("unused", U64 * 5)]


def windows_memory(stats, pagefiles):
    total, available, limit, used = (pages(count, stats.page_size) for count in
                                     (stats.physical, stats.available, stats.limit, stats.committed))
    signal = memory_signal(total, available)
    if limit and used is not None:
        signal = strongest(signal, memory_signal(limit, max(0, limit - used)))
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

    @cached_property
    def threads(self):
        return optional(lambda: self.kernel.GetActiveProcessorCount(0xFFFF)) or os.cpu_count()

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
        ok = optional(self.kernel.GlobalMemoryStatusEx, c.byref(fallback))
        total, available = (fallback.physical, fallback.available) if ok else (None, None)
        return dict(ram_total_bytes=total, ram_available_bytes=available,
                    swap_total_bytes=None, swap_used_bytes=None,
                    memory_pressure=memory_signal(total, available))

    def on_battery(self):
        status = (c.c_ubyte * 12)()  # SYSTEM_POWER_STATUS starts with ACLineStatus.
        known = self.kernel.GetSystemPowerStatus(status) and status[0] in (0, 1)
        return status[0] == 0 if known else None

    def running(self):
        ids, size, handle = (UINT * 16384)(), UINT(), c.c_void_p
        self.kernel.OpenProcess.restype = handle
        if not self.kernel.K32EnumProcesses(ids, UINT(c.sizeof(ids)), c.byref(size)):
            return
        path, length, memory = c.create_unicode_buffer(1024), UINT(), ProcessMemory()
        memory.cb = c.sizeof(memory)
        made, ended, kernel, user = U64(), U64(), U64(), U64()
        length_ref, memory_ref = c.byref(length), c.byref(memory)
        time_refs = tuple(map(c.byref, (made, ended, kernel, user)))

        # Different paths can share a name. Distinguish .lmstudio before caching it.
        @lru_cache(maxsize=64)
        def is_server(command):
            return SERVER.match(command) is not None

        previous = match = None
        # PROCESS_QUERY_LIMITED_INFORMATION. Those of others stay closed.
        rights, flags = UINT(0x1000), UINT(0)
        pid, program = UINT(), handle()
        for index in range(min(len(ids), size.value // c.sizeof(UINT))):
            pid.value = ids[index]
            program.value = self.kernel.OpenProcess(rights, 0, pid)
            if not program:
                continue
            try:
                length.value = 1024
                if self.kernel.QueryFullProcessImageNameW(program, flags, path, length_ref):
                    image = path.value
                    if image != previous:
                        previous = image
                        folder, _, name = image.rpartition("\\")
                        command = "/.lmstudio/" if ".lmstudio" in folder.lower().split("\\") else name
                        match = is_server(command)
                    if match \
                            and self.kernel.K32GetProcessMemoryInfo(program, memory_ref, memory.cb) \
                            and self.kernel.GetProcessTimes(program, *time_refs):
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
        def read(path, name):
            key = optional(lambda: winreg.OpenKey(winreg.HKEY_LOCAL_MACHINE, path))
            if key is None:
                return None
            try:
                return optional(lambda: winreg.QueryValueEx(key, name)[0])
            finally:
                winreg.CloseKey(key)

        return windows_identity(read)


def crowded(folder):
    # A disk that was made for a fixed number of files takes no other once they are used up,
    # whatever room it has. Some kinds have no such number and say 0.
    disk = os.statvfs(folder)
    return disk.f_favail < min(disk.f_files / 100, 10_000)


def disk_fields(machine):
    usage = machine.disk if machine.platform == "windows" else shutil.disk_usage
    folder = optional(home)
    disk = optional(usage, folder) if folder else None
    size, free = (disk.total, disk.free) if disk else (None, None)
    if disk and machine.platform == "linux" and optional(crowded, folder):
        free = 0
    room = optional(mac_available, folder) if disk and machine.platform == "macos" else None
    room = min(size, max(free, room or 0)) if disk else None
    storage = disk_signal(size, free, room)
    if storage == "unknown":
        size = free = room = None
    return dict(disk_total_bytes=size, disk_free_bytes=free,
                disk_available_bytes=room, disk_pressure=storage)


def explain(message):
    # print with file=None would mix the diagnostic into the JSON on stdout.
    optional(lambda: sys.stderr.write(message + "\n"))


# These failures have already been explained on stderr.
class ReportedValueError(ValueError):
    pass


class ReportedOSError(OSError):
    pass


def sample(machine):
    missing = []
    if not machine.threads or machine.threads < 1:
        missing.append("CPU thread count")
    else:
        before = machine.snapshot()
        # Time only the gap between the readings. A slow first reading must not
        # shorten it, or one tick of work would look like a saturated machine.
        # Nor may it count as part of the gap, or the rates would be too low.
        start = time.monotonic()
        time.sleep(SAMPLE_SECONDS)
        elapsed = time.monotonic() - start
        # A sleep/wake boundary can make a short sample stale. Keep current
        # memory, discard rates outside the observation window. A saturated
        # machine wakes this process late, so leave room to still report it.
        timely = 0.2 <= elapsed <= 2
        # The Mac also gets current memory counts from the second snapshot.
        after = machine.snapshot() if timely or machine.platform == "macos" else None
    memory = machine.memory()
    total = memory.get("ram_total_bytes") or optional(
        lambda: pages(os.sysconf("SC_PHYS_PAGES"), os.sysconf("SC_PAGE_SIZE")))
    if not total or total < 1:
        missing.append("total memory")
    if missing:
        explain(f"Compute sampling could not read {' or '.join(missing)}. "
                "Check that system counters are readable (such as /proc on Linux) and try again.")
        raise ReportedValueError
    available = memory["ram_available_bytes"] = within(memory.get("ram_available_bytes"), total)
    if memory.get("memory_pressure") == "unknown" or (
            machine.platform == "linux" and not memory.get("ram_total_bytes")):
        memory["memory_pressure"] = strongest(memory["memory_pressure"], memory_signal(total, available))
    memory["ram_total_bytes"] = total
    memory["swap_used_bytes"] = within(memory.get("swap_used_bytes"), memory.get("swap_total_bytes"))
    load = optional(lambda: os.getloadavg()[0]) if machine.platform != "windows" else None
    if load is not None and (not math.isfinite(load) or load < 0):
        load = None
    cpu = busy(before[0], after[0]) if timely else None
    disk = disk_fields(machine)
    storage = disk["disk_pressure"]
    host = pressure(memory["memory_pressure"], cpu, load, machine.threads)
    # Windows has no ps.
    programs = getattr(machine, "running", running)
    servers = optional(lambda: model_servers(programs()))
    if servers is None:
        explain("Compute sampling could not inspect running processes. "
                "Model servers are missing from the report. "
                "Check that the system process list is readable and try again.")
        servers = []
    return {
        "version": 1, "platform": machine.platform, "observed_at": int(time.time()),
        "sample_ms": round(elapsed * 1000), "cpu_threads": machine.threads, "cpu_busy_bps": cpu,
        "load_1m": round(load, 3) if load is not None else None,
        "compressed_bytes": None, "commit_limit_bytes": None, "commit_used_bytes": None,
        "swap_in_bytes_per_sec": rate(before[1], after[1], elapsed) if timely else None,
        "swap_out_bytes_per_sec": rate(before[2], after[2], elapsed) if timely else None,
        **disk,
        "pressure": strongest(host, storage) if storage in ("critical", "elevated") else host,
        "model_servers": servers,
        "on_battery": optional(lambda: machine.on_battery()),
        "idle_seconds": optional(lambda: machine.idle()),
        "model": None, "processor": None,
        **{k: v for k, v in (optional(getattr(machine, "identity", lambda: {})) or {}).items()
           if k in ("model", "processor")},
        **memory,
    }


def collect(disk_only=False):
    # Only Windows needs an instance to read the disk.
    if sys.platform == "darwin":
        machine = Mac if disk_only else Mac()
    elif sys.platform == "win32":
        machine = Windows()
    elif sys.platform.startswith("linux"):
        machine = Linux if disk_only else Linux()
    else:
        # The fixed reply looks like a failed reading, which invites a retry.
        explain(f"Compute sampling does not support the {sys.platform} system. "
                "Retrying will not help. Use a macOS, Linux or Windows computer.")
        raise ReportedOSError
    try:
        return disk_fields(machine) if disk_only else sample(machine)
    finally:
        if isinstance(machine, Mac):
            optional(machine.close)


def spool():
    # What Spool's own updater wrote down about the command line here.
    path = home() / ".local/share/spool/updates/auto.json"
    if path.is_symlink():
        raise ValueError

    def opener(name, flags):
        return os.open(name, flags | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_NONBLOCK", 0))

    with open(path, "rb", opener=opener) as file:
        raw = file.read(64 * 1024 + 1)
    if len(raw) > 64 * 1024:
        raise ValueError
    record = json.loads(raw)
    for place in record["places"].values():
        if not isinstance(place, dict) or place.get("kind") != "cli":
            continue
        version = place.get("version")
        if isinstance(version, str) and len(version) <= 64 and SPOOL_VERSION.fullmatch(version):
            return {"spool": version}
    return {}


def main(argv=()):
    if sys.stdout is None:
        explain("Compute sampling has no standard output. "
                "Redirect stdout to a writable file or pipe and try again.")
        return 1
    if (optional(getattr, sys.stdout, "closed", False) is not False
            or optional(lambda: sys.stdout.writable()) is False):
        explain("Compute sampling could not write its report because the output is not writable. "
                "Redirect stdout to a writable file or pipe and try again.")
        return 1
    try:
        if list(argv) == ["--disk-only"]:
            report = collect(disk_only=True)
            if report["disk_pressure"] == "unknown":
                explain("Compute sampling could not measure space on the home volume. "
                        "Check that the home directory path is absolute and accessible, then try again.")
        elif argv:
            explain("Compute sampling does not understand its arguments. "
                    "Run it with no arguments, or with --disk-only for only disk data.")
            raise ReportedValueError
        else:
            report = {**collect(), **(optional(spool) or {})}
        payload = json.dumps(report, separators=(",", ":"), allow_nan=False)
        status = 0
    except Exception as error:
        if not isinstance(error, (ReportedValueError, ReportedOSError)):
            explain("Compute sampling failed. Check that system counters are readable and try again.")
        payload, status = '{"version":1,"error":"compute_unavailable"}', 1
    try:
        print(payload, flush=True)
    except (OSError, ValueError) as error:
        if isinstance(error, BrokenPipeError):
            reason, target = "the reader closed the pipe", "a writable file"
        elif getattr(error, "errno", None) == errno.ENOSPC:
            reason, target = "the output device is full", "a volume with free space"
        elif hasattr(errno, "EDQUOT") and getattr(error, "errno", None) == errno.EDQUOT:
            reason, target = "the disk quota is exhausted", "another volume or a pipe"
        else:
            reason, target = "the output is not writable", "a writable file or pipe"
        explain(f"Compute sampling could not write its report because {reason}. "
                f"Redirect stdout to {target} and try again.")
        optional(lambda: sys.stdout.close())
        return 1
    return status


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
