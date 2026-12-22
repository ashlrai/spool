# Download, update and publish Spool

Get a package for your computer, check who built it, and keep it up to date. If there is
none for your computer, or it does not open, build Spool yourself: the
[command line](start.md#1-install-it) takes one command, the
[app](../desktop/README.md#run-from-source) three.

## Choose a download

Take the newest version on the
[releases page](https://github.com/ashlrai/spool/releases), here `vX.Y.Z`.

| Computer | Command line | App |
| --- | --- | --- |
| Mac with an Apple chip | `spool-vX.Y.Z-aarch64-apple-darwin` | `Spool-vX.Y.Z-aarch64-apple-darwin.app.zip` |
| Mac with an Intel chip | `spool-vX.Y.Z-x86_64-apple-darwin` | `Spool-vX.Y.Z-x86_64-apple-darwin.app.zip` |
| Ubuntu 24.04, x64 | `spool-vX.Y.Z-x86_64-unknown-linux-gnu` | `Spool-vX.Y.Z-x86_64-unknown-linux-gnu.deb` |
| Ubuntu 24.04, Arm | `spool-vX.Y.Z-aarch64-unknown-linux-gnu` | `Spool-vX.Y.Z-aarch64-unknown-linux-gnu.deb` |
| Windows, x64 | `spool-vX.Y.Z-x86_64-pc-windows-msvc.exe` | `Spool-vX.Y.Z-x86_64-pc-windows-msvc-setup.exe` |
| Windows, Arm | `spool-vX.Y.Z-aarch64-pc-windows-msvc.exe` | `Spool-vX.Y.Z-aarch64-pc-windows-msvc-setup.exe` |

**About This Mac** names the chip. On Windows, look under **Settings → System → About**, on
Linux run `uname -m`. The app has the command line inside. On a Mac it needs macOS 12.3.
Other versions of Linux are not tested.

The release page says whether Apple has notarized the Mac app. If not, macOS may refuse to
open it. The Windows packages have no signature, so Windows may warn or refuse. Leave that
protection on and build Spool yourself then.

## Check a download before you run it

GitHub notes for each file which workflow built it from which commit. With
[GitHub's command line](https://cli.github.com) 2.88.1 or newer:

```sh
tag=v0.1.8
file="spool-$tag-aarch64-apple-darwin"
gh release download "$tag" --repo ashlrai/spool \
  --pattern "$file" --pattern "spool-$tag.intoto.jsonl"
gh attestation verify "$file" --repo ashlrai/spool \
  --bundle "spool-$tag.intoto.jsonl" --source-digest COMMIT \
  --signer-workflow ashlrai/spool/.github/workflows/release.yml \
  --source-ref refs/heads/main --deny-self-hosted-runners
chmod +x "$file"
"./$file" community demo
```

COMMIT is the full commit of the tag. Take it from a clone of Spool with
`git rev-parse "$tag^{commit}"`, not from the page you are checking. Stop if the check
fails or a file is missing. The last command needs no account and stays on your computer.
In PowerShell, write `$tag = 'vX.Y.Z'`, put each command on one line and leave out `chmod`.

Then rename the file to `spool`, or `spool.exe` on Windows, and move it to a folder on your
path. [Start](start.md#2-see-it-work) goes on from there.

To install the app, unzip it and move it to Applications, or open the `.deb` or the setup
program. Then choose **Try offline**.

## Keep Spool up to date

Run this next to a `pool.json`, because Spool first looks there whether agents work. It
needs Python 3.9 and GitHub's command line, and no sign-in.

```sh
tag=v0.1.8
spool upkeep self check
spool upkeep self stage --tag "$tag"
spool upkeep self install --tag "$tag"
```

`check` names the newest version. `stage` downloads it and checks where it comes from, as
above. `install` checks it again and puts it at `~/.local/share/spool/bin/spool`, or
`%USERPROFILE%\.local\share\spool\bin\spool.exe`. Add that folder to your path once. A
program that was installed in another way stays as it is. On Windows, run these commands
with the copy you downloaded first, because a running program cannot be replaced.

With `--kind desktop` they are about the app. On Windows and Linux you get the path of the
checked package and open it yourself. On a Mac, Spool replaces
`~/Applications/Spool.app`, but only with an app that Apple has [notarized](signing.md).
After `stage`, **Signature** is `developer_id` for a signed app and `local` for any
other. For a release without it, build the app from its source:

```sh
spool upkeep self build --kind desktop --tag "$tag"
spool upkeep self install --kind desktop --tag "$tag" --source
```

This is for Macs with an Apple chip. It needs Xcode, Python 3.11, Rust 1.92 and Node 22.13
in their usual places. It builds without a network, so build the app from a
[checkout](../desktop/README.md#run-from-source) once before, which fills the caches. On an
Intel Mac, always build from a checkout.

With `--spool-cli` among [what a pass may do](integrations.md#let-it-happen-by-itself), Spool
does this by itself. With `--spool-desktop --source` too, it also builds and installs the app.

### Go back

```sh
spool upkeep self rollback
spool upkeep self recover
```

`rollback` brings back what was installed before. `recover` settles an install that was cut
off, and until then nothing else works. Pools, limits and waiting jobs stay as they are.
Both take `--kind desktop`.

### Use a build of your own

`spool upkeep self adopt` puts the very program you run at the managed place, if that is
empty. For the app, run the one inside it:
`~/Applications/Spool.app/Contents/MacOS/spool --pool POOL upkeep self adopt --kind desktop`.
To replace such a build with a newer one of your own, run the new program with
`upkeep self replace-local --kind cli --expect-installed HASH`. HASH is the **Installed
sha256** that `upkeep self status` prints. Spool cannot check where these builds come from.
That is up to you.

### Remove it

Delete `~/.local/share/spool` and, on a Mac, `~/Applications/Spool.app`. On Linux,
`~/.local/share/Spool` with a capital letter is another folder. It holds the pools you
made in the app.

## Publish what is on main

For maintainers, in a checkout of `main` without changes of its own:

```sh
python3 -B release/publish.py
```

It fetches the newest `main` and takes the version in the files, or the next one if that is
taken. It waits for the checks of that commit, tags it, starts the
[release workflow](../.github/workflows/release.yml), waits for the packages and makes
the release public. Nobody confirms a step. If it stops, run it again and it goes on from
there. An [improvement loop](improve.md) can run it after each merge. It needs Python 3.11
and a `gh` sign-in that may push, start workflows and publish.

- `--every 24` does nothing if the last release is younger than 24 hours. What came since
  waits for the next one.
- It raises only the last number. For a bigger step, first change the version in the files
  that `VERSIONED` in `release/publish.py` lists.
- `--notes FILE` puts your own text at the top of the page instead of the list of changes.
- A release has 15 files: two for each of six systems, the source, the checksums and the
  proof. If a draft has fewer, the script stops. Delete the draft and run it again.
- A public release is never changed and a tag never moves.

All packages come from one archive of the tagged commit. Each is built and opened on its own
system by a job that cannot publish. The last job compares everything with the commit
and the proof before it uploads a draft. After renaming a check in CI, change
`REQUIRED_CI` in `release/spool_release.py` too. [Sign the Mac app](signing.md) says what
Apple needs.

### Try a change of the build

This builds and opens every package of your branch. It signs and releases nothing:

```sh
gh workflow run release.yml --ref YOUR_BRANCH
```

### Prepare a draft

To see a release before it is public, take these steps of the script yourself:

1. Raise the version in the files of `VERSIONED`, push that to `main` and wait for its
   checks.
2. Tag the commit `vX.Y.Z` and push the tag.
3. Under **Actions → Draft release** choose **Run workflow**, then `main` and the tag. If a
   draft for that tag exists, delete it first, or the run fails at its very end.
4. Look at the files of the draft. Then publish it on its page, or let the script do that.
