# Read machine capacity

Use the [compute sampler](../adapters/compute.py) to see how much capacity a
machine has while agents are running. It uses Python 3.9 or newer and the
standard library. One invocation writes one JSON object and exits. The
sampler makes no network calls, reads no account configuration, lists no
processes and writes no files. Its response contains no machine name,
hardware identifier, file path or command line.

## Inspect your fleet

From your factory directory, read the current machine's saved sample, then
request a fresh reading from every enabled machine.

```sh
spool compute
spool compute --fleet --refresh
spool compute --fleet
spool compute --host spool-mini --refresh
```

The default reads saved data. `--refresh` samples the selected machines.
Replace `spool-mini` with an enabled peer alias to check only that host.
Set up [trusted peers](three-macs.md) before requesting fleet measurements.
The coordinator sends the built-in sampler to enabled SSH aliases and links
each reply to the workers on that host. A saved sample more than 45 seconds
old is stale. The history holds up to 30 samples per machine and pool
revision. It resets on a platform change or after a gap over 15 minutes.
From samples at least four minutes apart, `disk_forecast` tells how many bytes
the disk loses in an hour, and when it is full if that is within a week.
If a refresh fails, the previous sample remains visible and stops influencing
routing. Check clock synchronization when a peer responds but its sample
is rejected. The coordinator expects clocks to agree within 15 seconds.

In a trusted workspace, choose **Compute** → **Sample machines** or turn on
20-second monitoring in Settings. Select a machine to inspect its CPU, RAM
and swap together. Point to a reading or use the left and right arrow keys
on the graph. Click to keep a reading selected. Choose **Latest** or press
Escape to follow the newest sample. Missing intervals appear as gaps.
Local mode samples this computer. All-in mode includes enabled SSH peers.

## How routing uses a reading

Spool consults saved readings only when comparing eligible solo workers
on local-compute plans with matching priority, units and attempt limits.
Both machines need fresh CPU and memory signals. It prefers the machine
with lower pressure, or one using at least 15 percentage points less CPU
at the same pressure level. Pinned routes keep their original choice.
The planner never initiates a sample while making that comparison.
See the `compute` entry in the plan for the two machines and readings
behind a switch.

## Test one sampler

Run a local check from a source checkout.

```sh
python3 -I -S - < adapters/compute.py
```

On Windows PowerShell, use the installed Python interpreter.

```powershell
python -I -S adapters/compute.py
```

## Read a sample

This example shows a busy Mac with healthy memory. Each 100 basis points
means one percentage point, so 9,460 represents 94.60% CPU usage.

```json
{
  "version": 1,
  "platform": "macos",
  "observed_at": 1797885793,
  "sample_ms": 255,
  "cpu_threads": 18,
  "cpu_busy_bps": 9460,
  "load_1m": 76.374,
  "ram_total_bytes": 137438953472,
  "ram_available_bytes": 96153223168,
  "compressed_bytes": 0,
  "swap_total_bytes": 0,
  "swap_used_bytes": 0,
  "swap_in_bytes_per_sec": 0,
  "swap_out_bytes_per_sec": 0,
  "commit_limit_bytes": null,
  "commit_used_bytes": null,
  "disk_total_bytes": 1995218165760,
  "disk_free_bytes": 48318382080,
  "disk_available_bytes": 368293445632,
  "disk_pressure": "normal",
  "memory_pressure": "normal",
  "pressure": "elevated"
}
```

