// Opt-in reader for Claude Code. Inventory never opens the input gate.
// Quota collection requires a negotiated built-in /usage command.
import { accessSync, constants, mkdtempSync, realpathSync, rmSync, statSync } from "node:fs";
import { tmpdir, userInfo } from "node:os";
import { delimiter, isAbsolute, join } from "node:path";
import { fileURLToPath } from "node:url";

// Why there is no reading and what to do. Spool shows this to the person. Only
// errors made here count: the text of any other could hold private data.
class Told extends Error {}
const told = (why) => new Told(why);
// Spool then goes on with the last reading until that is too old.
const late = (why) => Object.assign(told(why), { exitCode: 75 });
const UNKNOWN =
  "Claude Code did not answer as this version of Spool expects. Update both: run claude update, " +
  "and the install line on https://spoolsf.com again.";
const AGAIN = "Start over in a new folder";
const IN_ENV = "and include it in env for this collector in pool.json.";
// Signed out, too old, or signed in with something that shows no limits. Its
// answer is the same.
const NO_PLAN =
  "Claude Code names no limits of a plan. Sign in to your plan with claude auth login. Spool " +
  "passes it no token or key from your terminal. If you are signed in, run claude update. If that " +
  `does not help, choose a limit of your own. ${AGAIN} with --limit claude=CALLS/TIME in place of ` +
  "its --track, or change pool.json: " +
  "https://github.com/ashlrai/spool/blob/main/docs/usage.md#limits-of-your-own";
const RETRY =
  "Run spool usage --refresh again in a few minutes. Until then the last reading counts while it is fresh.";

function check(value) {
  if (!value) throw new Error("No reliable Claude usage observation");
}

// How this computer reaches the internet, where that is only through a proxy or with certificates
// of its own. Spool passes on these, see `network` in src/transport.rs.
const NETWORK = Object.fromEntries(
  [
    ...["HTTPS_PROXY", "ALL_PROXY", "NO_PROXY", "https_proxy", "all_proxy", "no_proxy"],
    ...["SSL_CERT_FILE", "SSL_CERT_DIR", "NODE_EXTRA_CA_CERTS"],
  ].flatMap((name) => (process.env[name] ? [[name, process.env[name]]] : [])),
);

const empty = (v) => v && typeof v === "object" && !Array.isArray(v) && !Object.keys(v).length;
const none = (v) => Array.isArray(v) && !v.length;

function remainingBps(percent) {
  check(Number.isFinite(percent) && percent >= 0 && percent <= 100);
  // Dividing whole basis points by 100 gives the same Number as the
  // corresponding decimal percent. Compare there to round use up, since
  // multiplying by 100 can hide a tiny excess.
  let used = Math.round(percent * 100);
  if (percent > used / 100) used++;
  return 10000 - used;
}

function reading(row, now) {
  const { percent, resets_at } = row;
  // A limit that nobody has used yet starts with the next message and has no
  // reset until then. Count this reading for its five minutes, or Spool could
  // never send that message.
  if (percent === 0 && resets_at === null) {
    return { remaining_bps: 10000, reset_at: now + 300, unbegun: true };
  }
  // Date.parse accepts 24:00 as tomorrow. Require an actual clock time.
  check(
    typeof resets_at === "string" &&
      /^\d{4}-\d{2}-\d{2}T(?:[01]\d|2[0-3]):[0-5]\d:[0-5]\d(?:\.\d{1,9})?(?:Z|[+-](?:[01]\d|2[0-3]):[0-5]\d)$/.test(
        resets_at,
      ),
  );
  const day = resets_at.slice(0, 10);
  check(new Date(day).toISOString().slice(0, 10) === day);
  const reset = Math.floor(Date.parse(resets_at) / 1000);
  check(reset > now && reset <= 253402300799);
  return { remaining_bps: remainingBps(percent), reset_at: reset };
}

