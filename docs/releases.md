# Download and verify Spool

Start on [GitHub Releases](https://github.com/ashlrai/spool/releases).
Choose a stable release and match its tag to the version in the filenames.
If your platform has no package, build the [CLI](../README.md#install)
or [desktop app](../desktop/README.md#run-from-source) from a trusted checkout.
Normal CI packages expire and have no release attestations.

## Install in one line

```sh
curl -fsSL https://spool.ashlr.ai/install.sh | sh
```

On Windows, use `irm https://spool.ashlr.ai/install.ps1 | iex`.
[install.sh](../site/install.sh) and [install.ps1](../site/install.ps1) take the
newest command line for your system, compare it with its checksum and see that it
starts. Then they put it in `~/.local/bin`, on Windows in
`%LOCALAPPDATA%\Programs\Spool`, or in the folder you name in
`SPOOL_INSTALL_DIR`. Run the line again to update. It changes nothing when you
have the newest one. To check who built a file as well, download it by hand.

## Choose a download

Choose the row for your operating system and physical CPU. Replace
`vX.Y.Z` with the stable tag and check that the release lists that file.
Older releases can cover fewer platforms. The standalone CLI is a single
executable. The desktop package includes its own engine. Upgrade the
entire desktop package together.

| Native target | CLI | Desktop |
| --- | --- | --- |
| Apple silicon | `spool-vX.Y.Z-aarch64-apple-darwin` | `Spool-vX.Y.Z-aarch64-apple-darwin.app.zip` |
| Intel Mac | `spool-vX.Y.Z-x86_64-apple-darwin` | `Spool-vX.Y.Z-x86_64-apple-darwin.app.zip` |
| Linux x64 | `spool-vX.Y.Z-x86_64-unknown-linux-gnu` | `Spool-vX.Y.Z-x86_64-unknown-linux-gnu.deb` |
| Linux Arm64 | `spool-vX.Y.Z-aarch64-unknown-linux-gnu` | `Spool-vX.Y.Z-aarch64-unknown-linux-gnu.deb` |
| Windows x64 | `spool-vX.Y.Z-x86_64-pc-windows-msvc.exe` | `Spool-vX.Y.Z-x86_64-pc-windows-msvc-setup.exe` |
| Windows Arm64 | `spool-vX.Y.Z-aarch64-pc-windows-msvc.exe` | `Spool-vX.Y.Z-aarch64-pc-windows-msvc-setup.exe` |

On macOS, **About This Mac** identifies an Apple chip or Intel processor.
On Windows, check **Settings → System → About → System type**. On Linux,
`uname -m` reports `x86_64` or `aarch64`. The Windows installer can use an
x86 launcher for either architecture. Choose by the filename of the
verified package.

These builds target 64-bit systems. The command line for Linux needs glibc 2.34,
which came with Ubuntu 22.04, Debian 12 and Fedora 35. The app is built on Ubuntu
24.04 and needs WebKitGTK 4.1 and GTK 3. The updater needs
`/usr/bin/dpkg-deb` to inspect a Debian package. Other distributions and
older OS releases need separate testing. This workflow supplies no 32-bit
or musl packages.

The release also includes a `Spool-vX.Y.Z-source.tar.gz` build archive,
`SHA256SUMS` and a shared
`spool-vX.Y.Z.intoto.jsonl` provenance bundle. An adjacent checksum alone
cannot establish who built a download.

### First launch

[Verify the file](#verify-a-published-file-before-running-it) first. Keep
your OS protections enabled. These builds have GitHub provenance. The release
page says whether Apple notarized the Mac app. The Windows packages lack
Authenticode signatures. If a package is blocked, use the source build above.

* **macOS** — Unzip the app for your Mac. Keep the bundle together
  and open Spool from Applications. A build that Apple didn't notarize uses an
  [ad hoc signature](https://v2.tauri.app/distribute/sign/macos/) for integrity.
  macOS can block such a download.
* **Linux** — Open the matching Debian package in the Ubuntu software installer
  to install the app and its runtime dependencies.
* **Windows** — Open the matching setup program, then start Spool from the
  Start menu. See [Windows setup](windows.md) for local workers.

In the app, choose **Try offline**. With a verified standalone CLI run
`./"$file" community demo` on macOS or Linux after making the file
executable, or `& ".\$file" community demo` in PowerShell. Look for
`challenge` and `evidence` in the output. No sign-in is required.

Next, [create a pool](usage.md#get-a-live-report), [connect a teammate](proposals.md)
or [measure your computers](compute.md). Use the same private pool for
both the desktop and CLI so they see the same queue and allowances.

## Verify a published file before running it

Use [GitHub CLI](https://cli.github.com/manual/gh_attestation_verify) 2.88.1 or newer.
Start from a trusted checkout and confirm the tag's full commit independently.
The example assumes the tag exists locally and on the canonical release page.
Select the exact filename above. Use a new directory for each download.

```sh
set -eu
repo=ashlrai/spool
tag=v0.1.8
sha=$(git rev-parse --verify "refs/tags/$tag^{commit}")
file="spool-$tag-aarch64-apple-darwin"
bundle="spool-$tag.intoto.jsonl"
mkdir "downloads-$tag"
cd "downloads-$tag"
gh release download "$tag" --repo "$repo" --pattern "$file" --pattern "$bundle"
gh attestation verify "$file" --repo "$repo" \
  --signer-workflow "$repo/.github/workflows/release.yml" \
  --source-ref refs/heads/main --source-digest "$sha" \
  --deny-self-hosted-runners --predicate-type https://slsa.dev/provenance/v1 \
  --bundle "$bundle"
```

For Windows PowerShell, run the same verification with the Windows filenames.

```powershell
$repo = 'ashlrai/spool'
$tag = 'v0.1.5'
$sha = git rev-parse --verify "refs/tags/$tag^{commit}"
if ($LASTEXITCODE) { throw 'Check the release tag' }
$file = "spool-$tag-x86_64-pc-windows-msvc.exe"
$bundle = "spool-$tag.intoto.jsonl"
New-Item -ItemType Directory -Path "downloads-$tag" -ErrorAction Stop | Out-Null
Set-Location "downloads-$tag"
gh release download $tag --repo $repo --pattern $file --pattern $bundle
if ($LASTEXITCODE) { throw 'Download failed' }
gh attestation verify $file --repo $repo --signer-workflow "$repo/.github/workflows/release.yml" --source-ref refs/heads/main --source-digest $sha --deny-self-hosted-runners --predicate-type https://slsa.dev/provenance/v1 --bundle $bundle
if ($LASTEXITCODE) { throw 'Unverified download' }
```

The source ref is `refs/heads/main` because a maintainer dispatches the
workflow on that branch. The source digest pins the exact tag commit.
For an [immutable release](https://docs.github.com/en/code-security/concepts/supply-chain-security/immutable-releases),
also run [`gh release verify-asset "$tag" "$file" --repo "$repo"`](https://cli.github.com/manual/gh_release_verify-asset).
Stop if verification fails or if the expected file or bundle is missing.
After verification succeeds, give a Unix CLI execute permission with `chmod u+x "$file"`.

[GitHub build provenance](https://docs.github.com/en/actions/concepts/security/artifact-attestations)
identifies the producing repository, workflow and source. This workflow has
Apple notarize the Mac app once the maintainer has [set up signing](signing.md).
It does not provision Windows Authenticode or
[Tauri update signing](https://v2.tauri.app/plugin/updater/). Keep operating
system protections enabled. If a package is blocked, build from a reviewed
checkout instead.

## Manage a user-local installation

Start with an independently verified standalone CLI or a trusted source build.
Install Python 3.9 or newer and GitHub CLI 2.88.1 or newer on your command
search path. The [embedded installer](../release/install.py) uses the Python
standard library. It never modifies your search path. A normal update leaves
existing unmanaged apps and executables alone.

```sh
spool upkeep self status --kind cli
spool upkeep self check --kind cli
```

`status` reads local receipts. `check` looks up the latest public stable
release. Both leave your installation untouched. A `no_release` response
means there is no published stable build. An `unsupported` response means
the operation is unavailable on this host. If `asset_missing` appears,
the latest release lacks the expected file or bundle. Look for the exact
target on the release page or build from a trusted checkout. Public API
rate limits may temporarily delay a check.

Choose the exact tag shown by `check`. For first-time setup, you can stage
the same version as your running CLI. For an existing managed installation
the next version must be newer. Set `pool` to the pool you use and stop
all other active work before applying a change.

```sh
tag=v0.1.8
pool=/absolute/path/to/pool.json
spool upkeep self stage --kind cli --tag "$tag"
spool --pool "$pool" upkeep self install --kind cli --tag "$tag"
spool upkeep self status --kind cli
```

Spool checks the repository ID, release tag, commit, file length and digest.
It runs [GitHub's verifier with a local bundle](https://github.com/cli/cli/blob/v2.88.1/pkg/cmd/attestation/verify/verify.go#L206-L207)
in a temporary home without account credentials. The verified provenance
must identify the exact asset, source commit, release workflow, main branch
and GitHub-hosted runner. A local bundle can still need network access for
public trust metadata. Installation verifies the staged bytes again.

The CLI lives at `~/.local/share/spool/bin/spool` or
`%USERPROFILE%\.local\share\spool\bin\spool.exe` on Windows. Invoke this
path explicitly or add its directory to your search path. Windows can lock
a running executable. Use your separate verified bootstrap copy to apply
an update after the managed process exits.

Use `--kind desktop` to select the desktop package. On Windows and Linux,
`manual` returns the verified package path for the system installer.
Spool checks package metadata and never elevates privileges or starts the
installer. On Windows, absent Authenticode signing is reported by the
release notes. An invalid existing OS signature stops staging.

On either Mac architecture, close the desktop before installing a packaged release into
`~/Applications/Spool.app`. If it is running, the package stays staged.
Spool checks the app identifier, version, launcher, sibling CLI,
[code signature and OS approval](https://developer.apple.com/library/archive/technotes/tn2206/_index.html).
macOS approves only a release that Apple [notarized](signing.md). One that Apple
did not notarize updates only an app that macOS did not approve either, and only
with its GitHub provenance. So put the first app there yourself. Once Spool has
checked a Mac file, the response says `developer_id` or `local` under
`signature`. Managed updates require a filesystem supporting atomic app swaps.

### Register a trusted local build

To start from your own build, review the checkout, build it locally and
run the exact CLI you trust. This opt-in command copies that executable to
the managed location if empty. It can register an identical copy already
there. It refuses to replace different bytes.

```sh
pool=/absolute/path/to/pool.json
./target/release/spool --pool "$pool" upkeep self adopt --kind cli
```

For a locally built Mac app already installed in your home Applications
folder, use its paired engine. Spool checks the bundle identifier, version,
local signature integrity and both executable identities. It backs up the
existing bundle for rollback without changing the installed copy.

```sh
"$HOME/Applications/Spool.app/Contents/MacOS/spool" --pool "$pool" upkeep self adopt --kind desktop
```

Adoption records `adopted: true` and `verified: false`. Your review is
the trust decision for that initial copy. Every downloaded replacement
still needs valid GitHub provenance.

### Upgrade an adopted build from a reviewed checkout

Use this manual path when you already manage a local build and trust a
strictly newer one. Run both commands with the **new** executable. Check
that `installed_adopted` is true and compare `installed_sha256` with your
record for the installed copy. Pin that exact 64-character value.

```sh
new=./target/release/spool
"$new" --pool "$pool" upkeep self status --kind cli
"$new" --pool "$pool" upkeep self replace-local --kind cli --expect-installed "$installed_sha256"
```

For a Mac desktop build, quit Spool and keep the new signed
bundle outside the installed app and the updater's cache. Use the bundle's
own engine and the **desktop** fingerprint, which covers the app tree.

```sh
new=/path/to/new/Spool.app/Contents/MacOS/spool
"$new" --pool "$pool" upkeep self status --kind desktop
"$new" --pool "$pool" upkeep self replace-local --kind desktop --expect-installed "$desktop_sha256"
```

The CLI and desktop have independent receipts. Each swap requires an idle
pool, checks the rollback copy and probes the new build at its final
location. A changed destination, a pending recovery or a staged release
blocks replacement. Use `upkeep self rollback --kind cli` or
`upkeep self rollback --kind desktop` to restore the previous build.
Local replacements stay `verified: false`. Scheduled maintenance never
chooses this path.

### Build a release locally on Apple silicon

The managed `build` and `install --source` commands support Apple silicon
only. Intel Mac developers can [package a trusted checkout](../desktop/README.md#test-and-package)
with `APPLE_SIGNING_IDENTITY=-`, copy `Spool.app` to `~/Applications` and
register it with `spool upkeep self adopt --kind desktop`. The managed build requires Xcode,
Python 3.11 or newer, stable Rust 1.92 or newer, Node.js 22.13 or newer and npm.
Use a trusted build environment. The build runs the project's npm scripts,
Cargo build scripts and local smoke tests with your user privileges.
The temporary profile isolates configuration and caches. It provides no
operating system sandbox. Review the tag's source and lockfile changes
before opting in.

The new archive is the exact set of source inputs used for all six release
builds. GitHub's [automatic source archives](https://docs.github.com/en/repositories/working-with-files/using-files/downloading-source-code-archives)
are separate. Spool accepts only the explicit archive with its attested name,
commit and digest. The [build helper](../release/source_build.py) checks
the internal manifest and extracts only known regular files into a new
temporary directory. It never runs a file from the source download until
provenance and the manifest pass.

Use already populated dependency caches from a reviewed local build.
Spool copies only the lockfile-selected npm tarballs, crate archives and
matching sparse Cargo index entries into an isolated profile, verifying
archive digests. It runs
[`npm ci --offline --ignore-scripts`](https://docs.npmjs.com/cli/v11/commands/npm-ci/)
and validates both Cargo projects with
[`--frozen`](https://doc.rust-lang.org/cargo/commands/cargo-build.html).
`offline_npm_cache_required` or `offline_cargo_cache_required` means
that the host could not resolve the pinned dependencies offline. Check
the lockfiles and refresh missing caches from a trusted checkout before
retrying. The installed copy and last successfully staged package stay in place.

```sh
tag=v0.1.8
spool upkeep self build --kind desktop --tag "$tag"
spool upkeep self status --kind desktop
spool --pool "$pool" upkeep self install --kind desktop --tag "$tag" --source
```

`build` stages the tested local ZIP and records separate `source_sha256`
and `local_sha256` values. GitHub vouches for the input source. Your local
toolchain produces the ZIP. Installation verifies both again and requires
`--source` for that route. The build requests [local signing](https://v2.tauri.app/distribute/sign/macos/)
from Tauri only while compiling a fresh app. A local signature establishes
integrity on this Mac without supplying Developer ID or notarization.
Spool never re-signs a downloaded app or changes
[Gatekeeper](https://support.apple.com/guide/security/gatekeeper-and-runtime-protection-sec5599b66df/web)
settings. macOS controls launch. If a signature check fails, inspect the
build and leave the previous installation active.

The local build runs the archived package checker and exercises the
standalone CLI separately. If the archive predates explicit target or
standalone inspection flags, Spool omits those flags while retaining both
CLI smoke tests.

### Update a paired CLI and desktop

After both Mac installations are managed, you can opt in to paired
maintenance in a trusted desktop workspace. Use Settings to review the
scope on this device. A policy file alone cannot turn on desktop
maintenance. To perform a manual pass from a factory directory, first
inspect its current policy.

```sh
spool upkeep status
```

The next example replaces that policy with one for Spool releases only.
Include `--source` on `configure` only if you authorize local compilation
of future attested desktop releases on Apple silicon.

```sh
spool upkeep configure --spool-cli --spool-desktop
spool upkeep maintain
```

An idle pass checks both targets before changing either one. Their version
and source commit must agree. If the app is running, the pair stays staged.
On a normal quit, an authorized Apple silicon desktop rechecks the selected
pool, policy and installed executables. A separate copy of the matching
engine can finish after the app exits. The CLI repeats the idle and
provenance checks, activates the app first and then replaces the CLI.
Each replacement is atomic. If the process stops between replacements,
the next pass can finish the CLI against the installed app's exact revision.
Windows and Linux use their system installers for desktop upgrades.
Use `spool upkeep disable` to remove this pool's maintenance policy.

### Restore a previous version

```sh
spool --pool "$pool" upkeep self recover --kind cli
spool --pool "$pool" upkeep self rollback --kind cli
```

Choose one operation. `recover` resolves an interrupted activation from
its local journal. `rollback` explicitly selects the previous verified
release after a successful upgrade. Both leave your pools, learned
policies, usage ledger and pending reservations in place. If the destination
has changed independently, Spool refuses to overwrite it. Review the
reported path and receipts under `~/.local/share/spool/updates/` first.

## Publish what is on main

```sh
python3 -B release/publish.py
```

It takes the next version, waits for the checks on `main`, tags the commit,
builds every package and publishes the page. Run it again at any time: it
carries on where it stopped, and does nothing when nothing changed. Give it a
page of your own with `--notes FILE`. A Spool [improvement loop](improve.md)
can run it after every merge. `--every 24` keeps it to one release a day. The steps below do the same by hand.

Changed how a release is built? Try your branch first. This builds and opens
every package, and signs and releases nothing:

```sh
gh workflow run release.yml --ref YOUR_BRANCH
```

After a release, and once a day, [another workflow](../.github/workflows/install.yml)
does what the README tells a new person to do, on every system. It installs the
newest release with the line from the website, checks who built it, runs the line
again and tries the demo. One open issue says what fails, and is closed when
everything works. `gh workflow run install.yml` starts it by hand. From a branch,
it only tries and reports nothing.

## Prepare a draft

1. Review the release commit on `ashlrai/spool` main. Set the same stable
   version in both Rust manifests and lockfiles, the desktop npm manifest
   and lockfile, and `desktop/src-tauri/tauri.conf.json`. Run the offline
   policy tests with Python 3.11 or newer.
   ```sh
   python3 -I -S -O -m unittest discover -s release -v
   python3 -B -I -S -O tests/test_native_bundle.py -v
   python3 -B -I -S -O tests/test_desktop_launch.py -v
   actionlint .github/workflows/*.yml
   ```
2. Wait for [Verify](../.github/workflows/ci.yml) to pass for the main
   push. Every job must pass on that SHA. Keep
   `REQUIRED_CI` in [the release helper](../release/spool_release.py)
   aligned when renaming checks.
3. Verify that the tracked tree includes all desktop icons, source files
   and both installer modules. The [archive rules](../release/source_build.py)
   reject symlinks, submodules and missing build inputs.
   Have the maintainer create a protected stable tag `vX.Y.Z` at that
   commit. Either a lightweight tag or an annotated tag directly pointing
   to the commit works. Select **Actions → Draft release → Run workflow**,
   choose `main` and enter that tag. No push, tag creation or scheduled
   event starts this workflow. Delete an incomplete draft for the same tag
   first. The opening check can't see drafts, so a leftover one stops the
   workflow only after every build has finished.
4. Review all 15 assets, CI run and tag in the draft. These are six CLIs,
   six desktop packages, the source archive, `SHA256SUMS` and the shared
   provenance bundle. Edit release notes as needed while retaining
   verification instructions and signing
   status. Publish separately, preferably with immutable releases enabled.
   Confirm the published downloads against the original tag commit.

Each package is extracted and [opened](../tests/desktop_launch.py) in an
isolated profile on a clean
[GitHub-hosted runner](https://docs.github.com/en/actions/reference/runners/github-hosted-runners)
before it can be published. A successful window check establishes startup
only. Verify installation, OS prompts and provider connections separately.

The [manual release workflow](../.github/workflows/release.yml) requires
that CI evidence before building. The gate exports allowlisted tracked files via
[`git archive`](https://git-scm.com/docs/git-archive) at the exact commit.
It emits a canonical archive with fixed metadata and per-file SHA-256 values.
All six native build runners compile that same archive. They use
[package extraction checks](../tests/desktop_bundle.py) to verify the
native CPU of the desktop, bundled engine and standalone CLI. On macOS,
the checker verifies the resource seal on the extracted app and the
signatures on the bundled engine and standalone CLI before running any
packaged code. It prints whether they are signed locally or with a
[Developer ID](signing.md) and rejects a mix of the two. The jobs
also check the package with the updater's metadata reader and run
[the offline smoke test](../tests/platform_smoke.py) against both the
extracted engine and standalone CLI. Temporary workflow artifacts expire
after one day. A separate GitHub-hosted job gets the short-lived OIDC
permission needed to [attest](https://github.com/actions/attest) the
12 tested binaries and packages, source archive and generated checksums
together. It has no release-write permission. The final job compares the archived files with
the selected Git commit, verifies each attestation, rechecks CI and
the tag, creates a draft and compares the server's asset digests.

If a tag moved, CI is incomplete, an attestation fails or an asset differs,
keep the draft unpublished. Check the release page for an incomplete draft
before retrying. The workflow never replaces an existing release or draft.
Use a fresh dispatch after resolving the cause.
