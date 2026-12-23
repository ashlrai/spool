# Download, update and publish Spool

One line gets the newest command line:

```sh
curl -fsSL https://spool.ashlr.ai/install.sh | sh
```

On Windows it is `irm https://spool.ashlr.ai/install.ps1 | iex`. The script for
[macOS and Linux](../site/install.sh) or for [Windows](../site/install.ps1) takes the file
for your system, compares it with the checksum of its release and sees that it starts. Then
it puts it in `~/.local/bin`, on Windows in `%LOCALAPPDATA%\Programs\Spool`, or in the
folder you name in `SPOOL_INSTALL_DIR`. It changes nothing else. From then on Spool [keeps
itself up to date](#keep-spool-up-to-date). You can still run the line again. When you have
the newest one, nothing happens.

If there is no file for your computer, or it does not open, build Spool yourself. The
[command line](start.md#1-install-it) takes one command, the
[app](../desktop/README.md#run-from-source) three.

## What an update brings to your pool

`spool init` puts scripts beside your `pool.json` that talk to agents and accounts. The
first command after an update that needs them replaces them with those of the new version,
as soon as nothing uses them. A script that you changed stays as it is, and in a terminal
Spool names it once. Delete it, and the new one takes its place. `pool.json`, limits and
jobs stay as they are. Your [other computers](three-macs.md#keep-them-up-to-date) follow.

## Choose a download

To get the app, or to [check who built a file](#check-a-download-before-you-run-it), take
the newest version from the
[releases page](https://github.com/ashlrai/spool/releases), here `vX.Y.Z`.

| Computer | Command line | App |
| --- | --- | --- |
| Mac with an Apple chip | `spool-vX.Y.Z-aarch64-apple-darwin` | `Spool-vX.Y.Z-aarch64-apple-darwin.app.zip` |
| Mac with an Intel chip | `spool-vX.Y.Z-x86_64-apple-darwin` | `Spool-vX.Y.Z-x86_64-apple-darwin.app.zip` |
| Linux, x64 | `spool-vX.Y.Z-x86_64-unknown-linux-gnu` | `Spool-vX.Y.Z-x86_64-unknown-linux-gnu.deb` |
| Linux, Arm | `spool-vX.Y.Z-aarch64-unknown-linux-gnu` | `Spool-vX.Y.Z-aarch64-unknown-linux-gnu.deb` |
| Windows, x64 | `spool-vX.Y.Z-x86_64-pc-windows-msvc.exe` | `Spool-vX.Y.Z-x86_64-pc-windows-msvc-setup.exe` |
| Windows, Arm | `spool-vX.Y.Z-aarch64-pc-windows-msvc.exe` | `Spool-vX.Y.Z-aarch64-pc-windows-msvc-setup.exe` |

**About This Mac** names the chip. On Windows, look under **Settings → System → About**, on
Linux run `uname -m`. The app has the command line inside. On a Mac it needs macOS 12.3. On
Linux it is a package for Debian and Ubuntu, built on Ubuntu 24.04, and needs WebKitGTK 4.1
and GTK 3. The command line needs glibc 2.34, which came with Ubuntu 22.04, Debian 12 and
Fedora 35.

The release page says whether Apple has notarized the Mac app. If not, macOS may refuse to
open it. The Windows packages have no signature, so Windows may warn or refuse. Leave that
protection on and build Spool yourself then.

## Check a download before you run it

GitHub notes for each file which workflow built it from which commit. With
[GitHub's command line](https://cli.github.com) 2.88.1 or newer, signed in:

```sh
tag=v0.1.9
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
In PowerShell, write `$tag = 'v0.1.9'` and `$file = "..."`, put each command on one line,
leave out `chmod` and start the last one with `&`.

Then rename the file to `spool`, or `spool.exe` on Windows, and move it to a folder on your
path. [Start](start.md#2-see-it-work) goes on from there.

To install the app, unzip it and move it to Applications, or open the `.deb` or the setup
program. Then choose **Try offline**.

## Keep Spool up to date

Spool does this itself. Every six hours, while the app is open or beside a command you run,
it looks for a newer release, [checks who built it](#check-a-download-before-you-run-it) and
puts it in the place of the old one. For this it needs Python 3.9 and
[GitHub's command line](https://cli.github.com) 2.88.1 or newer, but no sign-in. If one of
them is missing, it installs nothing and says so. It reads GitHub's public pages, also
beside a command that contacts nobody itself, and sends nothing about you or your work.

```sh
spool upkeep status
spool upkeep self update
spool upkeep self off
```

`status` says whether everything is current, or what waits and why. The page **Updates** in
the app begins with the same. `update` looks now, and tries a version again that failed.
`off` is for good, also for later versions, until you run `spool upkeep self on`. Once Spool
starts with `DISABLE_UPDATES=1` in its environment, that counts as `off` too.

- **What it replaces.** Only an exact copy of a release, and only with a newer one. It finds
  those that this page installs, and the one you run. A build of your own stays, and so does
  a file that belongs to another user.
- **The app** has to close for it. That happens once nobody has used it for five minutes, or
  for one minute while its window is hidden. A dialog, something that is being sent and a
  text that would be lost hold it up. It opens again behind your other windows, on the same
  page and with what you had begun to write. **Restart now** does not wait for the pause. On
  Windows the checked setup program runs without a window. On Linux a package needs your
  password, so **Updates** shows the command for it.
- **The command line** changes at once. A shift goes on with a copy of the version it began
  with. On Windows the update waits until the shift is over.
- **If it fails,** the old version stays or comes back. After two tries, Spool waits for the
  next version.
- **Apple's check.** A release that Apple has not [notarized](signing.md) only replaces an
  app that macOS did not approve either. It never replaces an approved one.

### Give it to an agent in the cloud

Some agents have a computer of their own at their maker, and you cannot reach it. Such an
agent can install Spool itself. Send it this:

> Install Spool on your computer with `curl -fsSL https://spool.ashlr.ai/install.sh | sh`.
> It also needs Python 3.9 and GitHub's command line, 2.88.1 or newer. Then run
> `~/.local/bin/spool upkeep self update` once a day and tell me what it says.

Without the app, Spool only looks for a newer version while somebody uses it. That is why
the agent should do it every day. Spool does not go through a web proxy. If that computer
has no other way to GitHub, the agent runs the install line again instead. If it works in
your pool, it can also [say which version it has](bus.md#record-who-works-where), and
**Updates** shows that.

### Go back

```sh
spool upkeep self rollback
```

This brings back the version from before the last update. Spool then waits for one that is
newer than the one you left. With `--kind desktop` it is about the app, which you quit
first. Pools, limits and waiting jobs stay as they are.

If the computer went off during an update, the next look settles that. To do it at once, run
`spool upkeep self recover`, or the same with `--kind desktop`.

### Take each step yourself

To choose the moment for each version, turn the rest `off` and run this. Next to a
`pool.json`, `install` is refused while agents work there.

```sh
tag=v0.1.9
spool upkeep self check
spool upkeep self stage --tag "$tag"
spool upkeep self install --tag "$tag"
```

`check` names the newest version, the only one `stage` takes. `stage` downloads it and
checks where it comes from. `install` checks it again and puts it at
`~/.local/share/spool/bin/spool`, or `%USERPROFILE%\.local\share\spool\bin\spool.exe`. A
`spool` that you installed in another way stays as it is, so put this folder before it on
your path. On Windows, run these commands with that other copy, because a running program
cannot be replaced.

With `--kind desktop` they are about the app. On Windows and Linux you get the path of the
checked package and open it yourself. On a Mac, quit Spool, and it replaces
`~/Applications/Spool.app`. An app that you put there yourself has to be
[registered](#use-a-build-of-your-own) first. One in `/Applications` is left alone. Without
an app there, it needs a release that Apple has notarized. After `install`, **Signature**
says `developer_id` for an app that its maker signed and `local` for any other. You can also
build the app from its source:

```sh
spool upkeep self build --kind desktop --tag "$tag"
spool upkeep self install --kind desktop --tag "$tag" --source
```

This is for Macs with an Apple chip. It needs Xcode, Python 3.11, Rust 1.92 and Node 22.13
in their usual places. It builds without a network, so build the app from a
[checkout](../desktop/README.md#run-from-source) once before, which fills the caches. On an
Intel Mac, build from a checkout and register that.

### Use a build of your own

`spool upkeep self adopt` puts the very program you run at the managed place, if that is
empty. For an app in `~/Applications`, run the one inside it, which registers the app:
`~/Applications/Spool.app/Contents/MacOS/spool --pool POOL upkeep self adopt --kind desktop`.
To replace such a build with one of your own that has a higher version, run the new program
with `upkeep self replace-local --kind cli --expect-installed HASH`. HASH is the
**Installed sha256** that `upkeep self status` prints. Spool cannot check where these builds
come from. That is up to you.

Releases do not replace a registered build unless you allow it, with `--spool-cli` among
[what a pass may do](integrations.md#let-it-happen-by-itself), and with `--spool-desktop`
too for the app. `--source` then builds that app instead of downloading it.

## Remove Spool

First, stop what is running with `spool queue stop` next to its `pool.json`. If agents may
use your keys, let Spool forget them while it is still there: `spool vault list` names
them, `spool vault remove NAME` forgets one. If Spool reads usage in Chrome,
[remove that](browser.md) too. Then delete these:

| What | Mac | Linux | Windows |
| --- | --- | --- | --- |
| The command line | `~/.local/bin/spool` | `~/.local/bin/spool` | `%LOCALAPPDATA%\Programs\Spool` |
| What it updated itself | `~/.local/share/spool` | `~/.local/share/spool` | `%USERPROFILE%\.local\share\spool` |
| The app | `Spool.app` | `sudo apt remove spool` | **Settings → Apps** |
| Its pool and settings | `Spool` and `ai.ashlr.spool` in `~/Library/Application Support` | The same two in `~/.local/share` | The same two in `%APPDATA%` |
| Accounts, key names, words | `~/.config/spool` | `~/.config/spool` | `%APPDATA%\spool` |
| Checks that passed | `~/Library/Caches/spool` | `~/.cache/spool` | `%LOCALAPPDATA%\spool` |

The jobs and results of a pool of your own are in `.spool`, beside its `pool.json`. Nothing
of Spool starts by itself. Your other computers keep the
[worker you put there](three-macs.md#put-the-worker-on-each).

## Publish what is on main

For maintainers, in a checkout of `main` without changes of its own:

```sh
python3 -B release/publish.py
```

It fetches the newest `main` and takes the version in the files, or, if that is taken,
commits the next one to `main`. It waits for the checks of that commit, tags it, starts the
[release workflow](../.github/workflows/release.yml), waits for the packages and makes the
release public. Nobody confirms a step. If it stops, run it again. It finishes the release
it had begun, unless its build failed, and then takes up what came since. An
[improvement loop](improve.md) can run it after each merge. It needs Python 3.11,
a Git sign-in that may push and a `gh` sign-in that may start workflows and publish.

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

This builds and opens every package of a branch you pushed. It signs and releases nothing:

```sh
gh workflow run release.yml --ref YOUR_BRANCH
```

After a release, and once a day, [another workflow](../.github/workflows/install.yml) does
what the README tells a new person to do, on 16 systems. It installs the newest release with
the line from the website, checks who built it, runs the line again and tries the demo. One
issue says what fails, and it is closed when everything works. `gh workflow run install.yml`
starts it by hand. From another branch it only tries and reports nothing.

### Prepare a draft

To see a release before it is public, take these steps of the script yourself:

1. Raise the version in the files of `VERSIONED`, push that to `main` and wait for its
   checks.
2. Tag the commit `vX.Y.Z` and push the tag.
3. Under **Actions → Draft release** choose **Run workflow**, then `main` and the tag. The
   tag has to be on the newest commit of `main`. If a draft for that tag exists, delete it
   first, or the run fails at its very end.
4. Look at the files of the draft. Then publish it on its page, or let the script do that.