export function observation(report, options, now) {
  const { session, rate_limits: rates } = report;
  check(
    session.total_cost_usd === 0 &&
      session.total_api_duration_ms === 0 &&
      session.total_lines_added === 0 &&
      session.total_lines_removed === 0 &&
      empty(session.model_usage),
  );
  if (rates === null) throw told(NO_PLAN);
  check(rates);
  const extra = rates.extra_usage?.is_enabled;
  if (extra === true) {
    throw told(
      "Paid extra usage is switched on, so a call could cost money. Switch it off for your " +
        "Claude account. In the folder of your pool, run spool usage --refresh --collector claude.",
    );
  }
  check(extra === false);
  // Null while Claude Code cannot fetch them, as when it asked too often.
  const { limits } = rates;
  if (limits === null) {
    throw late("Claude Code could not fetch your limits just now. " + RETRY);
  }
  check(Array.isArray(limits) && limits.length <= 32);
  if (!limits.length) throw told(NO_PLAN);
  const windows = {};
  for (const row of limits) {
    const { scope, kind } = row;
    let id;
    if (kind === "weekly_all" && scope == null) {
      id = "claude-week";
    } else if (kind === "session" && scope == null) {
      id = "claude-short";
    } else if (
      kind === "weekly_scoped" &&
      scope?.model?.display_name === "Fable" &&
      scope.surface == null
    ) {
      // The default CLI template is pinned to Sonnet. A separate Fable
      // action shares the account window and must also fit its own cap.
      id = "fable";
    } else {
      // Refuse unknown limits.
      throw new Error("Unmapped usage window");
    }
    check(!Object.hasOwn(windows, id));
    windows[id] = reading(row, now);
  }
  check(windows["claude-week"]);
  // Only a pool from before December 30 does not know both.
  if (!options.dual && windows["claude-short"]) {
    throw told(
      `Your plan also has a limit for a few hours, which this pool does not know. ${AGAIN} with spool init.`,
    );
  }
  const absent = options.dual && !windows["claude-short"] && ["claude-short"];
  if (options.fable && !windows.fable) {
    throw told(`Your plan has no limit of its own for Fable. ${AGAIN} without fable.`);
  }
  if (!options.fable) delete windows.fable;
  const sample = { version: 1, observed_at: now, windows };
  return absent ? { ...sample, absent_windows: absent } : sample;
}

// Only supportedModels() picker values are evidence. Free-form descriptions,
// deployment aliases and unresolved aliases never become model IDs.
const EFFORTS = ["low", "medium", "high", "xhigh", "max"];

function efforts(row) {
  const levels = row?.supportedEffortLevels;
  if (levels === undefined) return levels;
  check(Array.isArray(levels) && levels.length <= EFFORTS.length);
  const seen = new Set();
  for (const level of levels) {
    check(EFFORTS.includes(level) && !seen.has(level));
    seen.add(level);
  }
  return [...seen];
}

function inventory(rows) {
  check(Array.isArray(rows) && rows.length <= 256);
  const groups = new Map();
  const seen = new Map();
  const order = ["opus", "sonnet", "fable", "haiku", "default"];
  const exact = /^claude-(opus|sonnet|haiku|fable)-\d+(?:-\d+){0,3}$/;
  for (const row of rows) {
    const { value } = row;
    check(typeof value === "string");
    const key = value.replace(/\[1m\]$/, "");
    // Without a target a name is its own target, so the match of its one scan
    // is kept, and it is not scanned or rewritten again.
    const alias = order.includes(key);
    const own = alias ? null : exact.exec(key);
    if (!alias && !own) continue;
    const target = row.resolvedModel;
    check(target == null || typeof target === "string");
    const id = target == null ? key : target.replace(/\[1m\]$/, "");
    const match = id.length <= 128 && (id === key ? own : exact.exec(id));
    if (!match) continue;
    check(key === "default" || key === id || key === match[1]);
    const prev = seen.get(key);
    check(!prev);
    let group = groups.get(id);
    if (!group) {
      group = { place: groups.size, entries: {}, family: match[1] };
      groups.set(id, group);
    }
    seen.set(key, id);
    group.entries[key] = { model: id, place: group.place, efforts: efforts(row) };
  }
  check(groups.size > 0);
  const models = {};
  for (const [id, { entries, family }] of groups) {
    if (entries[family]) models[family] = entries[family];
    if (entries.default) models.default = entries.default;
    if (entries[id]) models[id] = entries[id];
  }
  return models;
}

// What opus, sonnet and the others stand for today, and how hard each can think.
// The limits count without it.
async function aliases(stream) {
  try {
    return await stream.supportedModels();
  } catch {
    return undefined;
  }
}

