# Provider software updates

Use [`adapters/upkeep.py`](../adapters/upkeep.py) to see which provider tools a machine has, check their releases and apply one reviewed update. It runs with Python 3.9 or later and the standard library. It needs no provider API keys. It never sends a task, installs a missing tool, changes account settings or requests a restart.

Run the following commands from the repository root. On Windows, use `python` in place of `python3`.

```sh
python3 -I -S adapters/upkeep.py
python3 -I -S adapters/upkeep.py --check
python3 -I -S adapters/upkeep.py --check --tool claude --tool codex
python3 -I -S adapters/upkeep.py --check --tool claude --claude-channel stable
```

The first command reads local metadata and version commands. A check also contacts the relevant public release catalogs. Grok uses its native read-only update command. Close or finish work in the affected application before applying an update.

## Apply a reviewed version

`--apply` requires one explicit `--tool` and always runs a fresh check. Pass both versions from the previous report to protect a decision made on another process or host. The numbers in this example illustrate the argument format.

```sh
python3 -I -S adapters/upkeep.py --apply --tool codex \
  --expect-current 0.172.0 --expect-available 0.179.0
```

Use the same `--claude-channel` on check and apply. If either version changes before an update, the adapter declines the write. If the exact target is already installed, it can return `current` without writing anything. There is no option to provide an installer URL, executable path, package name or custom command.

## What can be updated

