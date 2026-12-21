# Reclaim expired Spool caches

Run these from the directory that contains your pool file. The first command
previews this machine. The second includes the enabled SSH peers.

```sh
spool storage
spool storage --fleet
```

Look under `machines` for the chosen host. A complete `preview` lists the
eligible files and logical bytes by category. To reclaim that exact set, use
the host and its `plan_sha256` from the preview.

```sh
spool storage --host local --apply --expect-plan "$PLAN_SHA256"
```

Replace `local` with an enabled SSH alias to select that machine. A manual
apply requires an explicit single host and an idle coordinator. Each host
does the filesystem work locally. Only aggregate counts, status and the
plan digest return to the coordinator. The Python adapter uses the standard
library and accepts no directory or file arguments.

## What can be reclaimed

Both file modification time and the relevant observation or build receipt
must be at least seven days old. Fresh, incomplete and locked entries stay
in place.

| Category | Eligible entries | What remains |
| --- | --- | --- |
| `inventory` | Recognized provider, integration and installed software snapshots and compute trends in the selected pool's `.spool/inventory`. Each requires its existing writer lock and a matching snapshot shape. | Lock files, model catalogs, usage and quota data, maintenance records, job state, run history and every other pool file. |
| `scratch` | Compiled Rust dependencies in `desktop/release/deps` or `engine/release/deps` of an expired, unlocked Spool source build. Names must match Rust dependency hashes and files must have the expected compiled format. | Checkouts, profiles, logs, installed apps, signed releases, finished packages, archives, development targets and global compiler and package caches. |

A remote scan looks in the default `pool/.spool/inventory` below the host's
Spool data directory. The local CLI supplies its selected pool's `.spool` as
the adapter's working directory. Build targets always use `build-cache/v1`
under the per-user Spool directory on that host.

| Host | Spool data directory |
| --- | --- |
| macOS | `~/Library/Application Support/Spool` |
| Linux | `~/.local/share/Spool` |
| Windows | `%USERPROFILE%\AppData\Roaming\Spool` |

The opt-in macOS source builder creates a fresh private directory for each
supported build, records its release tag, commit, directory identity and
creation time, and holds an exclusive lease through compilation, verification
and normal cleanup. Successful builds and ordinary failures clean up their
own targets. This leaves recovery for abnormal exits. The lease and unrelated
files stay in place after a recovery. Older releases and unsuitable cache
parents keep the original isolated temporary build. Other platforms can
inspect expired inventory without enabling the macOS source build.

## Receipts and limits

The scanner rejects links, multiple hard links, unsafe managed directories,
foreign ownership and unrecognized records. On Unix it opens directories
relative to pinned descriptors and isolates each file before comparing it
with the still-open descriptor. A conflicting replacement is restored
exclusively when possible. If that fails it stays in a private
`.spool-reclaim-*` directory. On Windows it denies delete sharing on each
ancestor, rejects reparse points and uses exclusive handles for deletion.

The plan binds the host, location, file and lock identities, sizes,
timestamps, inventory digests and build receipts. Apply scans again and
rechecks each approved item under its lock. The report counts logical
file bytes. APFS clones, sparse files and open handles can make the change
in free space smaller.

| State | Meaning |
| --- | --- |
| `preview` | Complete read-only scan. Zero eligible bytes is a valid result. |
| `applied` | All approved items were removed. Check `reclaimed_files` and `reclaimed_bytes`. |
| `changed` | The original plan no longer matched. Preview again before applying. |
| `blocked` | A managed root failed validation or the preview reached a limit. No files were removed. |
| `partial` | Cleanup stopped after starting work. Review the reported counts and take a new preview. |

Each preview examines at most 16,384 names, including up to 1,024 matching
inventory names and 32 build directories. It reads at most 32 MiB, including
only the first eight bytes of each compiled dependency. A plan contains at
most 4,096 files, 128 inventory snapshots and 8 GiB of logical bytes. The
preview checks a six-second budget. Apply has twelve seconds including its
preview. A truncated preview cannot authorize cleanup. A transport failure
returns `scan_failed` and leaves the outcome unconfirmed. Recheck the host
before retrying.

## Idle upkeep

To let Spool preview and reclaim eligible caches during authorized idle
maintenance, include `--cleanup` when configuring the policy. Configuration
replaces the saved policy, so include every host and other permission you
want to keep. This example grants cleanup alone on the coordinator.

```sh
spool upkeep status
spool upkeep configure --cleanup --host local
spool upkeep maintain --if-due
```

Each authorized host gets an independent preview and digest check. A host
with zero eligible files receives no apply request. Omit `--cleanup` when
replacing the policy to turn off reclamation or use `spool upkeep disable`
to revoke all automatic maintenance for this pool.