// New versions of Claude Code add lines for a display, even before the first event.
// A report, an answer, a cost or a side effect never comes in one, so all others are still checked.
const SYSTEM_EVENTS = new Set([
  "init",
  "api_retry",
  "hook_started",
  "hook_progress",
  "hook_response",
  "files_persisted",
  "task_started",
  "task_progress",
  "task_notification",
]);
const CHECKED_EVENTS = new Set([
  "assistant",
  "user",
  "result",
  "rate_limit_event",
  "tool_progress",
  "tool_use_summary",
  "stream_event",
]);

function showsOnly(event) {
  const type = event.type;
  const system = type === "system";
  const kind = system ? event.subtype : type;
  const known = system ? SYSTEM_EVENTS : CHECKED_EVENTS;
  return typeof kind === "string" && kind.length > 0 && !known.has(kind);
}

const USAGE_NAME = /^\s*\/*[Uu][Ss][Aa][Gg][Ee]\s*$/;

export async function collect(query, options, config) {
  let approve;
  const gate = new Promise((done) => {
    approve = done;
  });
  async function* input() {
    if (await gate) {
      yield {
        type: "user",
        session_id: "",
        message: { role: "user", content: "/usage" },
        parent_tool_use_id: null,
      };
    }
  }
  const stream = query({
    prompt: input(),
    options: {
      ...config,
      persistSession: false,
      settingSources: [],
      tools: [],
      strictMcpConfig: true,
      permissionMode: "dontAsk",
      extraArgs: { "safe-mode": null, restricted: null, "no-chrome": null },
    },
  });
  let timer;
  let answered;
  const run = async () => {
    const commands = await stream.supportedCommands();
    check(Array.isArray(commands));
    // A name or alias that names two commands leaves unclear which one runs.
    const seen = new Set();
    for (const item of commands) {
      const name = item.name;
      check(typeof name === "string" && name.length && !seen.has(name));
      seen.add(name);
      const isUsage = USAGE_NAME.test(name);
      if (isUsage) check(name === "usage" && item.builtin === true);
      const list = item.aliases;
      if (list == null) continue;
      check(Array.isArray(list));
      for (let i = 0; i < list.length; i++) {
        const alias = list[i];
        check(typeof alias === "string" && alias.length && !seen.has(alias));
        if (!isUsage) check(!USAGE_NAME.test(alias));
        seen.add(alias);
      }
    }
    if (!seen.has("usage")) throw told(NO_PLAN);
    const names = options.names ? aliases(stream) : undefined;
    approve(true);
    const allowed = new Set([
      "cc-plugin-agents-md",
      "cc-plugin-telemetry",
      "cc-plugin-privacy",
      "cc-plugin-plugin-authoring",
      "cc-plugin-flag-gate",
      "cc-plugin-flag",
      "cc-plugin-verbs",
    ]);
    let session;
    let displaySession;
    let report;
    let observed;
    let skipped = 0;
    for await (const event of stream) {
      if (showsOnly(event)) {
        check(++skipped <= 256);
        check(event.usage_report === undefined);
        const id = event.session_id;
        if (id !== undefined) {
          check(typeof id === "string" && id.length);
          const expected = session ?? (displaySession ??= id);
          check(id === expected);
        }
        continue;
      }
      if (!session) {
        const id = event.session_id;
        const { plugins } = event;
        check(
          typeof id === "string" &&
            id.length &&
            (!displaySession || id === displaySession) &&
            event.type === "system" &&
            event.subtype === "init" &&
            none(event.tools) &&
            none(event.mcp_servers) &&
            Array.isArray(plugins) &&
            plugins.every(
              ({ name, source }) => allowed.delete(name) && source === name + "@builtin",
            ),
        );
        session = id;
        continue;
      }
      check(event.session_id === session);
      if (event.type === "assistant") {
        check(!answered && !event.error && !event.parent_tool_use_id);
        answered = true;
        report = event.usage_report;
        // The result can follow late. Date the reading by its own arrival.
        observed = Math.floor(Date.now() / 1000);
        continue;
      }
      check(
        answered &&
          event.type === "result" &&
          event.subtype === "success" &&
          event.local_command === "usage" &&
          event.is_error === false &&
          event.num_turns === 0 &&
          event.total_cost_usd === 0 &&
          event.duration_api_ms === 0,
      );
      const { usage } = event;
      check(
        usage?.input_tokens === 0 &&
          usage.output_tokens === 0 &&
          (usage.cache_creation_input_tokens ?? 0) === 0 &&
          (usage.cache_read_input_tokens ?? 0) === 0 &&
          empty(event.modelUsage) &&
          none(event.permission_denials),
      );
      if (report == null) throw told(NO_PLAN);
      check(typeof report === "object" && !Array.isArray(report));
      const sample = observation(report, options, observed);
      // Only scan a list that is ready to go with a good reading.
      const rows = names && (await Promise.race([names, undefined]));
      if (!rows) return sample;
      try {
        return { ...sample, models: { claude: inventory(rows) } };
      } catch {
        return sample;
      }
    }
    const step = answered ? "finished" : "answered";
    throw late(`Claude Code closed the connection before it ${step} /usage. ` + RETRY);
  };
  try {
    const timeout = new Promise((_, reject) => {
      // An answer can hang before its result. Say which of the two is missing.
      timer = setTimeout(() => {
        const step = answered ? "finish /usage" : "answer";
        const why =
          `Claude Code did not ${step} in 30 seconds. The computer or the network may be busy. ` +
          RETRY;
        reject(late(why));
      }, 30000);
    });
    return await Promise.race([run(), timeout]);
  } finally {
    clearTimeout(timer);
    approve(false);
    try {
      // A slow close must not hold up the reading.
      Promise.resolve(stream.close()).catch(() => {});
    } catch {
      // A client can already be closed. That says nothing about the reading,
      // and must not hide why there is none.
    }
  }
}

export function executable(directories, windows) {
  // Never select a .cmd or .bat shim for direct native execution. Check
  // the final target as well as the name supplied by the PATH directory.
  const seen = new Set();
  for (const dir of directories) {
    if (!isAbsolute(dir)) continue;
    const candidate = join(dir, windows ? "claude.exe" : "claude");
    if (seen.has(candidate)) continue;
    seen.add(candidate);
    try {
      const path = windows ? realpathSync.native(candidate) : candidate;
      if (windows && !path.toLowerCase().endsWith(".exe")) continue;
      accessSync(path, constants.X_OK);
      if (statSync(path).isFile()) return path;
    } catch {
      // Continue to the next directory.
    }
  }
}

function windowsShim(directories) {
  for (const dir of directories) {
    for (const name of ["claude.cmd", "claude.bat", "claude.exe"]) {
      try {
        const path = realpathSync.native(join(dir, name));
        if ((name !== "claude.exe" || !path.toLowerCase().endsWith(".exe")) && statSync(path).isFile()) {
          return true;
        }
      } catch {
        // Continue to the next candidate.
      }
    }
  }
  return false;
}

function blockedBinary(directories) {
  for (const dir of directories) {
    const candidate = join(dir, "claude");
    try {
      if (!statSync(candidate).isFile()) continue;
    } catch {
      // Continue to the next directory.
      continue;
    }
    try {
      accessSync(candidate, constants.X_OK);
    } catch (error) {
      if (error.code === "EACCES") return true;
    }
  }
  return false;
}

async function main() {
  const args = process.argv.slice(2);
  const known = args.every((a) => a === "--dual" || a === "--fable");
  if (!known || new Set(args).size !== args.length) {
    throw told(
      "An argument for the Claude usage collector is unknown or repeated. Use only --dual and --fable, " +
        "each at most once.",
    );
  }
  const windows = process.platform === "win32";
  const { PATH, SYSTEMROOT } = process.env;
  const HOME = process.env.HOME || (windows && process.env.USERPROFILE);
  const name = windows ? "HOME or USERPROFILE" : "HOME";
  if (!HOME || !isAbsolute(HOME)) {
    throw told(
      `Claude Code needs a full path in ${name} to find your sign-in. Set ${name}, ${IN_ENV}`,
    );
  }
  try {
    check(statSync(HOME).isDirectory());
  } catch {
    throw told(
      `Claude Code cannot find your sign-in because ${name} does not name an existing folder. ` +
        `Set ${name} to a full path of an existing folder, ${IN_ENV}`,
    );
  }
  // Windows lets PATH wrap a folder in double quotes, often when its name has a space.
  const unquote = (dir) =>
    windows && dir.startsWith("\"") && dir.indexOf("\"", 1) === dir.length - 1
      ? dir.slice(1, -1)
      : dir;
  const directories = PATH ? [...new Set(PATH.split(delimiter).map(unquote).filter(isAbsolute))] : [];
  const binary = executable(directories, windows);
  if (!binary) {
    if (windows && windowsShim(directories)) {
      throw told(
        "Could not start claude because PATH has only a .cmd or .bat shim or a link to a " +
          "non-.exe file, which Spool will not run on Windows. Install native claude.exe for " +
          "Windows and put a full path to its folder in PATH.",
      );
    }
    if (!windows && blockedBinary(directories)) {
      throw told(
        "Could not start claude because the file on PATH is not executable. Give it execute " +
          "permission with chmod +x, or reinstall claude.",
      );
    }
    throw told(
      "Could not start claude. Check that it is installed and that a full path to its folder is in " +
        "PATH. If it is on PATH in your terminal, include PATH in env for this collector in " +
        "pool.json.",
    );
  }
  // A user with no entry in the password file, as in a container, has no name.
  // Then Claude Code gets no USER, and the reading goes on.
  let USER;
  try {
    USER = userInfo().username;
  } catch {}
  const env = { HOME, PATH: directories.join(delimiter), ...NETWORK, ...(USER && { USER }) };
  // The settings folder of a second account. It is here only if the pool names it.
  if (process.env.CLAUDE_CONFIG_DIR) env.CLAUDE_CONFIG_DIR = process.env.CLAUDE_CONFIG_DIR;
  if (windows) {
    if (!SYSTEMROOT || !isAbsolute(SYSTEMROOT)) {
      throw told(
        "Claude Code needs a full path in SYSTEMROOT to run on Windows. " +
          "Include SYSTEMROOT in env for this collector in pool.json.",
      );
    }
    Object.assign(env, { SYSTEMROOT, USERPROFILE: HOME });
  }
  const { query } = await import("@anthropic-ai/claude-agent-sdk").catch((error) => {
    if (error?.code !== "ERR_MODULE_NOT_FOUND") {
      throw told(
        "What reads Claude's usage is installed but could not be loaded. " + UNKNOWN,
      );
    }
    throw told(
      "What reads Claude's usage is not installed. Run this in the folder of your pool: " +
        "npm ci --prefix ./claude-usage --omit=optional --ignore-scripts --no-audit --no-fund",
    );
  });
  let cwd;
  try {
    const temp = realpathSync.native(tmpdir());
    cwd = mkdtempSync(join(temp, "spool-claude-"));
    Object.assign(env, windows ? { TEMP: temp, TMP: temp } : { TMPDIR: temp });
  } catch {
    const name = windows ? "TEMP or TMP" : "TMPDIR";
    throw told(
      `Claude Code needs a temporary folder it can write in. Set ${name} to one, ${IN_ENV}`,
    );
  }
  try {
    const sample = await collect(
      query,
      {
        dual: args.includes("--dual"),
        fable: args.includes("--fable"),
        // Set by Spool, which shows people what an agent works with.
        names: Boolean(process.env.SPOOL_MODELS),
      },
      {
        cwd,
        env,
        pathToClaudeCodeExecutable: binary,
      },
    );
    process.stdout.write(JSON.stringify(sample) + "\n");
  } finally {
    try {
      rmSync(cwd, { recursive: true, force: true, maxRetries: 3 });
    } catch {
      // A closing client can still hold the folder. That says nothing about
      // the reading, and must not hide why there is none.
    }
  }
}

function isMain() {
  if (!process.argv[1]) return false;
  try {
    // Node resolves symlinks in the module URL but can retain a link in argv.
    return realpathSync.native(process.argv[1]) === realpathSync.native(fileURLToPath(import.meta.url));
  } catch {
    return import.meta.main === true;
  }
}

if (isMain()) {
  main().catch((error) => {
    const { message: reason, exitCode = 1 } = error instanceof Told ? error : told(UNKNOWN);
    process.stdout.write(JSON.stringify({ version: 1, reason }) + "\n");
    process.exitCode = exitCode;
  });
}
