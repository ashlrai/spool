# Read usage in background tabs

Use this optional Chrome or Chromium extension when a plan shows limits on a
dashboard. It opens an inactive tab for each selected site, reads the rendered
meters or grant rows, and passes a small report to a local Spool process.
Workers stay disabled until you configure and authorize them separately.

## Start with one site

Use an installed Spool binary, Chrome 120 or later and Python 3.9 or later
with a time zone database on Linux or macOS. Keep the binary, pool and reader
in stable, private directories accessible to the browser's native host.
On macOS a directory under your home outside Desktop and Documents avoids
relying on browser access to those protected folders.

```sh
spool init my-pool --track grok
cd my-pool
cat > browser.json <<'JSON'
{
  "version": 1,
  "timezone": "America/New_York",
  "interval": 2,
  "sources": {
    "grok": {"account": "Example Ultra", "windows": {"weekly": "grok-week"}}
  }
}
JSON
```

1. Sign in manually. On the [Grok usage page](https://grok.com/dashboard/usage)
   check the account button and weekly meter. Replace `Example Ultra` with the
   exact visible button text. Keep the profile and generated files private.
2. Run `spool browser prepare browser.json --out reader`. This creates a
   private directory. Inspect `reader/extension/manifest.json` and its scripts.
3. In the intended profile, open `chrome://extensions`, enable developer mode,
   choose **Load unpacked** and select `reader/extension`. Verify the sites.
   Copy the ID for **Spool Usage**. The extension starts switched off.
4. Run `spool browser register reader --extension-id YOUR_EXTENSION_ID` with
   that ID. Add `--browser chromium` for Chromium. This installs the
   [native messaging](https://developer.chrome.com/docs/extensions/develop/concepts/native-messaging)
   registration for the current OS user and that one extension ID. An existing
   registration blocks installation. Spool checks the generated files, pool
   digest and executable paths. You must ensure the ID belongs to the exact
   extension you loaded.
5. Click the Spool Usage extension once to start. Read the badge tooltip for
   each source. Run `spool usage --table` for a single report, or
   `spool usage --table --refresh --watch 120` to include CLI collectors.
   Check the results against the dashboards before using them to route work.

The interval is in minutes, from 1 to 60. It must be shorter than each
observed window's lifetime, which defaults to five minutes. Each poll can
create visible tabs and browser history entries. Chrome can defer alarms
while asleep. Old readings expire independently of the browser.

Click again to stop. For removal, stop polling, run
`spool browser unregister reader --extension-id YOUR_EXTENSION_ID` with the
same browser option, then remove the extension in Chrome. Unregister before
moving the directory. If already deleted, pass its original absolute path.
After changing a pool or updating the software, unregister and prepare a new
reader, reload it in Chrome and register the current ID.

## Add other sources

For a fresh pool use `--track grok,claude-web,duet,openai,anthropic`.
The following profile shows all four sites. Remove any site, meter or grant
you cannot confirm. Use the time zone displayed by the dashboards. Use a
dedicated browser profile for a single Claude account because its Usage
dialog does not establish account identity.

```json
{
  "version": 1,
  "timezone": "America/New_York",
  "interval": 2,
  "sources": {
    "grok": {"account": "Example Ultra", "windows": {"weekly": "grok-week"}},
    "claude": {"windows": {
      "This week": "claude-week",
      "Claude Duet credit": "duet-week",
      "24-hour limit": "duet-day"
    }},
    "openai": {"account": "Example Org", "windows": {"credit": "openai-grant"}},
    "anthropic": {
      "account": "Example Team",
      "grant": "API credit (Ultra)",
      "windows": {"credit": "anthropic-grant"}
    }
  }
}
```

* [Grok](https://grok.com/help/models-and-usage/usage-limits) uses the weekly
  included meter. A 1% used reading means 99% left. A UTC reset date ends
  eligibility at the start of that date. Additional usage and API credit
  balances never fill the weekly window.
* [Claude](https://claude.ai/settings/usage) must display the Usage dialog.
  A redirect to the site's `/new` page is accepted only for that dialog.
  With `--track fable`, add `"Claude Fable":"fable"` or `"Fable":"fable"`
  only if that exact label, meter and reset are present. A missing required
  meter invalidates the whole site's sample. The weekly-only profile
  covers just that window. Attach additional applicable limits before use.
* [OpenAI](https://platform.openai.com/settings/organization/billing/credit-grants)
  requires one positive active grant. [Anthropic](https://platform.claude.com/spending/billing)
  requires one positive matching grant with API scope. Both require a
  readable issue date that has arrived and a future expiry. Grant percentages cannot establish a provider-enforced spend cap.

## What happens on a failed reading

The extension requests [script access](https://developer.chrome.com/docs/extensions/reference/api/scripting)
on selected origins. Its bundled reader accepts only the listed dashboard
paths and checks two consecutive samples in the same top-level document.
It reads no cookies, saved tokens, network traffic or chat messages. The
native process receives labeled rows, normalizes them locally and writes
only usage accounting into Spool. It cannot start jobs. An authorized batch
already waiting on the same pool can wake up when a window becomes usable.

If you take over a tab, the reader relinquishes it and pauses that source.
Check the page and sign-in, then toggle off and on. An exclamation mark
means at least one source failed. Check the tooltip for details. A rejected
reading can immediately block those windows. When the host cannot be reached
the last reading lasts at most until its freshness deadline or reset. Stopping
the extension also leaves prior readings subject to that deadline.

## Verify without a provider

Run `node --test adapters/browser/*.test.js` and `cargo test --test browser`.
For the complete integration test, set `CHROME_FOR_TESTING` to a Chrome for
Testing executable, run `cargo build`, then `python3 tests/chromium_bridge.py`.
This uses an isolated profile and a local fixture. An exhausted period ends,
a new reading wakes a waiting batch, and one fake worker repairs a file.
Resuming the batch must leave the dispatch count at one.
