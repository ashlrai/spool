# Read usage from a web page

Some limits appear only on a page: Grok's week, Claude Duet, and the credits of OpenAI
and Anthropic. Spool can read those pages in the Chrome where you are signed in. It
takes the numbers on the page and leaves passwords, cookies, messages and network
traffic alone.

Say what to read in `browser.json`, next to `pool.json`. **Already have a pool?**
Do not run the new-pool example below. Keep your existing `browser.json` and edit it
in place, preserving its other settings and sources. Check that each window exists
and is an `observed` window not already owned by another reader; its freshness
limit must exceed the reading interval ([Limits of your own](usage.md#limits-of-your-own)).

For a new pool only, start with:

```sh
spool init my-pool --track grok,openai,anthropic
```

After init succeeds, enter the new folder and create its first profile. This command
refuses to overwrite an existing regular profile:

```sh
cd my-pool && (
  set -C
  umask 077
  cat > browser.json <<'JSON'
{
  "version": 1,
  "timezone": "America/New_York",
  "interval": 2,
  "sources": {
    "grok": {"account": "Example Ultra", "windows": {"weekly": "grok-week"}},
    "openai": {"account": "Example Org", "windows": {"credit": "openai-grant"}},
    "anthropic": {"account": "Example Team", "grant": "API credit (Ultra)",
                  "windows": {"credit": "anthropic-grant"}}
  }
}
JSON
)
```

- `account` is the text of the account button on that page, letter by letter, and `grant`
  the name of the credit. `timezone` is the one the page uses for its dates. For Claude it
  has to be the one of your computer.
- `interval` is in minutes. It has to be shorter than a reading counts, which is five.
- Leave out what you do not have. A limit that a program already reads cannot be here too.

There are two readers. Use one of them for each limit.

## On a Mac, without an extension

Open each page alone in a normal Chrome window of its own, and leave it open and not
minimized:
[Grok usage](https://grok.com/dashboard/usage),
[OpenAI credit grants](https://platform.openai.com/settings/organization/billing/credit-grants),
[Anthropic billing](https://platform.claude.com/spending/billing). Then:

```sh
spool browser access
spool browser grok --refresh
spool browser grants openai --refresh
spool usage
```

`access` shows whether this program may control Chrome and use Accessibility, which macOS
asks for each program, so the app and your terminal need it separately. To have macOS ask
you, add `--request automation` or `--request accessibility`, with `--expect-pool` and the
**Pool sha256** that `spool pool` prints. Swift has to be installed.

`--refresh` reloads the page where it is and reads it twice. With it, `--open-usage` may
open the page or bring it forward. Without `--refresh`, the command only shows what it
would read, and its **Binding sha256**. A timer adds `--refresh --if-due --expect BINDING_SHA256`, which
does nothing if the last reading is younger than `interval`. The app can read again by
itself while it is open, once you allow it in **Resources → Usage**, under **Grok** and
**Grants**.

### Refresh organization grants on macOS

A credit counts if the page shows that it was issued, is active, has something left and
ends in the future. For Anthropic it also needs the name in `grant` and the scope `API`.
`spool browser grants anthropic --refresh` answers with one of these:

| Status | Meaning |
| --- | --- |
| `observed` | The credit that ends first was read. |
| `inactive` | The page is right, and there is no credit to use now. |
| `unavailable` | The account, the table or the change of a credit could not be verified. |
| `not_due` | The last look is recent enough. |

Only `observed` gives work to do. [Credits that expire](usage.md#credits-that-expire) says
what happens when one is used up.

## With a Chrome extension

This works on macOS and Linux with Chrome or Chromium 120, and also reads Claude's page.
It opens the pages in background tabs, so you will find them in the history.

1. Run `spool browser prepare browser.json --out reader`. On a Mac, keep the folder
   outside Desktop and Documents, because Chrome may not be allowed to read there.
2. Open `chrome://extensions`, switch on developer mode, choose **Load unpacked** and
   select `reader/extension`. Copy the ID of **Spool Usage**.
3. Run `spool browser register reader --extension-id ID`. For Chromium, add
   `--browser chromium` here and to `status` and `unregister`.
4. Click the extension once. A second click stops it.
5. Compare `spool usage` with the pages.

`spool browser status` shows whether the registration, the reader and the pool still fit
together. After a change to the pool or an update of Spool they do not. It does not
notice a change of `browser.json`. In each case run
`spool browser unregister reader --extension-id ID` and start again with a new folder. To
remove it, do the same and delete the extension in Chrome.

Claude's page does not say whose it is, so use a browser profile that is signed in to one
account only. Make the pool with `--track claude-web,duet` and add this source. If Claude
Code already [reports the week](providers.md), leave out `claude-web` and the first line:

```json
{
  "claude": {"windows": {
    "This week": "claude-week",
    "Claude Duet credit": "duet-week",
    "24-hour limit": "duet-day"
  }}
}
```

Claude Duet's 24 hours start with the first use. Until then the page names no end for
them, and Spool counts all of them as left.

`"offers": true` beside `windows` also notes when a
[free reset](usage.md#use-a-free-claude-reset) ends. The group in the pool has to be called
`claude`. The extension never presses anything.

## When a reading fails

- A page that looks different from what Spool expects gives no reading, and its limits
  give no work until the next good one. Check the account text, the time zone, and that
  the page is in English with US dollars. If only a card of Claude Duet is gone, only its
  limit gives no work.
- An exclamation mark on the extension means that a source failed. Its tooltip says which.
  If you use one of its tabs yourself, it lets go of that page until you switch it off and
  on or start Chrome again.
- With the browser closed, the last reading counts until it is five minutes old.
- More rows than the page shows at once, or two credits that end at the same time, cannot
  be read.

In Safari, `dashboard.py` in the pool's folder can read the page of Claude, OpenAI or
Anthropic that is in front, once. `python3 -I dashboard.py --help` shows how. Pass what it
prints to `spool observe`.
