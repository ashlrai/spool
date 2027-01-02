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
`api.openai.com`. Anywhere else the stand-in is worth nothing. If an answer
quotes the key, the program sees `[OPENAI_API_KEY]`. When the program ends,
the stand-in stops working. Other keys that are set in your shell still reach the
program as they are.

## Bring the keys you already have

```sh
spool vault import .env --clean
```

Spool knows where the keys of about twenty services belong. It keeps those, and
with `--clean` it takes their values out of the file. A program that you start
without `spool vault run` then finds `kept-in-spool-vault` there instead of a
key. If a name is there twice, the last line counts, as it does for programs.
The other one stays in the file and is listed. So does a key that differs from
the one already in the vault. Comments and references such as `${OTHER_KEY}` are
left alone.

Other names that end like a key, such as `ACME_API_KEY` or `DB_PASSWORD`, stay in the
file and are listed. So does a key with a `;`, a space or a stray backtick in its value,
because Spool cannot tell which part is the key. A password inside an address such as
`DATABASE_URL` is not noticed. For a key that is listed, say where it may go:

```sh
spool vault set ACME_API_KEY --for api.acme.dev
```

Every stand-in `NAME` comes with a `NAME_URL`, so an agent can call any service:

```sh
curl "$ACME_API_KEY_URL/v1/items" -H "Authorization: Bearer $ACME_API_KEY"
```

This works with `Bearer`, custom headers such as `x-api-key`, and the name and
password form that Git and Stripe use. Answers stream as they arrive. A service
on your own computer works too: `--for localhost:8124`.

Some tools insist on the real key. `gh` and most other command line tools call
their service directly, and a stand-in in `GH_TOKEN` even hides the sign-in that
`gh` has. Telegram wants its token in the address. `--open` keeps a key that is
handed over as it is, and only when you name it with `--with`, or when it
belongs to the [account](#the-right-account-for-each-organization) you run as.
Its value is taken out of whatever the program prints into a pipe, but the
program itself can do anything with it. With `--with`, a program gets only the
keys you name.

`spool vault list` shows every key by name: where it may go, how a program gets it
and when one last used it. The [app](../desktop/README.md) shows the same under
**Resources**, next to your accounts. You can add, replace, import and forget keys
there. It has no way to show you a value.

## One vault for everything

Keys are per person, not per project. A worker in your pool that lists
`OPENAI_API_KEY` under `env` finds it in the vault when it isn't set. An empty value and
the `kept-in-spool-vault` of a cleaned file count as not set. It gets the key itself, not
a stand-in. To put a key into the vault of another of your computers that has Spool:

```sh
spool vault send OPENAI_API_KEY --to studio
```

The value travels inside SSH and is never part of a command. Use it there with `spool
vault run`. [Workers on another computer](three-macs.md#use-a-coding-agent-there) do
not look into its vault.

## The right account for each organization

`gh`, `aws` and most tools act as whoever signed in last on the whole computer.
That is how a change for one client lands in another client's account.

```sh
spool account add work --owner acme --email you@acme.dev
spool as work -- gh auth login        # once
spool as                              # which account would it be here?
spool as -- gh pr create              # from then on
```

The owner of the repository's Git remote decides which account is used. That is
the one called `origin`, or the only one. `spool as --remote NAME -- COMMAND` goes by
another one. If an account isn't for that owner, or
none is, Spool says so and runs nothing. The program gets that account's own
sign-ins for `gh`, `aws`, `gcloud`, `az`, `docker`, `kubectl` and `npm`, its own
email address for commits and all of its own keys (`spool vault set work/GH_TOKEN --open`).
Keys that aren't for an account come along as stand-ins, except those that sign
in to a tool, such as `GITHUB_TOKEN`. Variables of the surrounding shell that are named
like a key or belong to one of these tools are left behind, and so are Git settings from
`GIT_CONFIG_COUNT`. `GH_HOST` and `GH_REPO` stay, because they say what `gh` asks about and
not who asks. Others come along, even with a password inside: `DATABASE_URL`.

[The loop](improve.md#give-it-full-authority) and what Spool asks about your
[teammates](persistent-agents.md) choose the account by themselves. Only where none is for
that owner do they act as whoever signed in last. Where two are, or the list cannot be
read, they leave GitHub alone and say why.

`spool account list` shows which tools have a sign-in in the files of an account. It
does not ask the services, so one that has ended since is still listed. To change an
account, add it again. Its email address and SSH key stay as they are unless you give
new ones, and `--email ''` or `--ssh-key ''` takes one away.

It works for MCP servers as well. Put `spool` in front of the server's command:

```json
{"command": "spool", "args": ["as", "work", "--", "npx", "-y", "some-mcp-server"]}
```

## What it does and doesn't protect

- Keys are kept in the login keychain on a Mac. Elsewhere, and in a Mac session
  without a keychain such as SSH, they are in files that only you can read. So
  are keys of more than about 1,900 characters. `spool vault list` says which.
- A stand-in protects a key from logs, prompts, commits, crash reports and
  other hosts. An agent can still *use* the key at its service while it runs.
- A worker that gets a key itself, by its `env` in the pool file, could repeat it. Spool
  takes out a key it knows by its name or its length, and an answer that writes that
  value into a file counts for nothing unless the file had it already. A stand-in of
  the vault covers more than this.
- A key is taken out of an answer in the form it was sent. If a service encodes
  it in another way, splits it, or compresses its answer unasked, the program
  can see it.
- Stand-ins need a program on this computer and a direct connection. A container
  has a `localhost` of its own, WebSockets are refused, and the proxy doesn't use
  `HTTPS_PROXY`. If your shell sets `HTTP_PROXY`, add `127.0.0.1` to `NO_PROXY`.
- A key goes only to a service whose certificate your system accepts, or the file or folder
  in `SSL_CERT_FILE` or `SSL_CERT_DIR` of your terminal. No file of a project can name one.
- With an `--open` key and a pipe, Spool also waits for anything the program left
  running that still holds its output.
- Programs that run as you can ask the keychain or read your files, as they
  always could. Run agents you don't trust in a sandbox.
- With an account, Git over SSH uses the keys on this computer unless the
  account has its own: `--ssh-key ~/.ssh/work`. If the server refuses that key,
  an `IdentityFile` for the same host in `~/.ssh/config` is tried next. Git over
  HTTPS has a password for github.com only, from the account's `gh`.
- With an account, Git takes no sign-in from your own files and settings: not from
  `~/.netrc`, `http.extraHeader`, `http.cookieFile` or another credential helper. Of an
  address in `url.*.insteadOf`, it uses all but the name and password. You can give one
  command something else: `spool as -- git -c http.extraHeader=...`. A password in the
  address of the repository's own remote and a certificate in `http.sslCert` still count.
- `gh` keeps its tokens in the keychain of the whole computer, by user name.
  Before the first `gh auth login` in an account, `gh auth token` answers with
  the sign-in from outside it.
- `glab` has one sign-in for each host on the whole computer. Give an account
  its own with `spool vault set work/GITLAB_TOKEN --open`. The same goes for
  tools that aren't named above, such as `vercel` or `wrangler`.
- `aws` keeps SSO sign-ins in `~/.aws` by the name of the session. Give each
  account's session a name of its own.
- `docker` keeps an account's passwords in a file that only you can read, not in
  the keychain. It doesn't see your contexts, so set `DOCKER_HOST` if your engine
  isn't at `/var/run/docker.sock`.
- `spool account remove` deletes the account's folder. Run `gh auth logout` in
  the account first to take its token out of the keychain. Its keys stay in the
  vault until you remove them with `spool vault remove NAME`.
