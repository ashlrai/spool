# Let good changes from strangers land by themselves

Somebody you do not know corrects a sentence in your project. You would say yes, but you see
it three days later. `spool receive` looks at once, and what cannot do harm lands without you.
All else waits for you with the reasons.

It is for a project of yours on GitHub that runs its checks in GitHub Actions. You need
[`gh`](https://cli.github.com), signed in with an account that may merge there, Git 2.38 or
newer, and agents of two makers in your [pool](../README.md#connect-what-you-have).

## Say what is open

Nothing is open until you say so. Name the files that strangers may change in
`.github/open-to-strangers.txt` on your main branch:

```text
# What people read.
docs/*.md

# Code that only sorts what the program knows already.
src/sort.rs
```

`*` stays in one folder and `**` does not. Only Markdown, CSS and Rust can be open, because
in these a program can see for certain what a line reaches. A file or a folder whose name
begins with a dot stays closed, whatever the list says.

Never open what decides about money, accounts, keys, permissions, the network, checks, updates
or releases.

## Start it

```sh
spool receive OWNER/REPO
spool receive OWNER/REPO --list
spool service start receive OWNER/REPO
spool service stop receive
```

For a second project, give each a name: `spool service start --name other receive OWNER/OTHER`.

Run them in the folder of your factory, where its `pool.json` is, or add `--pool` with the path
of that file. `spool factories` lists your factories. `gh auth status` says whether you are
signed in.

The first one looks once at every open pull request from a fork. It can merge and comment, in
your name. `--list` shows what is known and contacts nobody. `spool service` keeps it going and
looks once a minute.

## What lands by itself

A change lands only if all of this is true, in this order:

1. **It touches only open files,** in up to 300 lines and 8 files. What the same person landed
   in the last 14 days counts with it.
2. **A program finds nothing in it that reaches further:** no new address, no new command on a
   page, no HTML, no code that names a program, a file or the network, no character that looks
   like another one, no sentence to the agents that read it. An address counts without
   `https://` as well, and only a `spool` command that shows something may be new. New links
   lead to files of the project, and a style changes only colors, letters and spacing. No test
   is changed or taken away, nothing comes between those that are there except whole new ones,
   and new code brings one. It closes no issue but one with the label `agent ready`, and its
   title has no words that GitHub acts on, such as `[skip ci]`.
3. **The checks of your project passed** for exactly this commit. GitHub holds back the first
   ones of a new contributor. Spool lets them run once the two points above are clear.
4. **Agents of two makers say that it belongs there.** Neither has a tool or hears of the other,
   and each has to quote a line of the change. They also read what the same person changed
   before.

Then it comes into your project as one commit, with a text by Spool. Whoever adds something
meanwhile, or changes the text or the branch, starts over. If your project has a merge queue or
does not allow squash merges, GitHub keeps each commit as it is. Then only a request with one
commit lands by itself, so allow squash merges if you can. The agents read what that commit
says, and one with a line that only Spool writes, such as `Spool-Job:`, waits for you.

## What waits for you

Everything else is in your [inbox](inbox.md), with up to three reasons. **Open it** leads to the
pull request, where you can merge or close it. **Leave it** takes it off the list until something
is added to it. No button there merges. Its author hears that somebody of the project looks at
it, and why.

A request also waits for you if no two makers could read it for a day, or if no check of your
project ran with it or one has not ended for a day, or if Spool could not finish it for an hour,
for example because GitHub wants a review first. What only fails a check or conflicts waits for
its author, who is told once.

A no stays a no. Once an agent did not let a request land, only you do, whatever is added to it.
For 14 days that also holds for whatever says the same as one that did not land, and for what the
same person sends for the same files.

In a day, agents read up to four changes of one person and up to 40 of all. A stranger pays
nothing for sending one, and you do for reading it.

## What keeps you safe

- **Nothing of a request is written or run on your computer.** Git gets it into a copy without
  files, and Spool only compares.
- **Its checks run on GitHub,** which gives a run from a fork no key. Do not use
  `pull_request_target` in your workflows, because such a run gets them.
- **Turn on a rule for your main branch** that asks for your checks, and one for each other
  branch that you release from that asks for a review. Then GitHub refuses, too, what Spool
  should not have merged. If something landed in another branch all the same, your inbox says
  so at once.
- **Wait before a release.** Spool's own [releases](releases.md#publish-what-is-on-main) wait
  until a change from outside has been on `main` for six hours, and name it.

No rule sees everything. A sentence can be wrong in a way that two agents miss. So open only
files in which a mistake does no harm until somebody corrects it, and read now and then what
landed.
