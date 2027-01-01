# What holds when an input is hostile

Spool takes code from workers, runs checks, reads issues and pages, keeps keys,
serves a page to a phone, can merge, installs a release, and talks to other
computers. Each of those can be hostile. The tests in `tests/attacks.rs`,
`adapters/test_attacks.py`, `release/test_attacks.py` and
`release/test_workflows.py` try that, offline, with made-up keys.

What is safe now:

- A worker may change only the files the mission named. A path that leaves that
  set, a link, or a name with a parent folder is refused. The source tree is
  not written until a check has passed.
- A check that runs in a sandbox stays in its folder. A repository, or one that lies
  in it, cannot make Git start a hook, a monitor, a filter, a pager or another program
  of its own while Spool reads or applies a change. A hook named in the repository's
  settings stays off as well.
- To reach a project's remote, Git may start a program that keeps your sign-in, and the
  project's own `.git/config` can name it. A clone never brings that file along, but a
  copied folder does. So let the loop push only from a clone. Your own
  `core.sshCommand` counts there, and one of the project does not.
- Text from an issue, a page or a worker is data. It does not add files to the
  writable set, and hidden or control characters are taken out of what a person
  is asked to judge.
- A key in the vault is not printed by `set` or `list`. A program that was
  handed the key itself has the value taken out of a pipe, including a few
  common encodings of it.
- The phone page answers only a known host, and a write needs the matching
  origin. A request with another site's name, a proxy header on this computer,
  or a path that leaves the page is refused.
- A change lands only after its check. A remembered pass is tied to those
  files. An unverified run has no patch to export.
- A release archive is unpacked only when its names, types and manifest match.
  A digest that does not match is refused.
- Anybody can open a pull request here. The runs that it starts get no key, and
  only one job may write: it says in a comment which check failed. GitHub lets
  even that job only read when the request comes from a fork.
- A change from a stranger [lands without a person](strangers.md) only in files that
  the project opened, and only if a program finds nothing in it that reaches
  further. Nothing of it is written or run on the computer that decides, and a
  commit that comes meanwhile is judged anew. `tests/receive.rs` tries that.
- Two writers of the same vault or check memory take a lock. A lock that is a
  link is refused.
- A fleet command talks only to `local` or an enabled alias. A forged probe
  vocabulary is not treated as ready.
- Neither a `checks.json` nor a line from another computer can take all memory. Spool
  reads 2 MB of the first and 64 MB of the second, and says when there is more.

These tests do not claim that a model will ignore a hostile sentence, or that a
sandbox holds against a hole in the system below it. They claim what the code
itself refuses.
