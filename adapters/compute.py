#!/usr/bin/env python3
"""One private, host-wide compute sample. Run with python3 -I -S - < compute.py."""

from __future__ import annotations

import ctypes as c
import json
import math
import os
import shutil
from pathlib import Path
import sys
import time

SAMPLE_SECONDS = 0.25
GIB = 1024**3
UINT, U64, SIZE = c.c_uint32, c.c_uint64, c.c_size_t


def optional(fn, *args):
    try:
        return fn(*args)
    except (OSError, LookupError, TypeError, ValueError, ArithmeticError, AttributeError, RuntimeError, StopIteration,
            c.ArgumentError):
        return None


def pages(value, size):
    return value * size if value is not None and value >= 0 and size and size > 0 else None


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
    if not total or free is None or not 0 <= free <= available <= total:
        return "unknown"
    if available < min(total / 20, 5 * GIB) or free < min(total / 100, 2 * GIB):
        return "critical"
    if available < min(total / 10, 20 * GIB):
        return "elevated"
    return "normal"


def mac_available(path):
    # What macOS would free for something important, such as the deleted files
    # that local Time Machine snapshots still hold. statvfs counts those as used.
    lib, ref = c.CDLL("/System/Library/Frameworks/CoreFoundation.framework/CoreFoundation"), c.c_void_p
    lib.CFURLCreateFromFileSystemRepresentation.restype = ref
    lib.CFURLCreateFromFileSystemRepresentation.argtypes = [ref, c.c_char_p, c.c_long, c.c_bool]
    lib.CFURLCopyResourcePropertyForKey.restype = c.c_bool
    lib.CFURLCopyResourcePropertyForKey.argtypes = [ref, ref, ref, ref]
    lib.CFNumberGetValue.restype = c.c_bool
    lib.CFNumberGetValue.argtypes = [ref, c.c_long, ref]
    lib.CFRelease.argtypes, lib.CFRelease.restype = [ref], None
    raw = os.fsencode(path)
    url = lib.CFURLCreateFromFileSystemRepresentation(None, raw, len(raw), True)
    key = ref.in_dll(lib, "kCFURLVolumeAvailableCapacityForImportantUsageKey")
    number, value = ref(), c.c_int64()
    if lib.CFURLCopyResourcePropertyForKey(url, key, c.byref(number), None) and number:
        lib.CFNumberGetValue(number, 4, c.byref(value))  # kCFNumberSInt64Type
        lib.CFRelease(number)
    lib.CFRelease(url)
    return value.value


def home():
    # HOME comes from the environment. A relative one would measure the
    # volume of the current directory, which may belong to a job.
    path = Path.home()
    if not path.is_absolute():
        raise ValueError
    return path


def strongest(*levels):
    return max(levels, key=("unknown", "normal", "elevated", "critical").index)


def pressure(memory, cpu, load, threads):
    if memory == "critical":
        return memory
    saturated = cpu is not None and (cpu >= 9500 or (load is not None and load >= threads and cpu >= 9000))
    if memory == "elevated" or saturated:
        return "elevated"
    return memory if cpu is not None else "unknown"


def proc(name):
    with (Path("/proc") / name).open("rb") as file:
        data = file.read(1024 * 1024 + 1)
    if len(data) > 1024 * 1024:
        raise ValueError
    return data.decode("ascii")


def linux_cpu(raw, selected=None):
    # Linux accounts guest time in user/nice. Include steal time as unavailable
    # capacity. I/O wait is idle CPU time, not additional user/system time.
    wanted = {"cpu"} if selected is None else {f"cpu{n}" for n in selected}
    work = idle = 0
    for line in raw.splitlines():
        parts = line.split()
        if not parts or parts[0] not in wanted:
            continue
        numbers = list(map(int, parts[1:9]))
        if len(numbers) < 4 or min(numbers) < 0:
            return None
        wait = numbers[4] if len(numbers) > 4 else 0
        idle += numbers[3] + wait
        work += sum(numbers[:3]) + sum(numbers[5:])
        wanted.remove(parts[0])
        if not wanted:
            return work, idle
    return None


