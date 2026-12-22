# Spool on Windows

For Windows x64 or Arm64, [verify the standalone CLI or desktop installer](releases.md#choose-a-download).
Match **Settings → System → About → System type** to the release asset.
Try the verified CLI from its download directory. For example, with v0.1.5
on x64 run `& .\spool-v0.1.5-x86_64-pc-windows-msvc.exe community demo`.
On Arm64 replace `x86_64` with `aarch64`.
If Windows blocks an unsigned package, keep protections enabled and
build locally from a reviewed checkout.

## Build the CLI

Use PowerShell 7 with Git, the stable Rust toolchain and Python 3 on `PATH`.
Build from the checkout root. The Windows CLI uses `python.exe` for local
workers and checks. The offline community demo runs entirely inside Spool.

```powershell
cargo build --locked --bin spool
$spool = (Resolve-Path .\target\debug\spool.exe).Path
& $spool community demo
python -I -S -O tests/platform_smoke.py $spool
```

The smoke test creates temporary pools. It verifies a community submission
with one local worker, checks that submitting it twice spends one unit,
replays the exported data, and runs a small Python training and repair
exercise. It checks Git patch export and removes the temporary pools.

## Connect your tools

Create a private directory under your Windows profile. Choose a fresh name
for each starter. The pool and ledger inherit directory permissions.

```powershell
$poolDir = Join-Path $HOME 'Spool starter'
$kit = & $spool init $poolDir --track codex,agy | ConvertFrom-Json
$kit.steps | Format-List id, contacts, command
& $spool --pool $kit.pool status --table
```

Remove unused providers before initialization. The initial report is
offline. For a signed-in CLI, follow the [usage setup](usage.md) to choose
the correct quota windows before refreshing. A missing or stale reading
keeps that resource blocked. Use a native `.exe` for a provider CLI.
Check [worker setup](providers.md#windows) before enabling it. Browser
registration currently requires a coordinator on macOS or Linux.

## Build and verify the desktop

Install the [Windows prerequisites for Tauri](https://v2.tauri.app/start/prerequisites/),
Node 22.22.3 or newer, and 7-Zip. From the checkout root, build the two
executables together. The desktop looks for its bundled engine in the same
directory as the application.

```powershell
npm --prefix desktop ci --ignore-scripts --no-audit --no-fund
npm --prefix desktop run prepare:engine -- --debug
npm --prefix desktop run build
cargo test --manifest-path desktop/src-tauri/Cargo.toml --locked --all-targets
npm --prefix desktop run package -- --ci --bundles nsis -- --locked
python -I -S -O tests/desktop_bundle.py nsis
```

The package check extracts the installer into a temporary directory and
runs the smoke test against the extracted `spool.exe`. It writes the
installer and `SHA256SUMS` to a new `target/ci-artifacts` directory.
Use `--out PATH` to choose another fresh directory.

## What CI checks

The [verification workflow](../.github/workflows/ci.yml) runs Windows process
supervision, file handling, PowerShell and adapter tests. The desktop jobs
build native packages for x64 and Arm64 across Windows, macOS and Linux.
Each job extracts its own package, checks both executables, exercises the
bundled and standalone CLIs and looks for a visible app window. The x64
Ubuntu job also runs the desktop interface tests in Chromium.

Workflow artifacts expire. Use [verified releases](releases.md) for
distribution. A passing startup check leaves installation on a user's
machine, publisher approval and access to live accounts untested.
