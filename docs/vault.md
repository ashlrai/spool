# Keys and accounts

Agents need keys to do useful work, and an agent that holds a key can leak it:
into a log, a commit, a prompt or a chat. Spool lets an agent **use** a key
without ever **holding** it.

```sh
spool vault set OPENAI_API_KEY        # paste it once, it is never shown again
spool vault run -- claude             # agents get a stand-in that works
```

Inside that program `OPENAI_API_KEY` is a random stand-in and
`OPENAI_BASE_URL` points at a small proxy on this computer. The proxy swaps
the stand-in for the key, only in request headers, and only on the way to
`api.openai.com`. Sent anywhere else, the stand-in is refused. If an answer
quotes the key, the program sees `[OPENAI_API_KEY]`. When the program ends,
the stand-in stops working.

## Bring the keys you already have

```sh
spool vault import .env --clean
```

Spool knows where the keys of about twenty services belong. It keeps those,
lists the ones it doesn't recognize, and with `--clean` takes the values out
of the file. For any other key, say where it may go:

```sh
spool vault set ACME_API_KEY --for api.acme.dev
```

Every key `NAME` also gets a `NAME_URL`, so an agent can call any service:

```sh
curl "$ACME_API_KEY_URL/v1/items" -H "Authorization: Bearer $ACME_API_KEY"
```

This works with `Bearer`, custom headers such as `x-api-key`, and the name and
password form that Git and Stripe use. Answers stream as they arrive. A service
on your own computer works too: `--for localhost:8124`.

Some tools insist on the real key. `--open` keeps a key that is handed over as
it is, only when you name it with `--with`. Its value is taken out of whatever
the program prints into a pipe, but the program itself can do anything with it.

## One vault for everything

Keys are per person, not per project. A worker in your pool that lists
`OPENAI_API_KEY` under `env` finds it in the vault when it isn't set. To use a
key on another of your computers:

```sh
spool vault send OPENAI_API_KEY --to studio
```

The value travels inside SSH and is never part of a command.

## The right account for each organization

`gh`, `aws` and most tools act as whoever signed in last on the whole computer.
That is how a change for one client lands in another client's account.

```sh
spool account add work --owner acme --email you@acme.dev
spool as work -- gh auth login        # once
spool as -- gh pr create              # from then on
```

The owner of the repository's Git remote decides which account is used. If an
account isn't for that owner, or none is, Spool says so and runs nothing. The
program gets that account's own sign-ins for `gh`, `glab`, `aws`, `gcloud`,
`az`, `docker`, `kubectl` and `npm`, its own Git address and its own keys
(`spool vault set work/GH_TOKEN`). Tokens from the surrounding shell are left
behind.

It works for MCP servers as well. Put `spool` in front of the server's command:

```json
{"command": "spool", "args": ["as", "work", "--", "npx", "-y", "some-mcp-server"]}
```

## What it does and doesn't protect

- Keys are kept in the login keychain on a Mac. Elsewhere, and in a Mac session
  without a keychain such as SSH, they are in files that only you can read.
  `spool vault list` says which.
- A stand-in protects a key from logs, prompts, commits, crash reports and
  other hosts. An agent can still *use* the key at its service while it runs.
- Programs that run as you can ask the keychain or read your files, as they
  always could. Run agents you don't trust in a sandbox.
- With an account, Git over SSH uses the keys on this computer unless the
  account has its own: `--ssh-key ~/.ssh/work`.
