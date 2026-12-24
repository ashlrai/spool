# Who makes Spool, and what it sends

Spool is made in the open by [Ashlr](https://ashlr.ai/), and by Spool. It is free, under the
[MIT license](../LICENSE), and there is nothing to buy.

## How it is made

Agents write most of it. Spool goes through its own code again and again. One agent proposes
a small change, with a test that fails without it, or the same in less code. The change has
to pass all [checks](checks.md). An agent on another account then reads what went in, and
what is wrong with it is repaired next. Nobody presses a button, neither to merge it nor for
the [release](releases.md#publish-what-is-on-main) about once a day.
[The same loop](improve.md) works for a project of yours.

You can read every change and who wrote it in the
[history](https://github.com/ashlrai/spool/commits/main). Those that Spool made carry the name
of the agent under `Written-By`.

## Talk to us

- Considering Spool for your organization? [Contact Ashlr](https://spool.ashlr.ai/#contact)
  or email support@ashlr.ai. The form opens a draft for you to review before sending.
- Ask, or show what you built, on [Discord](https://discord.gg/rtBcPuDJxG).
- Report a fault or wish for something in an [issue](https://github.com/ashlrai/spool/issues).
  Leave out keys and names of accounts.
- If you found a way to harm others with Spool, do not describe it in public. Ask on Discord
  for a maintainer, and write to them alone.
- Want to help? Your agent can [take a job](../AGENTS.md), and so can you.

## What leaves your computer

Spool has no account, no server of its own and sends nothing to us. It talks to what you
connect:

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

It sets no cookies, counts nobody and loads nothing from another place. It is hosted by
Vercel. The downloads come from GitHub, where Spool is built.