| Field | Interpretation |
| --- | --- |
| `observed_at` | Host wall clock at collection, in Unix seconds. Check freshness before routing work. |
| `sample_ms` | Monotonic elapsed time between observations, normally about 250 ms. Network and interpreter startup time are separate. |
| `cpu_threads`, `cpu_busy_bps` | Logical CPU count and the share of CPU time occupied across those threads, from 0 through 10,000. |
| `load_1m` | One-minute system load average on macOS and Linux. It can exceed the number of threads. |
| `ram_total_bytes`, `ram_available_bytes` | Physical RAM and an estimate of what the system can make available. |
| `compressed_bytes` | Physical pages occupied by the macOS memory compressor, measured in bytes. |
| `swap_total_bytes`, `swap_used_bytes` | Currently allocated swap capacity and its used portion. macOS can allocate more as needed. |
| `swap_in_bytes_per_sec`, `swap_out_bytes_per_sec` | Recent page movements on macOS and Linux, multiplied by the native page size. Compression can change actual disk throughput. |
| `commit_limit_bytes`, `commit_used_bytes` | Windows system commit limit and current committed memory. |
| `disk_total_bytes`, `disk_free_bytes`, `disk_available_bytes` | Size of the disk with the home folder, what is free right now, and what a program can really have. On a Mac the last one includes deleted files in snapshots, which the system gives back when it needs the room. Elsewhere it is the same as free. |
| `memory_pressure`, `disk_pressure`, `pressure` | Memory signal, disk signal and overall signal, each one of `normal`, `elevated`, `critical` or `unknown`. |

A zero is a measured value. `null` means unsupported or unavailable. Counter
regressions, unchanged CPU counters and sampling intervals outside
200–500 ms invalidate the affected rates. If the sampler cannot determine
the platform, total RAM or CPU count, it returns the fixed error
`compute_unavailable` and exits with code 1. Treat an unavailable, stale or
incomplete sample conservatively.

## Compare machines

- **macOS** uses [Mach host statistics](https://github.com/apple-oss-distributions/xnu/blob/main/osfmk/mach/host_info.h)
  and [VM page counters](https://github.com/apple-oss-distributions/xnu/blob/main/osfmk/mach/vm_statistics.h).
  Available RAM estimates free plus inactive pages. The free count already
  includes speculative pages. The kernel's [memory pressure signal](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/kern/kern_memorystatus_notify.c)
  takes precedence over the estimate. Swap usage comes from
  [the system swap counters](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/sys/sysctl.h).
- **Linux** reads the kernel's [aggregate counters](https://www.kernel.org/doc/html/latest/filesystems/proc.html)
  and available-memory estimate. If CPU affinity limits this worker, CPU
  usage covers those cores. Guest time is counted once. I/O wait counts
  toward idle time and stolen CPU time counts toward occupied time.
  Load, RAM and swap refer to the host-visible counters. A container's
  own memory or CPU quota may be lower.
- **Windows** uses [system CPU times](https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-getsystemtimes),
  [physical and committed page totals](https://learn.microsoft.com/en-us/windows/win32/api/psapi/ns-psapi-performance_information)
  and [actual page-file counts](https://learn.microsoft.com/en-us/windows/win32/api/psapi/ns-psapi-enum_page_file_information).
  Page-file names are never decoded. A denied page-file query yields null
  swap fields. A host above 64 logical processors gets null CPU utilization
  because the API reports only one processor group.

When the native macOS memory signal is unavailable, Spool applies the same
availability thresholds as on Linux and Windows. Available RAM below the
smaller of 5% and 2 GiB is critical. Below the smaller of 15% and 8 GiB
is elevated. Windows also applies these thresholds to remaining commit.
On Linux, [memory stall averages](https://www.kernel.org/doc/html/latest/accounting/psi.html)
of at least 1% over ten seconds raise pressure to elevated for partial
stalls or critical for full stalls.

Disk pressure is critical below 5 GiB available or 2 GiB free, and elevated below
20 GiB available. On a small disk 5%, 1% and 10% of its size count instead. See
[what a shift does then](storage.md#when-a-disk-stays-full).

Overall pressure follows memory and disk pressure. It rises to at least elevated
when CPU use reaches 95%, or when CPU use reaches 90% and one-minute load
reaches the thread count. Without a usable CPU sample, otherwise normal
pressure becomes unknown. These are Spool's scheduling hints. A single
measurement does not reserve capacity or guarantee that a model fits.