def linux_memory(raw):
    values = {}
    for line in raw.splitlines():
        parts = line.split()
        if len(parts) == 3 and parts[0] in ("MemTotal:", "MemAvailable:", "SwapTotal:", "SwapFree:") \
                and parts[-1] == "kB" and parts[1].isdigit():
            values[parts[0].rstrip(":")] = int(parts[1]) * 1024
            if len(values) == 4:
                break
    total = values.get("SwapTotal")
    free = values.get("SwapFree")
    used = total - free if total is not None and free is not None and free <= total else None
    return dict(ram_total_bytes=values.get("MemTotal"), ram_available_bytes=values.get("MemAvailable"),
                swap_total_bytes=total, swap_used_bytes=used)


def linux_stalls(raw):
    # Use the kernel's 10-second PSI averages, not its cumulative stall time.
    levels = {}
    for line in raw.splitlines():
        parts = line.split()
        if len(parts) >= 2 and parts[1].startswith("avg10="):
            percentage = float(parts[1][6:])
            if 0 <= percentage <= 100:
                levels[parts[0]] = percentage
    if levels.get("full", 0) >= 1:
        return "critical"
    if levels.get("some", 0) >= 1:
        return "elevated"
    return "unknown"


class Linux:
    platform = "linux"

    def __init__(self):
        cpus = optional(lambda: os.sched_getaffinity(0))
        self.threads = len(cpus) if cpus else os.cpu_count()
        self.selected = cpus if cpus and len(cpus) < (os.cpu_count() or len(cpus)) else None
        self.page = optional(os.sysconf, "SC_PAGE_SIZE")

    def snapshot(self):
        cpu = optional(lambda: linux_cpu(proc("stat"), self.selected))
        counters = {}
        for line in (optional(proc, "vmstat") or "").splitlines():
            parts = line.split()
            if len(parts) == 2 and parts[0] in ("pswpin", "pswpout") and parts[1].isdigit():
                counters[parts[0]] = pages(int(parts[1]), self.page)
                if len(counters) == 2:
                    break
        return cpu, counters.get("pswpin"), counters.get("pswpout")

    def memory(self):
        values = linux_memory(optional(proc, "meminfo") or "")
        signal = memory_signal(values["ram_total_bytes"], values["ram_available_bytes"])
        stalls = optional(lambda: linux_stalls(proc("pressure/memory")))
        values["memory_pressure"] = strongest(signal, stalls or "unknown")
        return values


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


class Performance(c.Structure):
    # psapi.h PERFORMANCE_INFORMATION. All memory counts are in pages.
    _fields_ = [("cb", UINT), ("committed", SIZE), ("limit", SIZE), ("peak", SIZE),
                ("physical", SIZE), ("available", SIZE), ("cache", SIZE), ("kernel", SIZE),
                ("paged", SIZE), ("nonpaged", SIZE), ("page_size", SIZE), ("other", UINT * 3)]


class PageFile(c.Structure):
    _fields_ = [("cb", UINT), ("reserved", UINT), ("total", SIZE), ("used", SIZE), ("peak", SIZE)]


class MemoryStatus(c.Structure):
    # MEMORYSTATUSEX's last six fields include commit limits. Never expose
    # those values as the size or usage of the backing page files.
    _fields_ = [("length", UINT), ("load", UINT), ("physical", U64), ("available", U64),
                ("unused", U64 * 6)]