| Tool IDs | Supported route |
| --- | --- |
| `claude` | [Native Claude Code](https://code.claude.com/docs/en/setup#install-a-specific-version) 2.x uses a specific version from the [latest](https://downloads.claude.ai/claude-code-releases/latest) or [stable](https://downloads.claude.ai/claude-code-releases/stable) feed. The default feed is latest. The adapter respects the `DISABLE_UPDATES` environment flag. Recognized [Claude Code casks](https://formulae.brew.sh/cask/claude-code) follow Homebrew. The [GLM Coding Plan](https://docs.z.ai/devpack/tool/claude) adapter uses this same executable. |
| `codex` | The existing [OpenAI npm package](https://learn.chatgpt.com/docs/changelog) or [Homebrew cask](https://formulae.brew.sh/cask/codex) on the 0.x line. The CLI and desktop app are checked separately. |
| `grok` | The internal 1.x stable channel uses [Grok's versioned updater](https://docs.grok.com/build/cli/reference). The adapter checks `grok --no-auto-update update --check --json` before and after an update. It never switches to the [unified CLI](https://docs.grok.com/build/whats-new). |
| `agy`, `devin` | The [Antigravity](https://formulae.brew.sh/cask/antigravity-cli) and [Devin](https://formulae.brew.sh/cask/devin-cli) casks. Standalone installs use their vendor updater. The [Devin installer](https://cli.devin.ai/install.sh) declines an existing standalone executable in place of its expected symlink. Spool leaves those older installations unchanged. |
| `cursor-cli` | A recognized [Cursor CLI cask](https://formulae.brew.sh/cask/cursor-cli), or the standalone macOS layout created by the [Cursor installer](https://cursor.com/install). Both user launchers must point to the same installed package. |
| `gemini` | The [Google npm package](https://github.com/google-gemini/gemini-cli/releases) on the 0.x line. Homebrew [disabled the formula](https://formulae.brew.sh/formula/gemini-cli). A check returns `manual` with `unsupported_package` for disabled or deprecated packages. Spool never replaces Gemini with another CLI. |
| `ollama`, `lms` | Check [Ollama](https://docs.ollama.com/faq) and [LM Studio](https://lmstudio.ai/changelog) before updating. A recognized Ollama formula can be upgraded when stopped. The Ollama desktop bundle owns its CLI. For `lms`, a commit alone cannot establish the package version. |
| `claude-desktop`, `claude-duet`, `grok-bot` | Eligible macOS casks and standalone, user-owned copies of [Claude Desktop](https://formulae.brew.sh/cask/claude), [Claude Duet](https://formulae.brew.sh/cask/claude-duet) and [Grok Bot](https://formulae.brew.sh/cask/grok-bot). Managed installations should follow the organization's policy. |
| `chatgpt`, `codex-app`, `lm-studio` | Eligible macOS Homebrew casks require a matching application ID, signature and receipt. A standalone installation stays with its app updater. See [managed ChatGPT updates](https://learn.chatgpt.com/docs/enterprise/manage-app-updates). |
| `devin-desktop`, `cursor`, `chrome` | Use the application updater. [Chrome](https://support.google.com/chrome/answer/95414?hl=en) needs a relaunch, which can interrupt browser-based collection. |

The adapter checks standard user and system install locations. Unsupported launchers, unknown package layouts and stale receipts can block updates. Platform coverage varies by installer. Windows supports recognized npm installs through Node and checks known desktop uninstall entries. Linux supports known CLI layouts and checks selected Debian desktop packages. System-managed desktop packages remain manual. A catalog can lag a vendor's rollout, especially for self-updating apps. A lower version is never selected.

## Update checks and limits

* The adapter uses fixed command arguments, an isolated work directory and a small environment. It ignores ambient API tokens and runs no shell command supplied by the user. Native update commands need access to the user's existing installation directory.
* [npm](https://docs.npmjs.com/cli/v11/commands/npm-install) updates require npm 11 in the owning prefix. The preview must identify the exact package change and account for every affected path inside that package. Installation uses the public npm registry, a pinned version and disabled lifecycle scripts. Shared-prefix npm writes on Unix use a child-only 022 file creation mask.
* [Homebrew](https://docs.brew.sh/Manpage) updates require a recognized version 5 through 7, official package metadata and a dry run with one exact upgrade. Additional package changes, unsupported hooks, missing checksums on casks or ambiguous output stop the update. The adapter disables automatic cleanup, dependent upgrades and auto-update of Homebrew itself.
* Before writing, the adapter rechecks the installation and looks for active executable images, including older versions of the same native CLI. A desktop app's embedded CLI has its own path. The check never reads prompts or process arguments. A generic interpreter process may conceal a script's identity, and an application can start after the final check. Schedule changes between runs.
* Each request gets at most one update attempt. A timeout or inconsistent post-update version produces `failed`. If an installer exits nonzero but the installation independently verifies at the exact target, the receipt includes `verified_after_nonzero`. Review that detail before continuing.

## Standalone macOS packages

A check reads public catalog metadata. A single-tool apply can download the exact vendor artifact through HTTPS. It requires an allowlisted release URL and a matching Homebrew SHA-256 digest. No installer script is downloaded or run. The download is capped at 768 MiB. ZIP and tar contents are limited to 2 GiB. A check may find a release that later fails staging, for example if the app has become active.

* **Cursor CLI** also requires the publisher's checksum. Spool stages a version directory under the existing user installation and exchanges the two verified symlinks individually. It retains the old version directory. The new launcher must report the requested version.
* **Claude Desktop and Duet** use vendor ZIPs. **Grok Bot** uses a read-only disk image mounted privately with no Finder window. Spool checks bundle ID, signing team, architecture, version, ownership, permissions, nested signatures and Gatekeeper acceptance before replacing the app. It exchanges the directories atomically and validates the installed bundle again.
* Device enrollment, the `DISABLE_UPDATES` flag, unsupported ownership, an unexpected launcher or an existing recovery directory stop the standalone path. Spool never asks for administrator permissions, quits an app, disables macOS protections, changes the provider's update preferences or starts an installed app.
* If confirmation fails, Spool tries to restore the previous entries while the tool is idle. A `failed` result with `restored_previous` confirms restoration. If a process starts or an entry changes unexpectedly, Spool may leave a private `.spool-recovery-<tool>` directory beside the application or launchers. A subsequent check reports `recovery_required` and blocks another attempt. Keep that directory until you have inspected both versions and confirmed a working installation. The two Cursor symlinks can be at different versions after an interruption.

## Read the report

A valid request prints one compact JSON object and exits with code 0. Check each tool's `state` before relying on it. Invalid arguments exit with code 2. Output excludes local paths, command logs and account identifiers. Allow 60 seconds for a check, 465 seconds for an update to one of the four tools with standalone macOS package support, and 245 seconds for other single-tool updates.

```json
{
  "version": 1,
  "observed_at": 1797884400,
  "platform": "macos",
  "tools": {
    "codex": {
      "current": "0.172.0",
      "available": "0.179.0",
      "manager": "npm",
      "state": "available",
      "detail": "newer_release"
    }
  }
}
```

`observed_at` is Unix time in seconds. Platforms are `macos`, `linux` and `windows`. Either version can be null. The manager is `native`, `npm`, `homebrew-cask`, `homebrew-formula`, `app`, `system`, `unknown` or `none`.

| State | Meaning |
| --- | --- |
| `missing`, `installed` | No recognized installation found, or a local inventory result. |
| `current`, `available` | The release matches, or a newer candidate exists. An update still requires a successful preflight. |
| `running`, `manual` | Wait for active work to finish, or use the owning application or manager. |
| `blocked`, `unknown` | A condition prevented the update, or the check could not establish the answer. |
| `updated`, `failed` | The target version was verified, or an attempted write needs review. Check the actual installation before retrying a failure. |
