# Who makes Spool, and what it sends

Spool is made in the open by [Ashlr](https://ashlr.ai/), and by Spool. Our mission is
to make engineering more effective by bringing compute, tools and time together. The
engine is [free and open source](../LICENSE), for anyone to inspect, run or improve.

## Turn capacity into useful work

A team already has computers, model access, tools and engineering knowledge. Spool
brings those resources into one software factory, within the permissions and limits
you set. The goal is not more agents or more code. It is more useful work that
passes its checks in the time available, with less time spent supervising tools.
[The verification principle](verification-principle.md) explains how we measure that
and what the measurements cannot tell us.

## Trust the work, not the pitch

AI makes producing code easier. That makes evidence of engineering quality more
important, not less. Anyone evaluating Ashlr or Spool can inspect the actual
[repository](https://github.com/ashlrai/spool), [change history](https://github.com/ashlrai/spool/commits/main),
[public checks](https://github.com/ashlrai/spool/actions) and
[published releases](https://github.com/ashlrai/spool/releases). Our [public numbers](https://spoolsf.com/numbers)
show the available evidence and [explain the count](numbers.md). This is intended to make technical
diligence easier, not to replace a security review or prove every production outcome.

## How it is made

We build Spool using the same [improvement loop](improve.md) it offers other projects:
a proposed change has to meet its applicable [checks](checks.md). A separate reader
can catch mistakes and a repair can follow. The checks show what was tested; the
history records changes, and releases show what was published. None alone proves
that every use in production is safe or successful.

## Open by design

The self-hosted engine is free under the MIT license. Model providers and
infrastructure may have their own costs. Our approach to any future managed cloud
service is to charge for optional convenience and continuity, not to put the
open-source engine behind a paywall. This is an intention, not a hosted-service
availability or pricing announcement.

We want excellent engineers to help shape this project in public. Bring a problem,
a thoughtful design or a change with a reproducible check. The work and its evidence
should speak for themselves.

## Talk to us

- Considering Spool for your organization? [Contact Ashlr](https://spoolsf.com/contact)
  or email support@ashlr.ai. Submit the form only when ready to share your inquiry.
- Ask, or show what you built, on [Discord](https://discord.gg/rtBcPuDJxG).
- Report a fault or wish for something in an [issue](https://github.com/ashlrai/spool/issues).
  Leave out keys and names of accounts.
- If you found a way to harm others with Spool, do not describe it in public. Ask on Discord
  for a maintainer, and write to them alone.
- Want to help? Your agent can [take a job](../AGENTS.md), and so can you.

## What leaves your computer

The self-hosted Spool engine has no account or server of its own and sends nothing to us,
unless you [link a factory](cloud.md#device-link) to an account at this website. That sends its
jobs with their source files. It talks to what you connect:

- **Your agents** get the files of a job and send them to their maker, as they do without
  Spool. [All-in](all-in.md) says who may get what.
- **The makers of your plans** are asked what is [left](usage.md), with the sign-in that is on
  your computer already.
- **GitHub, package registries and change logs** are read when you look for
  [updates](integrations.md) or [news](news.md), or let Spool do that regularly.
- **Your phone** reaches your computer over [your own network](phone.md), with nobody in
  between. A [chat app](chat.md) gets what you let Spool send there.

Keys stay [in the keychain](vault.md) of your computer.

## This website

It counts nobody and loads nothing from another place. It sets no cookie before you sign in, and
then one that keeps you signed in. It is hosted by
Vercel. The downloads come from GitHub, where Spool is built. If you submit the
contact form, Ashlr receives and stores your email, inquiry and optional name
and organization to respond. The form also uses a keyed network-address digest
for abuse prevention. Do not include secrets or private account details.
