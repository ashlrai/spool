# Download, update and publish Spool

One line puts the newest command line on your computer, and the app too if you ask for it.
Run it again to update.

```sh
curl -fsSL https://spool.ashlr.ai/install.sh | sh
```

With Homebrew on a Mac or Linux:
`brew tap ashlrai/spool https://github.com/ashlrai/spool && brew install ashlrai/spool/spool`.

For the app, end the line with `| sh -s -- --app`. On Windows the line is
`irm https://spool.ashlr.ai/install.ps1 | iex`, and with the app
`$env:SPOOL_APP = 1; irm https://spool.ashlr.ai/install.ps1 | iex`.

The script for [macOS and Linux](../site/install.sh) or for [Windows](../site/install.ps1)
takes the files for your system, compares each with the checksum of its release and sees
that `spool` starts. It puts `spool` in `~/.local/bin`, on Windows in
`%LOCALAPPDATA%\Programs\Spool`, or in the folder you name in `SPOOL_INSTALL_DIR`. The Mac
app goes to `~/Applications`. On Debian and Ubuntu, apt installs the app and asks for your
password. On Windows, its setup program runs without questions and puts it in the Start
menu. Quit the app before you update it. When you have the newest version, nothing changes.

If there is no file for your computer, or it does not open, build Spool yourself. The
[command line](start.md#1-install-it) takes one command, the
[app](../desktop/README.md#run-from-source) three.

## See what is new

`spool changelog` shows what came since the version that worked on this computer before. If
Spool does not know that one, it shows the newest changes. `spool changelog 0.1.9` shows one
version and `--all` every one. They are the same as in [CHANGELOG.md](../CHANGELOG.md).

## What an update brings to your pool

`spool init` puts scripts beside your `pool.json` that talk to agents and accounts. The
first command after an update that needs them replaces them with those of the new version,
as soon as nothing uses them. A script that you changed stays as it is, and in a terminal
Spool names it once. Delete it, and the new one takes its place. `pool.json`, limits and
jobs stay as they are. On [other computers](three-macs.md#put-the-worker-on-each) you renew
the worker yourself.

## Choose a download

The [website](https://spool.ashlr.ai/#get) has the newest app for each system. The
[releases page](https://github.com/ashlrai/spool/releases) has every file, here for the
version `vX.Y.Z`.

| Computer | Command line | App |
| --- | --- | --- |
| Mac with an Apple chip | `spool-vX.Y.Z-aarch64-apple-darwin` | `Spool-vX.Y.Z-aarch64-apple-darwin.app.zip` |
| Mac with an Intel chip | `spool-vX.Y.Z-x86_64-apple-darwin` | `Spool-vX.Y.Z-x86_64-apple-darwin.app.zip` |
| Linux, x64 | `spool-vX.Y.Z-x86_64-unknown-linux-gnu` and its `.gz` copy | `Spool-vX.Y.Z-x86_64-unknown-linux-gnu.deb` |
| Linux, Arm | `spool-vX.Y.Z-aarch64-unknown-linux-gnu` and its `.gz` copy | `Spool-vX.Y.Z-aarch64-unknown-linux-gnu.deb` |
| Windows, x64 | `spool-vX.Y.Z-x86_64-pc-windows-msvc.exe` | `Spool-vX.Y.Z-x86_64-pc-windows-msvc-setup.exe` |
| Windows, Arm | `spool-vX.Y.Z-aarch64-pc-windows-msvc.exe` | `Spool-vX.Y.Z-aarch64-pc-windows-msvc-setup.exe` |

The Linux command-line release also has a gzip-compressed `.gz` copy. The installer uses it
when `gzip` is available, verifies the compressed download and the unpacked command line,
and falls back to the uncompressed file otherwise.

**About This Mac** names the chip. On Windows, look under **Settings → System → About**, on
Linux run `uname -m`. The app has the command line inside. On a Mac it needs macOS 12.3. On
Linux it is a package for Ubuntu 22.04, Debian 12 and newer, built on Ubuntu 24.04. It needs
WebKitGTK 4.1 and GTK 3, which apt brings. The command line needs glibc 2.34, which came
with Ubuntu 22.04, Debian 12 and Fedora 35.

### Open the app for the first time

Unzip the Mac app and move it to Applications. On Windows open the setup program, on Linux
the `.deb`. In the app, choose **Try offline** to see it work without an account.

**On a Mac.** The release page says whether Apple has [notarized](signing.md) the app. If
not, macOS stops it once. Open it and click **Done**. Then go to **System Settings →
Privacy & Security**, click **Open Anyway** within about an hour and enter your password.
[Apple shows how](https://support.apple.com/guide/mac-help/open-a-mac-app-from-an-unknown-developer-mh40616/mac).

**On Windows.** The packages have no signature. Edge may hold the file back because few
people have it: choose **Keep** in the list of downloads. When you open it, Windows may say
that it protected your PC. Click **More info**, then **Run anyway**. It can ask again for
[each new version](https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/smartscreen-reputation).
If Smart App Control is on, it blocks programs without a signature that Microsoft does not
know, also the command line, and
[makes no exception](https://support.microsoft.com/en-us/windows/smart-app-control-frequently-asked-questions-285ea03d-fa88-4d56-882e-6698afdb7003).
Leave it on. Spool does not run on that computer then.

Both ask about files that a browser downloaded, and not about what the line at the top of
this page brings. Allow only a file from the pages named here. The next part says how to
check it.

## Check a download before you run it

GitHub notes for each file which workflow built it from which commit. Download one. This
example is for a Mac with an Apple chip. The table above has the names of the other files:

```sh
tag=v0.1.11
file="spool-$tag-aarch64-apple-darwin"
curl -fLO "https://github.com/ashlrai/spool/releases/download/$tag/$file"
```

Or take the `spool` that the one line installed:

```sh
tag=v$(spool --version | cut -d' ' -f2)
file=$(command -v spool)
```

Then check it with [GitHub's command line](https://cli.github.com) 2.88.1 or newer. This
needs no sign-in:

```sh
curl -fLO "https://github.com/ashlrai/spool/releases/download/$tag/spool-$tag.intoto.jsonl"
commit=$(git ls-remote https://github.com/ashlrai/spool "$tag^{}" | cut -f1)
gh attestation verify "$file" --repo ashlrai/spool \
  --bundle "spool-$tag.intoto.jsonl" --source-digest "${commit:?}" \
  --signer-workflow ashlrai/spool/.github/workflows/release.yml \
  --source-ref refs/heads/main --deny-self-hosted-runners
```

In a terminal, a pass says **Verification succeeded**. In a pipe it prints nothing, and
only exit code 0 tells. Stop if it fails or a file is missing. `commit` comes from the
repository, not from the page you are checking. If it is empty, `:?` stops, because the
check would pass without it.

In PowerShell, write `curl.exe`, `$tag = 'v0.1.11'` and `$file = "..."`, put the first word
that `git ls-remote` prints in place of `"${commit:?}"`, and each command on one line.

Then make a downloaded file executable with `chmod +x`, except on Windows. Rename it to
`spool`, or `spool.exe`, and move it to a folder on your path.
[Start](start.md#2-see-it-work) goes on from there.

## Keep Spool up to date

Run the first line of this page again. Or let Spool do it, which also checks who built the
file and can [go back](#go-back). Run this next to a `pool.json`, because Spool first looks
there whether agents work. It needs Python 3.9 and GitHub's command line 2.88.1
or newer, and no sign-in.

```sh
tag=v0.1.11
spool upkeep self check
spool upkeep self stage --tag "$tag"
spool upkeep self install --tag "$tag"
```

`check` names the newest version, the only one `stage` takes. If it returns
`network_error`, the check could not finish; do not stage or install a version
until it succeeds. Check that your computer can reach GitHub. `stage` downloads it and
checks where it comes from, as above. `install` checks it again and puts it at
`~/.local/share/spool/bin/spool`, or `%USERPROFILE%\.local\share\spool\bin\spool.exe`. A
`spool` that you installed in another way stays as it is, so put this folder before it on
your path. If Homebrew installed this `spool`, it is left alone and the command says
`brew upgrade spool`. On Windows, run these commands with that other copy, because a running program
cannot be replaced.

With `--kind desktop` they are about the app. On Windows and Linux you get the path of the
checked package and open it yourself. On a Mac, quit Spool, and it replaces
`~/Applications/Spool.app`. An app that you put there yourself has to be
[registered](#use-a-build-of-your-own) first. One in `/Applications` is left alone. A
release that Apple has not [notarized](signing.md) only replaces an app that macOS did not
approve either. It never replaces an approved one and is never the first one.

After `install`, **Signature** says `developer_id` for an app that its maker signed and
`local` for any other. You can also build the app from its source:

```sh
spool upkeep self build --kind desktop --tag "$tag"
spool upkeep self install --kind desktop --tag "$tag" --source
```

This is for Macs with an Apple chip. It needs Xcode, Python 3.11, Rust 1.92 and Node 22.13
in their usual places. It builds without a network, so build the app from a
[checkout](../desktop/README.md#run-from-source) once before, which fills the caches. On an
Intel Mac, build from a checkout and register that.

With `--spool-cli` among [what a pass may do](integrations.md#let-it-happen-by-itself),
Spool updates a command line that you installed or registered as described here. With
`--spool-desktop` too, it brings such a Mac app to the same version, once you quit the app.
`--source` builds that app instead of downloading it.

### Go back

```sh
spool upkeep self rollback
spool upkeep self recover
```

`rollback` brings back what was installed before. `recover` settles an install that was cut
off, and until then only `status` works. Pools, limits and waiting jobs stay as they are.
Both take `--kind desktop`.

### Use a build of your own

`spool upkeep self adopt` puts the very program you run at the managed place, if that is
empty. For an app in `~/Applications`, run the one inside it, which registers the app:
`~/Applications/Spool.app/Contents/MacOS/spool --pool POOL upkeep self adopt --kind desktop`.
To replace such a build with one of your own that has a higher version, run the new program
with `upkeep self replace-local --kind cli --expect-installed HASH`. HASH is the
**Installed sha256** that `upkeep self status` prints. Spool cannot check where these builds
come from. That is up to you.

## Remove Spool

First, stop what is running with `spool service stop` and `spool queue stop` next to its
`pool.json`. If agents may use your keys, let Spool forget them while it is still there:
`spool vault list` names them, `spool vault remove NAME` forgets one. If Spool reads usage
in Chrome, [remove that](browser.md) too. Then delete these:

| What | Mac | Linux | Windows |
| --- | --- | --- | --- |
| The command line | `~/.local/bin/spool` | `~/.local/bin/spool` | `%LOCALAPPDATA%\Programs\Spool` |
| What it updated itself | `~/.local/share/spool` | `~/.local/share/spool` | `%USERPROFILE%\.local\share\spool` |
| The app | `Spool.app` | `sudo apt remove spool` | **Settings → Apps** |
| Its pool and settings | `Spool` and `ai.ashlr.spool` in `~/Library/Application Support` | The same two in `~/.local/share` | The same two in `%APPDATA%` |
| Accounts, key names, words, list of factories | `~/.config/spool` | `~/.config/spool` | `%APPDATA%\spool` |
| Checks that passed | `~/Library/Caches/spool` | `~/.cache/spool` | `%LOCALAPPDATA%\spool` |
| What starts when you sign in | `ai.ashlr.spool.*` in `~/Library/LaunchAgents` | `spool-*` in `~/.config/systemd/user` | `Spool …` in `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` |

The last one is there only while you [keep something running](queue.md#keep-it-running), and
`spool service stop` takes it away. Nothing else of Spool starts by itself. The jobs and
results of a pool of your own are in `.spool`, beside its `pool.json`. Your other computers
keep the [worker you put there](three-macs.md#put-the-worker-on-each).

## Publish what is on main

For maintainers, in a checkout of `main` without changes of its own:

```sh
python3 -B release/publish.py
```

It fetches the newest `main` and takes the version in the files, or, if that is taken, the
next one. It commits that to `main`, together with [what is new](#say-what-is-new), tags it
and starts the [release workflow](../.github/workflows/release.yml). The packages are built
while the checks of that commit run, and only if all of them are green does it make the
release public. While `main` is red it begins none. Last it writes the version, the links and the sizes of the apps into
`site/release.json` and pushes that, and the website shows them.
Nobody confirms a step. If it stops, run it again. It finishes the release
it had begun, unless its build failed, and then takes up what came since. An
[improvement loop](improve.md) can run it after each merge. It needs Python 3.11,
a Git sign-in that may push and a `gh` sign-in that may start workflows and publish.

- `--every 24` does nothing if the last release is younger than 24 hours. What came since
  waits for the next one.
- When a loop runs it, a new version waits while `main` has changes of that loop that no
  judge has read yet.
- It raises only the last number. For a bigger step, first change the version in the files
  that `VERSIONED` in `release/publish.py` lists.
- A release has 15 files: two for each of six systems, the source, the checksums and the
  proof. If a draft has fewer, the script stops. Delete the draft and run it again.
- A public release is never changed and a tag never moves.

All packages come from one archive of the tagged commit. Each is built and opened on its own
system by a job that cannot publish. The last job compares everything with the commit
and the proof before it uploads a draft. After renaming a check in CI, change
`REQUIRED_CI` in `release/spool_release.py` too. [Sign the Mac app](signing.md) says what
Apple needs.

### Say what is new

An agent writes it. If a [factory](queue.md) is at work on the computer that publishes, it
gets one more job, ahead of all others: what was merged since the last release, and the
last entries of [CHANGELOG.md](../CHANGELOG.md) as an example. `release/changelog.py` holds
what the agent is asked and checks its answer. Every point has to name the changes it rests
on, every number has to stand in one of them, and links only lead to the docs. That proves
the form and not that a point is true.

- The commit of the version keeps the changes behind each point. What people read goes into
  `CHANGELOG.md`, the program, the release page and the website.
- After eight minutes, or without a factory, the entry lists the titles of the changes.
- `--notes FILE` takes your own words. Begin with one paragraph. `### New` and
  `### Repaired` follow. If `CHANGELOG.md` has an entry for the version already, that stays.
- `SPOOL_BIN` names the `spool` to use when it is not the one on your path.

### Try a change of the build

This builds and opens every package of a branch you pushed. It signs and releases nothing:

```sh
gh workflow run release.yml --ref YOUR_BRANCH
```

After a release, and once a day, [another workflow](../.github/workflows/install.yml) does
what the README tells a new person to do, on 16 systems. It installs the newest release with
the line from the website, checks who built it, runs the line again and tries the demo. Then it
installs the app, where there is one. One issue says what fails, and it is closed when everything works. `gh workflow run install.yml`
starts it by hand. From another branch it only tries and reports nothing.

### Prepare a draft

To see a release before it is public, take these steps of the script yourself:

1. Raise the version in the files of `VERSIONED`, say in `CHANGELOG.md` what is new, push
   that to `main` and wait for its checks.
2. Tag the commit `vX.Y.Z` and push the tag.
3. Under **Actions → Draft release** choose **Run workflow**, then `main` and the tag. The
   tag has to be on the newest commit of `main`. If a draft for that tag exists, delete it
   first, or the run fails at its very end.
4. Look at the files of the draft. Then publish it on its page, or let the script do that.
