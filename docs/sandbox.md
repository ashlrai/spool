# Run checks inside a sandbox

A check runs code that an agent has just written. It has all the rights of your
account and can use the network. A fresh folder keeps files apart. It does not
hold code back.

Name a sandbox in the pool, and Spool puts it in front of every check and guard:
in a run, a batch, a queued job, a plan, a discovery and a team proposal. It is
one command with its arguments. Spool adds the check's own command at the end.

* `{dir}` in any argument stands for the fresh folder of that check. The command
  also starts in that folder. The folder is new each time, and so is its name.
* `{seconds}` stands for the time limit of that check, rounded up.
* The command gets `PATH` and a temp folder, and no other variable, like the
  checks themselves. The temp folder has other names on Windows. Where the
  sandbox hides it, name one that is there.
* Name programs on your `PATH` or by their full path. A path that starts in the
  check's folder does not work, because a mission could then bring its own.

Only the pool can set `check_inside`. A mission that names it is refused.
Changing it changes the pool, so runs, policies and teams bound to the old one
stay with the old one. A pool without it works as before.

## Whether it works

Before the first check, Spool starts the sandbox once with a program that only
ends with code 7: `sh -c 'exit 7'`, and on Windows also `cmd /d /c "exit 7"`. Any
other end stops the run before an agent is called, so it uses no units. This is
needed because `bwrap` ends with code 1 when it cannot start, and so can `docker`
when its service is not running. Code 1 from a check means a wrong answer. The
sandbox needs one of these programs inside. A container image without a shell
does not work.

`spool doctor` does the same and shows what went wrong under `checks`. After you
fixed it, use `spool resume` for a run and `spool queue retry` for a held job. A
team proposal stays as it was and can be verified again.

This proves that the sandbox started and handed back the code. It does not prove
that it holds anything back, and a sandbox that stops working later in the same
run can still look like a wrong answer. `spool trace` shows `sandboxed` for each check:
true if it ran inside `check_inside`, false if it had all your rights.

## bubblewrap on Linux

[bubblewrap](https://github.com/containers/bubblewrap) needs no service and no
image. Add this to the pool:

```json
{
  "check_inside": [
    "bwrap", "--ro-bind", "/", "/", "--dev", "/dev", "--proc", "/proc",
    "--tmpfs", "/run", "--tmpfs", "/tmp", "--bind", "{dir}", "{dir}",
    "--chdir", "{dir}", "--unshare-all", "--die-with-parent", "--new-session",
    "--", "env", "TMPDIR=/tmp"
  ]
}
```

A check can write in its folder and in an empty `/tmp`, and has no network. When
its time is up, Spool stops `bwrap`, and `--die-with-parent` stops everything
inside. `env` is there because `bwrap` itself ends with code 1 when the check's
program is missing. `env` ends with 127, which stops the run.

It does not stop a check from

* reading every file that you can read, keys included. It cannot send them, but
  hide what it need not see, such as with `"--tmpfs", "/home/me/.ssh"`.
* asking a program outside to do something through a socket. The example hides
  those in `/run` and `/tmp`. Docker Desktop has one in your home folder.
* using up the processor, memory or disk.
* using a hole in the Linux kernel.

A checker or program in `/tmp` or `/run` is not there inside. Some systems do not
let an ordinary account start `bwrap`. `spool doctor` tells you.

`spool improve` tests each change in a copy of the whole project under
`~/.cache/spool`. Add `"--bind"` with the full path of that folder, twice, before
`"--chdir"`.

## The sandbox of macOS

Every Mac has `sandbox-exec`. Add this to the pool:

```json
{
  "check_inside": [
    "sandbox-exec", "-D", "DIR={dir}", "-p",
    "(version 1) (allow default) (deny network*) (deny mach-lookup) (allow mach-lookup (global-name \"com.apple.system.opendirectoryd.libinfo\")) (deny file-write*) (allow file-write* (subpath (param \"DIR\")) (literal \"/dev/null\"))",
    "env", "TMPDIR={dir}"
  ]
}
```

A check can write only in its folder, has no network and cannot ask another app
to do something for it. The one name it may look up tells it who you are. Tests
with Rust, Python, Node and C run in it. Swift needs the folder of its cache as
well, so add another `subpath`.

It does not stop a check from

* reading every file that you can read, keys included. It cannot send them.
* using up the processor, memory or disk.
* using a hole in macOS. Apple calls the command outdated and keeps using what is
  behind it.

## A container without a network

This is for Docker. Get the image first with `docker pull`, and use one that has
your test tools. Put your own numbers from `id -u` and `id -g` in place of
`1000:1000`.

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

A check can write in its folder and in an empty `/tmp`, sees no other file of
yours and has no network. Stopping `docker run` does not stop the container, and
Docker has no option for it. So `timeout` inside ends the check when its time is
up. It has to be in the image, as it is in Debian and Alpine.

It does not stop a check from

* using up the processor, memory or disk. Docker has `--memory`, `--cpus` and
  `--pids-limit` for that.
* using a hole in the Linux kernel or in Docker, whose service runs as root.
* going on for a few seconds after its time is up, as long as the container took
  to start.

Programs and files outside the folder are not there inside. A checker listed in
`verify_files` needs a `--mount` of its own at the same path, with `readonly`.
Spool also checks some of its own work with the `spool` program: answers of a
[leader](lead.md), changelog readings, community searches, jobs that must bring a
test, and [improvements](improve.md) and their reviews. Those stop with an error
if the container has no `spool` at the same path. Give them a pool without
`check_inside`, or use bubblewrap.

## What stays outside

* Agents, planners and meters. An agent with
  [its own tools](providers.md#let-an-agent-use-its-own-tools) has the sandbox of
  its own program.
* `spool check`, also when [`spool improve`](improve.md#checks) runs it before a
  change lands.
* What you do with a result. A patch that passed is still code from an agent.

No sandbox makes a check honest. Code under test that ends the check with code 0
passes.
