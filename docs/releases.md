# Download, update and publish Spool

One line puts the newest command line on your computer, and the app too if you ask for it.
Run it again to update.

```sh
curl -fsSL https://spoolsf.com/install.sh | sh
```

With Homebrew on a Mac or Linux:
`brew tap ashlrai/spool https://github.com/ashlrai/spool && brew install ashlrai/spool/spool`.

For the app, end the line with `| sh -s -- --app`. On Windows the line is
`irm https://spoolsf.com/install.ps1 | iex`, and with the app
`$env:SPOOL_APP = 1; irm https://spoolsf.com/install.ps1 | iex`.

The script for [macOS and Linux](../site/install.sh) or for [Windows](../site/install.ps1)
takes the files for your system, compares each with the checksum of its release and sees
that `spool` starts. It puts `spool` in `~/.local/bin`, on Windows in
`%LOCALAPPDATA%\Programs\Spool`, or in the folder you name in `SPOOL_INSTALL_DIR`. The Mac
app goes to `~/Applications`. On Debian and Ubuntu, apt installs the app and asks for your
password. On Windows, its setup program runs without questions and puts it in the Start
menu. From then on Spool [keeps itself up to date](#keep-spool-up-to-date). You can still
run the line again, for the app after you quit it. A Mac app that Spool has updated itself
is left to it, unless you turned that off. The line always selects the newest release
on GitHub and does not replace a newer version. To go back to a previous release that
Spool kept, use [rollback](#go-back) rather than deleting your current installation.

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
jobs stay as they are. Your [other computers](three-macs.md#keep-them-up-to-date) follow.

A newer Spool can write something into your pool that an older one does not know. The older
one then says what it is and does nothing with that pool. `spool upkeep self update` brings
the newer one, and so does the button **Update Spool** in the app.

## Choose a download

The [website](https://spoolsf.com/#get) has the newest app for each system. The
[releases page](https://github.com/ashlrai/spool/releases) has every file, here for the
version `vX.Y.Z`.

| Computer | Command line | App |
| --- | --- | --- |
| Mac with an Apple chip | `spool-vX.Y.Z-aarch64-apple-darwin` | `Spool-vX.Y.Z-aarch64-apple-darwin.dmg` |
| Mac with an Intel chip | `spool-vX.Y.Z-x86_64-apple-darwin` | `Spool-vX.Y.Z-x86_64-apple-darwin.dmg` |
| Linux, x64 | `spool-vX.Y.Z-x86_64-unknown-linux-gnu` and its `.gz` copy | `Spool-vX.Y.Z-x86_64-unknown-linux-gnu.deb` |
| Linux, Arm | `spool-vX.Y.Z-aarch64-unknown-linux-gnu` and its `.gz` copy | `Spool-vX.Y.Z-aarch64-unknown-linux-gnu.deb` |
| Windows, x64 | `spool-vX.Y.Z-x86_64-pc-windows-msvc.exe` | `Spool-vX.Y.Z-x86_64-pc-windows-msvc-setup.exe` |
| Windows, Arm | `spool-vX.Y.Z-aarch64-pc-windows-msvc.exe` | `Spool-vX.Y.Z-aarch64-pc-windows-msvc-setup.exe` |

The Linux command-line release also has a gzip-compressed `.gz` copy. The installer uses it
when `gzip` is available, verifies the compressed download and the unpacked command line,
and falls back to the uncompressed file otherwise.

Each Mac also has an `.app.zip` with the same app. Spool updates itself from that one.

**About This Mac** names the chip. On Windows, look under **Settings → System → About**, on
Linux run `uname -m`. The app has the command line inside. On a Mac it needs macOS 12.3. On
Linux it is a package for Ubuntu 22.04, Debian 12 and newer, built on Ubuntu 24.04. It needs
WebKitGTK 4.1 and GTK 3, which apt brings.

These are the declared minimums, not tested launches. Before a release, the app is opened on
Ubuntu 24.04 (x64 and Arm) and on GitHub's newest Apple chip Mac runner, where the Intel
build runs through Rosetta. It is not opened on macOS 12.3, on an Intel Mac, on Ubuntu 22.04
or on Debian 12. The standalone Linux command line is
built with musl and does not need a system libc. The download names keep the
`-gnu` suffix so older installations can update to the new files. The `.deb`
is still built for glibc. The adapters and the demo need Python 3.9 or newer.

### Open the app for the first time

On a Mac, open the `.dmg` and drag Spool into Applications. Where a release has only the
`.app.zip`, unzip it and move Spool there.
In the app, choose **Try offline** to see it work without an account.

**On Linux.** Open the downloaded `.deb` with your package installer. If opening it does
nothing or shows an archive instead, open a terminal in the download folder and run:

```sh
sudo apt install ./Spool-VERSION-ARCH.deb
```

Replace `Spool-VERSION-ARCH.deb` with the downloaded filename. The `./` tells apt to install
that file, and apt installs the libraries Spool needs. Then open **Spool** from the app menu.

**On a Mac.** The release page says whether Apple has [notarized](signing.md) the app. If
not, macOS stops it once. Open it and click **Done**. Then go to **System Settings →
Privacy & Security**, click **Open Anyway** within about an hour and enter your password.
[Apple shows how](https://support.apple.com/guide/mac-help/open-a-mac-app-from-an-unknown-developer-mh40616/mac).

**On Windows.** The [release notes](https://github.com/ashlrai/spool/releases) report no
Authenticode signature for the installer or command line.
[SmartScreen](https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/smartscreen-reputation)
may warn about an unfamiliar file.
[Smart App Control](https://support.microsoft.com/en-us/windows/smart-app-control-frequently-asked-questions-285ea03d-fa88-4d56-882e-6698afdb7003)
can block it. Leave these protections on. Stop if Edge or Windows blocks the file or you
can’t [verify its source](#check-a-download-before-you-run-it).
[WinGet readiness](winget.md) says why the Windows installer is not yet a WinGet package.

## Check a download before you run it

**On Windows**, open PowerShell in the download folder. Set `$tag` to the version
you downloaded and replace `FILE` with the exact filename, including `.exe`.

```
$tag = 'v0.1.62'
$file = 'FILE'
(Get-FileHash -LiteralPath $file).Hash
```

Compare this [SHA-256 hash](https://learn.microsoft.com/en-us/powershell/module/microsoft.powershell.utility/get-filehash)
with the entry for that filename in `SHA256SUMS` on the
[matching GitHub release](https://github.com/ashlrai/spool/releases). Ignore letter case.
Stop if either value is missing or they differ. A match checks the contents. Use the
build record below to confirm who built the file.

**On macOS or Linux**, choose the filename from the [table above](#choose-a-download).
This example downloads the command line for a Mac with an Apple chip.

```sh
tag=v0.1.62
file="spool-$tag-aarch64-apple-darwin"
curl -fLO "https://github.com/ashlrai/spool/releases/download/$tag/$file"
```

Or take the `spool` that the one line installed:

```sh
tag=v$(spool --version | cut -d' ' -f2)
file=$(command -v spool)
```

**On all systems**, check the build record with [GitHub's command line](https://cli.github.com)
2.88.1 or newer. This needs no sign-in.

In PowerShell, use `curl.exe` for the bundle. Run the `git ls-remote` command up to the
first `|` and stop if it fails or prints nothing. Use the first word of its **last line**
in place of `"${commit:?}"`. Put the `gh` command on one line without the trailing backslashes.

```sh
curl -fLO "https://github.com/ashlrai/spool/releases/download/$tag/spool-$tag.intoto.jsonl"
commit=$(git ls-remote https://github.com/ashlrai/spool "refs/tags/$tag" "refs/tags/$tag^{}" | tail -n 1 | cut -f1)
gh attestation verify "$file" --repo ashlrai/spool \
  --bundle "spool-$tag.intoto.jsonl" --source-digest "${commit:?}" \
  --signer-workflow ashlrai/spool/.github/workflows/release.yml \
  --source-ref refs/heads/main --deny-self-hosted-runners
```

In a terminal, a pass says **Verification succeeded**. In a pipe it prints nothing, and
only exit code 0 tells. Stop if it fails or a file is missing. `commit` comes from the
repository, not from the page you are checking. If it is empty, `:?` stops, because the
check would pass without it.

**Linux command line in a `.gz` file.** After verifying the archive, unpack
it in the same folder. Stop if the file without `.gz` already exists. If you
don't have `gzip`, download and verify the file ending in `-gnu` instead.

```sh
gzip -dk -- "$file" && file=${file%.gz}
```

The command keeps the archive and sets `$file` to the unpacked program.
Stop if unpacking fails. Repeat the `gh attestation verify` command above
for the program and continue only if it succeeds.

For the standalone command line, run `chmod +x "$file"` on macOS or Linux.
Rename it to `spool` or, on Windows, `spool.exe`. Move it to a folder on your path.
[Start](start.md#2-see-it-work) goes on from there.

## Keep Spool up to date

Spool does this itself. Every six hours, while the app is open or beside a command you run,
it looks for a newer release, [checks who built it](#check-a-download-before-you-run-it) and
puts it in the place of the old one. For this it needs Python 3.9 and
[GitHub's command line](https://cli.github.com) 2.88.1 or newer, but no sign-in. If one of
them is missing, it installs nothing and says so. It reads GitHub's public pages, also
beside a command that contacts nobody itself, and sends nothing about you or your work. To
check who built a file, `gh` also has to reach `tuf-repo-cdn.sigstore.dev` and
`tuf-repo.github.com`.

```sh
spool upkeep status
spool upkeep self update
spool upkeep self off
```

`status` says whether everything is current, or what waits and why. The page **Updates** in
the app begins with the same. `update` looks now, tries a version again that failed, and says
yes to one that waits for you. If it could not look, for example without a network, it ends
with exit code 2. A slow line takes its time. A download that stands still or breaks off
starts again after 15 minutes.

The JSON from `spool upkeep --json status` also lists `vendor_handoffs` by computer for
software whose own updater must do the work. It distinguishes old or undated readings,
missing or not-newer versions, active work, and unconfirmed access. A handoff is a reading
only: it does not start an updater or assert that access has been granted.
`off` is for good, also for later versions, until you run `spool upkeep self on`. Once Spool
starts with `DISABLE_UPDATES=1` in its environment, that counts as `off` too.

- **What it replaces.** Only an exact copy of a release, and only with a newer one. It finds
  those that this page installs, and the one you run. A build of your own stays, and so does
  a file that belongs to another user. One that is made for another chip, as after a move from
  an Intel Mac to one with an Apple chip, stays until you run the install line again, and
  `status` says so. For one that Homebrew brought, `status` tells you to run
  `brew upgrade spool`. On Windows it knows an app by the `spool.exe` in it.
- **While agents work** nothing is replaced that they use. A shift that you
  [keep running](queue.md#keep-it-running) becomes the new version with its next round. The
  calls that run then end with the program and the scripts that they began with, and meanwhile
  the new version gives out other jobs. Any other shift starts its program again for every job,
  so nothing is replaced as long as it works. One of more than four hours makes a pause when an
  update waits. The calls that run end first, and a job that needs another one gets it
  afterwards. Then the shift goes on as the new version, with the time it had left. `queue stop` still counts during the pause,
  and if you start another shift then, the first one ends. If a new program is put in place
  during a round, each kept command finishes the step it began and starts again on that
  version. A job that already runs stays with its worker. On Windows the update waits until
  the shift is over. A long `run`, `lead` or `queue discover` always holds it up.
- **The app** has to close for it. That happens once nobody has used it for five minutes, or
  for one minute while its window is hidden. A dialog, something that is being sent and a
  text that would be lost hold it up. It opens again behind your other windows, on the same
  page and with what you had begun to write. **Restart now** does not wait so long. On
  Windows the checked setup program runs without a window. If the computer goes off in that
  moment, run it again yourself. On Linux a package needs your password, so **Updates** shows
  the command for it.
- **What macOS asks.** macOS keeps what you allowed, such as reading your Documents folder,
  for the signature of a program. If the new version has another one, macOS asks you again,
  and the new version waits until you answer. Spool does not bring such a version by itself.
  It lies in your [inbox](inbox.md) until you select **Install it**. That is so for every app
  that is not signed with a [certificate](signing.md), and for the command line while a
  [kept job](queue.md#keep-it-running) needs it.
- **Two versions at once** can work with the same pool. Each reads what it knows of the
  ledger, the file that counts what your calls used, and leaves the rest as it is. `spool
  status` says if a newer one wrote there. If a shift cannot read the ledger at all, it
  starts no new call and looks again every two seconds. It goes on once it can read it, and
  ends if you stop it or its time is over.
- **The command line** changes together with the app, or after a day if the app stays in use.
- **If it fails,** the old version stays or comes back. For an app that does not open, that
  takes about two minutes, also while agents work. If its window stays empty, close it, and
  the old one opens. After two tries, Spool waits for the next version.
- **If a folder is a link,** nothing is replaced. That is about `~/.local`, `~/.local/share`,
  `~/.config/spool` and what Spool keeps in them, because Spool only changes what it can tell
  is its own. `status` names the folder. Put a real folder there. It can hold links to what
  others keep in it. Or turn updates `off` and run the install line for each new version.
  The `.spool` of a factory can be a link. If it cannot be opened, updates wait, and `status`
  names it.
- **After one `sudo spool`,** what it keeps in `~/.local/share/spool` can belong to root, and
  it cannot update itself any more. `sudo chown -R $USER ~/.local/share/spool` gives it back.
  No command of `spool` needs `sudo`.
- **Apple's check.** A release that Apple has not [notarized](signing.md) only replaces an
  app that macOS did not approve either. It never replaces an approved one.

### Give it to an agent in the cloud

Some agents have a computer of their own at their maker, and you cannot reach it. Such an
agent can install Spool itself. Send it this:

> Install Spool on your computer with `curl -fsSL https://spoolsf.com/install.sh | sh`.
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

If Spool's updater kept a previous version, this brings it back while the program is idle.
As long as agents work in one of your factories, it changes nothing and says what to end.
It checks once more who built that one. Without a network or without `gh`, the copy counts
that was checked when it came, if it has not changed since. Spool then waits for a release
newer than the one you left. `spool upkeep self update` brings that one back, and **Check for
updates** in the app does not. With `--kind desktop` it is about the app, which you quit
first. Pools, limits and waiting jobs stay as they are.
On Windows this cannot replace the command line, because the program that you run is the one
in use.
It does not select any older release by version number. If no previous version is recorded,
see [how to choose a download](#choose-a-download) and [verify it](#check-a-download-before-you-run-it).
For a Homebrew-managed installation, use Homebrew rather than Spool's rollback.

For this Spool keeps a copy of each version, up to three for each program. If you move or
delete a program, its copies go 30 days later. They stay as long as the folder that it was in
is missing too, because a disk may only be away. Files that came halfway go after a day.

If the computer went off during an update, the next look settles that. To do it at once, run
`spool upkeep self recover`, or the same with `--kind desktop`.

### Take each step yourself

To choose the moment for each version, turn the rest `off` and run this. Next to a
`pool.json`, `install` is refused while agents work there.

```sh
tag=v0.1.62
spool upkeep self check
spool upkeep self stage --tag "$tag"
spool upkeep self install --tag "$tag"
```

If one of them stops, **Reason** is one word for scripts and **Why** says it in a sentence.
`check` names the newest version, the only one `stage` takes. If it returns
`network_error`, the check could not finish; do not stage or install a version
until it succeeds. Check that your computer can reach GitHub. `stage` downloads it and
checks where it comes from. `install` checks it again and puts it at
`~/.local/share/spool/bin/spool`, or `%USERPROFILE%\.local\share\spool\bin\spool.exe`. A
`spool` that you installed in another way stays as it is, so put this folder before it on
your path. If Homebrew installed this `spool`, it is left alone and the command says
`brew upgrade spool`. On Windows, run these commands with that other copy, because a running program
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
next one. It commits that to `main`, together with [what is new](#say-what-is-new),
and starts the [release workflow](../.github/workflows/release.yml). Packages build
while that commit's checks run. Publishing creates the tag at that exact commit,
only after its checks pass. If they fail, the version stays available for the next
attempt. While `main` is red it begins none. Last it writes the version, the links and the sizes of the apps into
`site/release.json` and pushes that, and the website shows them.
Nobody confirms a step. If it stops, run it again. It finishes the release
it had begun, unless its build failed, and then takes up what came since. It needs Python 3.11,
a Git sign-in that may push and a `gh` sign-in that may start workflows and publish.

- `release/publish.py` runs on demand with no minimum time between releases.
  With `--every 24`, it skips a new release if the last one is less than 24 hours old.
- After a change from somebody outside, a new version waits until that change has been on
  `main` for six hours, so that somebody can still take it back. The page of the release
  names these changes. `--at-once` does not wait. It is for a person who has read them.
- It raises only the last number. For a bigger step, first change the version in the files
  that `VERSIONED` in `release/publish.py` lists.
- A release has 19 files: two for each of six systems, a disk image for each Mac, a `.gz` for
  each Linux, the source, the checksums and the proof. If a draft has fewer, the script
  stops. Delete the draft and run it again.
- A public release is never changed and a tag never moves.
- To take a bad one back, run `gh release edit TAG --prerelease`. Then the install line and
  Spool's own updates do not bring it any more, and whoever has it gets the next one.
  Homebrew and the website name its files until you run `python3 -B release/publish.py`
  again. That leads both back to the release before and goes on with the next version. Do not
  delete the bad one. Spool replaces only what it can compare with the release it came from.

**Whether one is due.** `python3 -B release/due.py` exits with 0 when it is time to
prepare a release. It publishes nothing. The last completed `Verify` run for a push
to `main` must have passed. Cancelled runs do not count. If there is a previous
release, `main` must also have new changes and that release must be at least 24 hours
old by default. `--every HOURS` sets the minimum age.

If `main` has moved since that run, `due.py` names both commits and says the new one
is not yet verified. It can still exit with 0. Publishing requires `Verify` to pass
on the exact release commit.

**After each merge, by itself.** With this in `improve.json` an [improvement loop](improve.md)
releases what it merged:

```json
"ship": { "into": "main", "then": ["python3", "-B", "release/publish.py", "--every", "24"] }
```

The loop runs `then` once a judge has read what is new in the merge and what was wrong with it
is repaired. It runs in a clean copy of that commit, and may take three hours. The script then
decides whether a new version begins. It does not while

- the last release is younger than 24 hours,
- `main` is red,
- `main` has changes of the loop that no judge has read yet, or
- a change from somebody outside has been on `main` for less than six hours.

Then it says why and ends, and the next merge asks again. If it fails, the loop runs it again
every five minutes. Without `--every` a red `main` is such a failure.

All packages come from one archive of the tagged commit. Each is built and opened by a job
that cannot publish. The Intel Mac package is built on an Apple chip and opened there
through Rosetta. The last job compares everything with the commit
and the proof before it uploads a draft. After renaming a check in CI, change
`REQUIRED_CI` in `release/spool_release.py` too. [Sign the Mac app](signing.md) says how
macOS keeps what people allowed when they update.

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

This builds and opens every package of a branch you pushed. It signs the Mac app with a key
made for this run alone and releases nothing:

```sh
gh workflow run release.yml --ref YOUR_BRANCH
```

After a release, and once a day, [another workflow](../.github/workflows/install.yml) does
what the README tells a new person to do, on 20 systems. It installs the newest release with
the line from the website, checks who built it, runs the line again and tries the demo. Then it
installs the app, where there is one. One issue says what fails, and it is closed when everything works. `gh workflow run install.yml`
starts it by hand. From another branch it only tries and reports nothing.

### Prepare a draft

To prepare a release for review without publishing it:

1. On a branch, raise the version in the files listed by `VERSIONED` in
   `release/publish.py` and write the reviewed entry in `CHANGELOG.md`. Do not run the
   publisher to prepare the branch: it also changes worker trust lists, pushes and publishes.
   Review any new worker or fence digest separately; preparing the version does not authorize
   a change to those lists.
2. Open a pull request to `main` and let the protected merge queue land it after the required
   checks. Record the actual resulting main commit's full SHA. Wait for its own successful
   `Verify` main push run, including the full Linux, Interface, macOS and Windows checks.
   A pull request or merge-group run is not the release check.
3. While that reviewed commit is still the latest `main`, under **Actions → Draft release**
   choose **Run workflow**, select `main`, and enter the stable version (such as `vX.Y.Z`)
   and the exact commit SHA. If main has moved, stop and choose a newly reviewed and verified
   current commit; do not change the requested SHA to an unreviewed one. There is no need to
   create a tag first. If a tag or draft already exists, inspect it rather than moving the tag
   or deleting the draft.
4. Review the unpublished draft's exact source commit, packages, checksums, provenance and
   signing status. Publishing is a separate approval; preparing or building a draft does
   not publish it.
