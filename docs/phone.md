# Watch and steer from your phone

Phone access puts a small Spool page on your phone. See who is working and on
what, read each allowance and its reset, send a note to a running job, pause
or stop. If you allow it, you can also start work and talk to the leader.

Your computer serves the page. It reaches your phone over
[Tailscale](https://tailscale.com/download), a private network between your
own devices. There is no Spool account, no relay and no public address.

## Set it up

1. Install Tailscale on the computer and on the phone, and sign in to the
   same account on both.
2. In the desktop app, select **Phone**, choose what a phone may do, then
   select **Turn on**.
3. Select **Connect**. The first time, Tailscale may ask you to turn on HTTPS
   for your network on its own page.
4. Scan the code with the phone's camera and confirm. Add the page to your
   home screen to open it like an app.

Phone access runs while the desktop app is open, and keeps the computer awake.

From a terminal, use the same steps on any system:

```sh
spool remote serve --start --leader codex,claude --live --all-in
```

Leave that running. In another terminal, beside the same `pool.json`:

```sh
spool remote connect
```

```sh
spool remote pair
```

`pair` prints a QR code, a link and a typed code. Leave out `--start` and
`--leader` for a phone that may only watch, send notes, pause and stop.

## What a phone can do

| Action | Needs |
| --- | --- |
| See work, results, jobs, allowances and computers | Pairing |
| Send a note, pause, resume, stop, cancel or retry a job | Pairing |
| See what the [improvement loop](improve.md) released and what waits, and pause it | Pairing |
| Start work for a limited time | `--start` on the computer |
| Message the leader | `--leader` with the workers that may answer |

The computer decides which workers and accounts a shift may use, and for how
long. A phone can't change that, add jobs, see code or patches, open files or
read a command. Paths, commands and credentials are never sent to it.

## How it stays private

* The server listens only on the computer itself. Tailscale carries it to
  your signed-in devices over HTTPS.
* A pairing code works once, for ten minutes, and stops working after five
  wrong tries. The computer stores only fingerprints of codes and phone keys.
* Each phone is tied to the Tailscale person who paired it. A copied key does
  not work for anyone else.
* Requests from Tailscale Funnel, which is public, are refused. `connect`
  won't run while Funnel is on for the address, and won't replace something
  else that you already serve there.
* The page loads nothing from other sites. Notes are shown as plain text.
  Answers of the leader are laid out from Markdown. HTML in them stays text,
  and a link names the site it opens.
* `.spool/remote.log` records each action, the phone and the time. It does not
  record what you wrote.

Anyone holding an unlocked, paired phone can use the page. If you lose one,
remove it in **Phone access**, or run `spool remote devices` and then
`spool remote revoke ID`. It loses access at once. Use `--all` to remove every
phone.

To take the page off your network, run `spool remote connect --off`.

## Use a chat app instead

[Chat apps](chat.md) use the same server and permissions, and need no Tailscale.

## Use another private network

Any reverse proxy that gives you a private HTTPS address works. Forward it to
`http://127.0.0.1:8470` and pass the address when pairing:

```sh
spool remote pair --url https://spool.internal.example
```

Spool can't tell who is calling through a proxy like this, so the paired key
is the only check. Don't put it on the open internet.
