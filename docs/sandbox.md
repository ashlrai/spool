# Run checks inside a sandbox

A check runs code that an agent has just written, with all the rights of your account. Put
a sandbox in front of it, and that code has no network and cannot write outside its own
folder, unless the fence names other places it can reach.

Copy `check_inside` from the example for [a Mac](#on-a-mac), [Linux](#on-linux) or [a
container](#in-a-container) into your `pool.json`. Then try it:

```sh
spool doctor
```

If **Checks** has a line **Blocked**, it says why the sandbox does not start. Without that
line, every check and guard now runs inside: in a run, a batch, a queued job, a plan, a
discovery and a team proposal. A mission that names a sandbox of its own is refused.

| | Mac | Linux | Container |
| --- | --- | --- | --- |
| It needs | Nothing more | bubblewrap | Docker, and an image with your test tools |
| A check can write in | Its folder | Its folder and an empty `/tmp` | Its folder and an empty `/tmp` |
| A check can read | All that you can, keys included | The same, unless you hide it | Its folder and the image |

None of the examples stops a check that uses a hole in the system below, or one that uses
up the processor, memory or disk.

Jobs that wait in the [queue](queue.md) run inside as well, once it has the new pool. Runs,
policies, plans and teams stay with the pool as it was, so do this before you start them.

## On a Mac

Every Mac has `sandbox-exec`. Apple calls it outdated and keeps using what is behind it.

```json
{
  "check_inside": [
    "sandbox-exec", "-D", "DIR={dir}", "-p",
    "(version 1) (allow default) (deny network*) (deny mach-lookup) (allow mach-lookup (global-name \"com.apple.system.opendirectoryd.libinfo\")) (deny file-write*) (allow file-write* (subpath (param \"DIR\")) (literal \"/dev/null\"))",
    "env", "TMPDIR={dir}"
  ]
}
```

The check cannot ask another app to do something for it either. The one name it may look up
tells it who you are. Tests with Rust, Python, Node and C run like this.

`ps` and `pgrep` do not start in there, and neither does a second `sandbox-exec`. A test
that needs one of them has to leave itself out.

To let it write in one more folder, add `(subpath \"/full/path\")` behind
`(subpath (param \"DIR\"))`. Swift needs that for its cache.

### A tighter fence for spool improve

For [`spool improve`](improve.md), use this example instead. Replace `HOME=/Users/you` and
`PROJECT=/path/to/project` with the paths that `pwd -P` prints in your home and project
folders. Use a project folder narrower than your home. Keep keys and other private files
out of that project and the other folders named here.

```json
{
  "check_inside": [
    "sandbox-exec", "-D", "DIR={dir}", "-D", "HOME=/Users/you", "-D", "PROJECT=/path/to/project", "-p",
    "(version 1) (allow default) (deny network*) (allow network-bind network-inbound (local ip \"localhost:*\")) (allow network-outbound (remote ip \"localhost:*\")) (allow network-bind network-inbound (local unix-socket (subpath \"/private/tmp\"))) (allow network-outbound (remote unix-socket (subpath \"/private/tmp\"))) (deny network-bind network-inbound (local unix-socket (path-regex #\"^/private/tmp/com[.]apple[.]\"))) (deny network-outbound (remote unix-socket (path-regex #\"^/private/tmp/com[.]apple[.]\"))) (deny mach-lookup) (allow mach-lookup (global-name \"com.apple.system.opendirectoryd.libinfo\")) (deny file-write*) (allow file-write* (subpath (param \"DIR\")) (subpath \"/private/tmp\") (literal \"/dev/null\") (literal \"/dev/ptmx\") (literal \"/dev/tty\") (regex #\"^/dev/ttys\") (subpath (string-append (param \"HOME\") \"/Library/Caches/spool\"))) (deny file-read-data (subpath (param \"HOME\"))) (allow file-read-data (subpath (param \"DIR\")) (subpath (param \"PROJECT\")) (subpath (string-append (param \"HOME\") \"/.spool/improve\")) (subpath (string-append (param \"HOME\") \"/.spool/queue/jobs\")) (subpath (string-append (param \"HOME\") \"/Library/Caches/spool\")) (subpath (string-append (param \"HOME\") \"/.rustup\")) (subpath (string-append (param \"HOME\") \"/.cargo\")) (literal (string-append (param \"HOME\") \"/.gitconfig\")) (literal (string-append (param \"HOME\") \"/.config/git/config\"))) (deny file-read-data (literal (string-append (param \"HOME\") \"/.cargo/credentials\")) (literal (string-append (param \"HOME\") \"/.cargo/credentials.toml\")))",
    "env", "TMPDIR={dir}"
  ]
}
```

The check cannot read file contents in your home except in the named places. It can read
the check folder, project, Spool's improve and queue job folders and cache, Rust's tools
and dependencies, and Git's settings. It cannot read Cargo's credentials files. It can
still see file names and read outside your home. It can write in the check folder,
`/private/tmp`, the Spool cache and the named terminal devices.

The check can use loopback ports and Unix sockets below `/private/tmp`, except sockets
whose path starts with `/private/tmp/com.apple.`. This lets tests use their own local
servers but does not isolate them from other services that listen there.

## On Linux

[bubblewrap](https://github.com/containers/bubblewrap) needs no service and no image. Some
systems do not let an ordinary account start it.

```json
{
  "check_inside": [
    "bwrap", "--ro-bind", "/", "/", "--dev", "/dev", "--proc", "/proc",
    "--tmpfs", "/run", "--tmpfs", "/tmp",
    "--tmpfs", "/home/me/.ssh", "--tmpfs", "/home/me/.gnupg",
    "--bind", "{dir}", "{dir}", "--chdir", "{dir}",
    "--unshare-all", "--die-with-parent", "--new-session",
    "--cap-drop", "ALL", "--", "env", "TMPDIR=/tmp"
  ]
}
```

- Keep `"--cap-drop", "ALL"`, and add it if your pool has an older copy of this example.
  Where Spool runs as root, as on many cloud computers, a check could otherwise undo the
  rest and write anywhere.
- Write your own home folder in place of `/home/me`, and leave out a folder that you do not
  have, because `bwrap` does not start then. Hide what else a check need not read in the same
  way.
- Through a socket, a check could ask a program outside to do something for it. `ssh` runs
  commands on each server that it keeps a connection to, and `gpg` signs for you. The example
  hides their sockets and those in `/run` and `/tmp`, and with them any checker or program
  that is there. Other programs have one in your home folder, as Docker Desktop does. Then add
  `"--tmpfs", "/home/me/.docker/desktop"` before `"--chdir"`. LXD has one in
  `/var/snap/lxd/common` or `/var/lib/lxd`, and Incus in `/var/lib/incus`. Whoever may ask
  one of these can write anywhere on your computer, so add the ones that you have.
  `spool doctor` names each one that your pool leaves open, also in your home folder up to two
  folders deep.
- To let a check use one of these folders all the same, name it behind the others with
  `"--ro-bind"` and its full path, twice. Then `spool doctor` says no more about it.
- [`spool improve`](improve.md) tests each change in a copy of the whole project under
  `~/.cache/spool`. Create that folder, and add `"--bind"` with its full path, twice, before
  `"--chdir"`.
- `--die-with-parent` ends everything inside when Spool stops `bwrap`.
- Keep `env`. If the program of a check is missing, `bwrap` itself ends with code 1, which
  means a wrong answer. `env` ends with 127, which stops the run.

## In a container

This is for Docker. Get an image that has your test tools with `docker pull`, and put your
own numbers from `id -u` and `id -g` in place of `1000:1000`.

```json
{
  "check_inside": [
    "docker", "run", "--rm", "--pull", "never", "--network", "none",
    "--read-only", "--tmpfs", "/tmp", "--cap-drop", "ALL",
    "--security-opt", "no-new-privileges", "--user", "1000:1000",
    "--mount", "type=bind,source={dir},target=/work", "--workdir", "/work",
    "python:3.12-slim", "timeout", "-s", "KILL", "{seconds}"
  ]
}
```

- `timeout` ends the check, later by the seconds that the container took to start. Stopping
  `docker run` does not stop the container, and Docker has no option for it. The image has
  to have `timeout`, as Debian and Alpine do.
- `--memory`, `--cpus` and `--pids-limit` keep a check from using up the computer.
- A hole in Docker is as bad as one in Linux, because its service runs as root.
- Programs and files outside the folder are not there. A checker listed in `verify_files`
  needs a `--mount` of its own at the same path, with `readonly`.
- Spool checks some of its own work with the `spool` program: answers of a
  [leader](lead.md), readings of change logs, community searches, jobs that must bring a
  test, and [improvements](improve.md) and their reviews. Without a `spool` at the same path
  in the container, those stop with an error. Give them a pool without `check_inside`, or
  use one of the other two.

## Use another one

`check_inside` is one command with its arguments. Spool adds the check's own command at the
end and starts it in the fresh folder of that check.

- `{dir}` in any argument stands for that folder.
- `{seconds}` stands for the time limit of the check, rounded up.
- The command gets `PATH` and a temp folder and no other variable. A check without a
  sandbox also gets [the way to the internet](providers.md#behind-a-web-proxy). The address
  of a proxy can hold a password, so if your sandbox may use the network, name the proxy in
  its command. The temp folder is in `TMPDIR`, on Windows in `TEMP` and `TMP`. If your
  sandbox hides it, name one that is there, as the first two examples do with `env`.
- Name a program that is on your `PATH`, or its full path. One in the check's folder does
  not work, because a mission could then bring its own.
- `sh` has to be there inside. A container image without a shell does not work.

## What Spool tries first

Before the first check, Spool starts the sandbox once with a small program. It writes a file
in the folder of the check and one in the temp folder, reads a file that Spool put there, and
ends with code 7. On Windows, `cmd` only looks for that file. Any other end stops the run
before an agent is called, so it uses no units.

To try a sandbox of your own by hand, make a folder with an empty file `probe`, and start
this in there behind the command of your sandbox. It has to end with code 7:

```sh
sh -c 'set -C && echo <probe >made && p="${TMPDIR:-/tmp}/spool-probe-$$" && echo <probe >"$p" && rm -f -- "$p" && test -r probe && exit 7'
```

After you have repaired it, go on with `spool resume` for a run and `spool queue retry` for
a held job, also if you had to change `pool.json`. A run needs a new ID then. A team proposal
stays as it was and can be verified again.

This shows only that the sandbox starts, not that it holds anything back. One that stops
working later in the same run can still look like a wrong answer. `spool trace` has
`sandboxed` at each check: `true` if it ran inside, `false` if it had all your rights.

## What stays outside

- Agents, planners and meters. An agent with
  [its own tools](providers.md#let-an-agent-use-its-own-tools) has the sandbox of its own
  program. Around [any other agent](providers.md#use-any-other-agent) Spool puts a fence of
  its own, which limits where it writes and not what it reads.
- The checks of `spool check` and their `fix`, also when [`spool improve`](improve.md#checks) or
  [`spool queue land`](queue.md#land-finished-changes-together) runs them before a change
  lands.
- The command that [`then`](improve.md#give-it-full-authority) names, and what you do with a
  result. A patch that passed is still code from an agent.

No sandbox makes a check honest. Code under test that ends the check with code 0 passes.