def windows_memory(stats, pagefiles):
    total = pages(stats.physical, stats.page_size)
    available = pages(stats.available, stats.page_size)
    limit = pages(stats.limit, stats.page_size)
    used = pages(stats.committed, stats.page_size)
    signal = memory_signal(total, available)
    if limit and used is not None:
        signal = strongest(signal, memory_signal(limit, max(0, limit - used)))
    # A dynamic commit limit can change during the read. Preserve the
    # remaining observations if the pair is temporarily inconsistent.
    if used is not None and (limit is None or used > limit):
        used = None
    return dict(ram_total_bytes=total, ram_available_bytes=available,
                swap_total_bytes=pages(pagefiles[0], stats.page_size) if pagefiles else None,
                swap_used_bytes=pages(pagefiles[1], stats.page_size) if pagefiles else None,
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
        if not self.kernel.GlobalMemoryStatusEx(c.byref(fallback)):
            raise OSError
        return dict(ram_total_bytes=fallback.physical, ram_available_bytes=fallback.available,
                    swap_total_bytes=None, swap_used_bytes=None,
                    memory_pressure=memory_signal(fallback.physical, fallback.available))

    def disk(self, path):
        # shutil reports the free bytes of the whole volume. A quota can
        # leave this user less, so ask for what the caller may write.
        free = U64()
        if not self.kernel.GetDiskFreeSpaceExW(str(path), c.byref(free), None, None):
            raise OSError
        return shutil.disk_usage(path)._replace(free=free.value)


def sample(machine):
    before = machine.snapshot()
    # Time only the gap between the readings. A slow first reading must not
    # shorten it, or one tick of work would look like a saturated machine.
    # Nor may it count as part of the gap, or the rates would be too low.
    start = time.monotonic()
    time.sleep(SAMPLE_SECONDS)
    after = machine.snapshot()
    elapsed = time.monotonic() - start
    memory = machine.memory()
    total = memory.get("ram_total_bytes") or optional(
        lambda: pages(os.sysconf("SC_PHYS_PAGES"), os.sysconf("SC_PAGE_SIZE")))
    if not machine.threads or machine.threads < 1 or not total or total < 1:
        raise ValueError
    memory["ram_total_bytes"] = total
    available = memory.get("ram_available_bytes")
    if available is not None and not 0 <= available <= total:
        memory["ram_available_bytes"] = None
    used, swap = memory.get("swap_used_bytes"), memory.get("swap_total_bytes")
    if used is not None and (swap is None or not 0 <= used <= swap):
        memory["swap_used_bytes"] = None
    load = optional(lambda: os.getloadavg()[0]) if machine.platform != "windows" else None
    if load is not None and (not math.isfinite(load) or load < 0):
        load = None
    # A sleep/wake boundary can make a short sample stale. Keep current
    # memory, discard rates outside the observation window. A saturated
    # machine wakes this process late, so leave room to still report it.
    timely = 0.2 <= elapsed <= 2
    cpu = busy(before[0], after[0]) if timely else None
    usage = machine.disk if machine.platform == "windows" else shutil.disk_usage
    disk = optional(lambda: usage(home()))
    size, free = (disk.total, disk.free) if disk else (None, None)
    room = optional(mac_available, Path.home()) if disk and machine.platform == "macos" else None
    room = min(size, max(free, room or 0)) if disk else None
    storage = disk_signal(size, free, room)
    if storage == "unknown":
        size = free = room = None
    host = pressure(memory["memory_pressure"], cpu, load, machine.threads)
    return {
        "version": 1, "platform": machine.platform, "observed_at": int(time.time()),
        "sample_ms": round(elapsed * 1000), "cpu_threads": machine.threads, "cpu_busy_bps": cpu,
        "load_1m": round(load, 3) if load is not None else None,
        "compressed_bytes": None, "commit_limit_bytes": None, "commit_used_bytes": None,
        "swap_in_bytes_per_sec": rate(before[1], after[1], elapsed) if timely else None,
        "swap_out_bytes_per_sec": rate(before[2], after[2], elapsed) if timely else None,
        "disk_total_bytes": size, "disk_free_bytes": free, "disk_available_bytes": room, "disk_pressure": storage,
        "pressure": strongest(host, storage) if storage in ("critical", "elevated") else host, **memory,
    }


def collect():
    if sys.platform == "darwin":
        machine = Mac()
    elif sys.platform == "win32":
        machine = Windows()
    elif sys.platform.startswith("linux"):
        machine = Linux()
    else:
        # The fixed reply looks like a failed reading, which invites a retry.
        print("Compute sampling does not support this system. Retrying will not help. "
              "Use a macOS, Linux or Windows computer.", file=sys.stderr)
        raise OSError
    try:
        return sample(machine)
    finally:
        if isinstance(machine, Mac):
            optional(machine.close)


def spool():
    # What Spool's own updater wrote down about the command line here.
    record = json.loads((Path.home() / ".local/share/spool/updates/auto.json").read_bytes())
    return {"spool": next(place["version"] for place in record["places"].values() if place["kind"] == "cli")}


def main():
    try:
        report = {**collect(), **(optional(spool) or {})}
        payload = json.dumps(report, separators=(",", ":"), allow_nan=False)
    except Exception:
        print('{"version":1,"error":"compute_unavailable"}')
        return 1
    print(payload)
    return 0


if __name__ == "__main__":
    sys.exit(main())
