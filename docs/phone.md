# Watch and steer from your phone

Your computer serves a small page, and your phone opens it. Answer what [waits for
you](inbox.md), see who works on what and how much of each plan is left, write to a job,
pause or stop. If you allow it, you can start work and ask the [leader](lead.md) too.

It reaches the phone over [Tailscale](https://tailscale.com/download), a private
network between your own devices. There is no Spool account and no public address.
This is remote control of your existing factory, not a hosted factory. Keep its computer
and remote server running and reachable; if they go offline, the phone cannot read
current status or send controls. [Provider-hosted jobs and planned factory continuity](hosted.md)
are separate from phone pairing.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../site/images/phone-dark.webp">
  <img src="../site/images/phone.webp" width="300" height="649" alt="Example phone Home page: six agents from four tools at work in the infinity loop, with an inbox decision and Pause and Stop controls.">
</picture>

## Set it up

1. Install Tailscale on the computer and on the phone, with the same account.
2. In the app, open **Phone** at the foot of the sidebar and untick what a phone may not
   do. Select **Turn on**, then **Connect**. The first time, Tailscale may ask you to
   allow HTTPS.
3. Pair where you plan to open Spool. On an iPhone, the Home Screen web app
   may need its own pairing even if Safari is paired.
   - **In a browser.** For a quick look, scan the QR code, open the link in
     Safari or your usual browser and tap **Pair this phone**.
   - **On the iPhone Home Screen.** In Safari, open the private HTTPS address
     shown in **Phone access**. Leave off `#pair=` and the code. Tap **Share**,
     then **Add to Home Screen**. Turn on **Open as Web App** if shown and tap
     **Add**. Open the new icon, type a fresh code from your computer and tap
     **Pair this phone**.
4. Reopen the private address in the same browser or tap the same icon again.
   Check that you see your factory without entering another code.

Each code works once and expires after ten minutes. If you just paired in
Safari and the icon asks for a code, select **Pair another phone** on the
computer. If the code expired, select **Make a new code**.

For a smaller view of running and finished jobs, open `/companion` in a paired
browser.

Keep the desktop app open on your computer. If its server stops, the app starts
it again within a minute. To use a terminal instead, start the server in your
pool's folder and leave it running.

```sh
spool remote serve --start --leader codex,claude --live --all-in
```

After `--leader`, name workers of your pool. Then run this in a second terminal
in the same folder.

```sh
spool remote connect
spool remote pair
```

`pair` registers the private address and prints it along with a QR code, a
link and a code to type. For the Home Screen web app, open just the address
as in step 3. Enter the unused code only after you open the icon. If the code
expires, repeat just the last command.

## What it may do

| | Needs |
| --- | --- |
| See work, results, jobs, what is left, what the last 24 hours [cost](analytics.md#see-what-it-costs) and how your computers do | A paired phone |
| Answer what [waits for you](inbox.md), and choose what Spool does by itself | A paired phone |
| Sign in to [Codex or Grok](providers.md) again, with a code that you enter on the page of the provider | A paired phone |
| Write to a job, pause, go on, stop, cancel or retry | A paired phone |
| See what the [improvement loop](improve.md) released and what waits, or how much it kept on its own branch, and pause it | A paired phone |
| Start work, for some hours or until the queue is empty | `--start` |
| Ask the leader, read the last 20 questions and answers, and do what it offers there or take that back | `--leader` with the workers that may answer |

The computer decides which workers and accounts count, how many jobs agents work on at
once (`--jobs`, as many as the pool has places) and after how many hours at the latest no
new one begins (`--max-hours`, 8). A phone cannot add jobs or see code, patches, commands
or the names of files. When you open a job, it gets the goal, your notes and who tried it, with
what the check said each time: passed or failed.
A question of an agent and an answer of the leader are shown in full. In them, and in what
other people wrote, "a file" stands for each name of one. A word that ends like a file
counts as one. A name without such an ending, such as Makefile, goes only if a job has it.
To sign in somewhere or to approve an update, somebody has to be at the computer.

In the app, all this is for the pool as you reviewed it. Once the pool changes, a phone
can watch, write notes and pause, but starts and answers nothing until you allow the new
version in the app. To turn phone access off or remove a phone there, you need not allow it
first. If only limits went down, it goes on as before. When this factory rests while
another one on the computer works, the first page says so.

## On the phone

The page looks for news every few seconds. When no answer comes for 15 seconds, it says
how old everything is. It goes on by itself once there is a connection again.

- It opens on **Home**, with the work seen in the latest reading and a reminder when something
  waits in **Inbox**. Open the inbox to answer it. A stale reading shows what was last seen, not
  what is working now. Coming back to the page keeps the view you chose.
- The host groups describe worker configuration, not where a call ran. Jobs lists up to 60
  jobs of this factory, also after an edit of the pool. What runs comes first, then what is
  stuck, what waits with the next one on top, and the latest results. A job that you approved
  for the pool as it was before an edit waits on your computer alone. Home queue totals can
  include more.
- **Persistent agents** have a list of their own, with the age of the last sign of each. A dashed
  mark in the loop is a [report from your computer](team.md#current-activity-reported-by-the-owner)
  that one works now. It ends after two minutes unless it is renewed, also between two looks, and
  counts as no agent or call of this factory. While a worker of its own account has a call, the loop
  shows that call and not the report too. The phone gets no words, titles or links of theirs here.
- It can [tell you when something waits](inbox.md#be-told-while-you-look-elsewhere) while it
  is closed. That is off until you turn it on in **Inbox**.
- What you type stays on the phone until it has arrived, even if you close the page.
- If you serve another factory at the same address for a while, the phone keeps its key to this
  one. It can be paired with both.
- **Stop** and **Cancel job** take a second tap.
- While it is open, it says when a job finished, when something needs you and when the
  leader answered, also to a screen reader.
- It can be used with a keyboard alone. On an iPhone it follows the text size you chose.

## How it stays private

- The server listens on the computer itself only. Tailscale brings it to your
  devices, encrypted.
- A code works once, for ten minutes and five tries. The computer keeps only
  fingerprints of codes and keys.
- A phone belongs to the Tailscale person who paired it. A copied key is of no use to
  anyone else.
- Requests from the public internet through Tailscale Funnel are refused. `connect`
  stops if Funnel is on for that address or if you already serve something else there.
- The page loads nothing from other sites. HTML in a note or an answer stays text, and a
  link in an answer names the site it opens.
- `.spool/remote.log` says which phone did what and when, but not what you wrote.

Anyone who holds your unlocked phone can use the page. If you lose it, take its access
away at once:

```sh
spool remote devices
spool remote revoke ID
```

`--all` removes every phone and every [chat](chat.md). `spool remote connect --off`
takes the page off your network.

## Without Tailscale

A [chat app](chat.md) needs no private network. Or use your own reverse proxy. It has
to give you a private HTTPS address, pass on the `Host` header and forward to
`http://127.0.0.1:8470` with HTTP/1.1. Many versions of nginx need `proxy_http_version 1.1;`
for that. With HTTP/1.0 the page only says "Request refused".

```sh
spool remote pair --url https://spool.internal.example
```

Spool cannot tell then who is calling, and the phone's key is the only check. Never
put it on the open internet.
