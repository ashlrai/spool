# Spool on Windows

For Windows x64, [verify the standalone CLI or desktop installer](releases.md#choose-a-download).
Try the verified CLI from its download directory with
`& .\spool-v0.1.4-x86_64-pc-windows-msvc.exe community demo`.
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
build a Windows NSIS installer, a macOS application archive and a Linux
Debian package. Each job extracts its own package and exercises the bundled
CLI. Linux also runs the desktop interface tests in Chromium.

The downloadable files are short-lived CI builds. Compare the SHA-256 of the
inner package with its adjacent checksum to detect accidental corruption.
These checks establish package contents and CLI behavior. Code signing,
installation on a user's machine and access to live accounts need separate
verification.
