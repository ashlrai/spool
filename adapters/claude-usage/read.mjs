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
const OWN_LIMIT =
  "If that does not help, set a limit of your own: " +
  "https://github.com/ashlrai/spool/blob/main/docs/usage.md#limits-of-your-own";
const UNKNOWN =
  "Claude Code did not answer as this version of Spool expects. Update both: run claude update, " +
  "and the install line on https://spoolsf.com again, then run spool usage --refresh. " +
  OWN_LIMIT;
// Signed out, too old, or signed in with something that shows no limits. Its
// answer is the same.
const NO_PLAN =
  "Claude Code names no limits of a plan. Sign in to your plan with claude auth login. Spool " +
  "passes it no token or key from your terminal. If you are signed in, run claude update. " +
  OWN_LIMIT;
// Plan mismatches tell the operator how to start over.
const RETRY =
  "Run spool usage --refresh again in a few minutes. Until then the last reading counts while it is fresh.";

function check(value) {
  if (!value) throw new Error("No reliable Claude usage observation");
}

const empty = (v) => v && typeof v === "object" && !Array.isArray(v) && !Object.keys(v).length;
const none = (v) => Array.isArray(v) && !v.length;

function remainingBps(percent) {
  check(Number.isFinite(percent) && percent >= 0 && percent <= 100);
  const bps = Math.round(percent * 100);
  if (bps / 100 === percent) return 10000 - bps;
  // The SDK supplies a Number. Use its shortest round-trip decimal and
  // floor only after exact subtraction, even for a tiny exponent like 1e-15.
  const [coefficient, exponent = "0"] = String(percent).split("e");
  const [whole, fraction = ""] = coefficient.split(".");
  const scale = 10n ** BigInt(fraction.length - Number(exponent));
  const used = BigInt(whole + fraction);
  return Number(((100n * scale - used) * 100n) / scale);
}

function reading(row, now) {
  const { percent, resets_at } = row;
  // A limit that nobody has used yet starts with the next message and has no
  // reset until then. Count this reading for its five minutes, or Spool could
  // never send that message.
  if (percent === 0 && resets_at === null) {
    return { remaining_bps: 10000, reset_at: now + 300 };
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

function refusePaid(extraEnabled) {
  if (extraEnabled === true) {
    throw told(
      "Paid extra usage is switched on, so a call could cost money. Switch it off for your " +
        "Claude account, then run spool usage --refresh.",
    );
  }
}

function checkSession(session) {
  check(
    session.total_cost_usd === 0 &&
      session.total_api_duration_ms === 0 &&
      session.total_lines_added === 0 &&
      session.total_lines_removed === 0 &&
      empty(session.model_usage),
  );
}

export function observation(report, options, now) {
  const { session, rate_limits: rates } = report;
  checkSession(session);
  if (rates === null) throw told(NO_PLAN);
  check(rates);
  const extra = rates.extra_usage;
  const extraEnabled = extra?.is_enabled;
  refusePaid(extraEnabled);
  check(extraEnabled === false && Object.hasOwn(rates, "extra_usage") && Object.hasOwn(extra, "is_enabled"));
  // Null while Claude Code cannot fetch them, as when it asked too often.
  const limits = rates.limits;
  if (limits === null) {
    throw late("Claude Code could not fetch your limits just now. " + RETRY);
  }
  check(Array.isArray(limits) && limits.length <= 32);
  const windows = new Map();
  for (const row of limits) {
    const { kind, scope } = row;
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
    } else if (
      kind === "weekly_scoped" &&
      typeof scope?.model?.display_name === "string" &&
      scope.surface == null
    ) {
      throw told(
        "Your plan has a weekly limit for a model that this version of Spool does not know. Run the " +
          "install line on https://spoolsf.com again, then run spool usage --refresh. " + OWN_LIMIT,
      );
    } else {
      // Refuse unknown limits.
      throw new Error("Unmapped usage window");
    }
    check(!windows.has(id));
    windows.set(id, reading(row, now));
  }
  check(windows.has("claude-week"));
  const why = [];
  const change = [];
  if (!options.dual && windows.has("claude-short")) {
    why.push("also has a limit for a few hours");
    change.push("with claude-cli-dual in place of claude-cli");
  } else if (options.dual && !windows.has("claude-short")) {
    why.push("has no limit for a few hours");
    change.push("with claude-cli in place of claude-cli-dual");
  }
  if (options.fable && !windows.has("fable")) {
    why.push("has no limit of its own for Fable");
    change.push("without fable");
  }
  if (why.length) {
    throw told(`Your plan ${why.join(" and ")}. Start over in a new folder ${change.join(" and ")}.`);
  }
  if (!options.fable) windows.delete("fable");
  return { version: 1, observed_at: now, windows: Object.fromEntries(windows) };
}

// Only supportedModels() picker values are evidence. Free-form descriptions,
// deployment aliases and unresolved aliases never become model IDs.
const EFFORTS = new Set(["low", "medium", "high", "xhigh", "max"]);

function efforts(row) {
  const levels = row?.supportedEffortLevels;
  if (levels === undefined) return levels;
  check(Array.isArray(levels) && levels.length <= EFFORTS.size);
  return Array.from(levels, (level) => {
    check(EFFORTS.has(level));
    return level;
  });
}

const MODEL_ALIASES = new Set(["opus", "sonnet", "fable", "haiku", "default"]);
const EXACT_MODEL = /^claude-(opus|sonnet|haiku|fable)-\d+(?:-\d+){0,3}$/;
const stripContext = (name) => (name.endsWith("[1m]") ? name.slice(0, -4) : name);

function inventory(rows) {
  check(Array.isArray(rows) && rows.length <= 256);
  const groups = new Map();
  const seen = new Map();
  const matches = Object.create(null);
  const stripped = Object.create(null);
  const strip = (name) => (stripped[name] ??= stripContext(name));
  for (const row of rows) {
    const { value } = row;
    check(typeof value === "string");
    const key = strip(value);
    const alias = MODEL_ALIASES.has(key);
    const keyMatch = alias ? null : (matches[key] ??= (EXACT_MODEL.exec(key) || false));
    if (!alias && !keyMatch) continue;
    const resolved = row.resolvedModel;
    check(resolved == null || typeof resolved === "string");
    const id = resolved == null ? key : strip(resolved);
    const prev = seen.get(key);
    if (prev === id) continue;
    const match = id.length <= 128 && (id === key ? keyMatch : (matches[id] ??= (EXACT_MODEL.exec(id) || false)));
    if (!match) continue;
    check(key === "default" || key === id || key === match[1]);
    check(!prev);
    let group = groups.get(id);
    if (!group) {
      // The names of a model in their fixed order: its family, the default, its full id.
      group = { place: groups.size, entries: [null, null, null] };
      groups.set(id, group);
    }
    seen.set(key, id);
    const slot = key === "default" ? 1 : key === id ? 2 : 0;
    group.entries[slot] = [key, { model: id, place: group.place, efforts: efforts(row) }];
  }
  check(groups.size > 0);
  // Object.fromEntries never runs an inherited setter.
  return Object.fromEntries([...groups.values()].flatMap(({ entries }) => entries.filter(Boolean)));
}

// What opus, sonnet and the others stand for today, and how hard each can think.
// The limits count without it.
async function aliases(stream, isClosed) {
  try {
    const rows = await stream.supportedModels();
    return isClosed() ? undefined : inventory(rows);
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

const REPORT_FIELDS = [
  "usage_report", "message", "result", "total_cost_usd", "duration_api_ms", "usage", "modelUsage",
  "permission_denials", "is_error", "tool_name", "tool_use_id", "task_id",
  "total_lines_added", "total_lines_removed", "total_api_duration_ms", "model_usage",
];

function showsOnly(type, name) {
  const known = type === "system" ? SYSTEM_EVENTS : CHECKED_EVENTS;
  return typeof name === "string" && name.length > 0 && !known.has(name);
}

const USAGE_NAME = /^\s*\/*[Uu][Ss][Aa][Gg][Ee]\s*$/;

export async function collect(query, options, config) {
  let approve;
  const gate = new Promise((done) => {
    approve = done;
  });
  async function* input() {
    if ((await gate) && !closed) {
      sent = true;
      yield {
        type: "user",
        session_id: "",
        message: { role: "user", content: "/usage" },
        parent_tool_use_id: null,
      };
    }
  }
  let stream;
  try {
    stream = query({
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
  } catch (error) {
    if (error?.code === "EAGAIN" || error?.code === "ENOMEM") {
      throw late("The system could not start another process for Claude Code just now. " + RETRY);
    }
    if (error?.code === "ETXTBSY") {
      throw late("The file for Claude Code is busy just now, such as while it updates. " + RETRY);
    }
    if (error?.code === "EMFILE" || error?.code === "ENFILE") {
      throw late("The system has too many open files to start Claude Code just now. " + RETRY);
    }
    // The system can refuse the file at once, before there is a stream.
    throw told(
      "Could not start claude. Its file may be incomplete or made for another kind of computer. " +
        "Install Claude Code again, then run spool usage --refresh.",
    );
  }
  let timer;
  let answered;
  let sent;
  let listed;
  let closed = false;
  const run = async () => {
    let commands;
    try {
      commands = await stream.supportedCommands();
    } catch {
      // A version too old for the flags above ends here every time.
      throw late(
        "Claude Code could not list its commands, so Spool never sent /usage. " + RETRY +
          " If this repeats, run claude update.",
      );
    }
    if (closed) return;
    listed = true;
    check(Array.isArray(commands) && commands.length <= 256);
    let usage;
    const checked = new Set();
    const matchesUsage = (value) => {
      check(typeof value === "string");
      if (checked.has(value)) return false;
      if (USAGE_NAME.test(value)) return true;
      checked.add(value);
      return false;
    };
    for (const item of commands) {
      check(Object.hasOwn(item, "name"));
      const name = item.name;
      const list = item.aliases;
      check(list === undefined || (Array.isArray(list) && list.length <= 256));
      if (matchesUsage(name)) {
        check(!usage && name === "usage" && Object.hasOwn(item, "builtin") && item.builtin === true);
        usage = true;
      }
      for (const alias of list ?? []) check(!matchesUsage(alias));
    }
    if (!usage) {
      throw told("Claude Code did not list its built-in /usage command. Run claude update, then run spool usage --refresh.");
    }
    const names = options.names ? aliases(stream, () => closed) : undefined;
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
    let sample;
    let skipped = 0;
    let complete = false;
    const missed = () => (!sent ? "Spool sent" : answered ? "it finished" : "it answered");
    const events = (async function* () {
      try {
        yield* stream;
      } catch {
        if (complete) return;
        throw late(
          `Claude Code lost the connection before ${missed()} /usage. ` + RETRY,
        );
      }
    })();
    // Leaving the loop asks the stream to end, but never waits for it. That can
    // hang, and must not hold back a good reading or make a refusal look late.
    const source = {
      [Symbol.asyncIterator]: () => ({
        next: () => events.next(),
        return: async () => {
          events.return().catch(() => {});
          return {};
        },
      }),
    };
    for await (const event of source) {
      if (closed) return;
      const type = event.type;
      const name = type === "system" ? event.subtype : type;
      if (showsOnly(type, name)) {
        const eventSession = event.session_id;
        if (eventSession != null) {
          check(typeof eventSession === "string" && eventSession.length);
          if (session || displaySession) check(eventSession === (session || displaySession));
          else displaySession = eventSession;
        }
        for (const field of REPORT_FIELDS) check(!Object.hasOwn(event, field));
        // Null says that no tool call is behind it.
        check(!event.parent_tool_use_id);
        check(++skipped <= 256);
        continue;
      }
      if (!session) {
        const eventSession = event.session_id;
        const plugins = event.plugins;
        check(
          typeof eventSession === "string" &&
            eventSession.length &&
            type === "system" &&
            name === "init" &&
            none(event.tools) &&
            none(event.mcp_servers) &&
            Array.isArray(plugins) &&
            plugins.length <= allowed.size &&
            Array.from(plugins).every((p) => {
              const name = p.name;
              return allowed.delete(name) && p.source === name + "@builtin";
            }),
        );
        if (displaySession) check(eventSession === displaySession);
        session = eventSession;
        continue;
      }
      check(event.session_id === session);
      if (type === "assistant") {
        check(sent && !answered && !event.error && !event.parent_tool_use_id);
        answered = true;
        report = event.usage_report;
        if (report != null) check(typeof report === "object" && !Array.isArray(report));
        // The result can follow late. Date the reading by its own arrival.
        observed = Math.floor(Date.now() / 1000);
        // No result can make this safe. Without one, it would only look late.
        refusePaid(report?.rate_limits?.extra_usage?.is_enabled);
        const activity = report?.session;
        if (activity != null) checkSession(activity);
        // Nor can it repair limits that do not fit. Missing ones wait for it, as it can show a cost.
        if (report?.rate_limits?.limits) sample = observation(report, options, observed);
        continue;
      }
      check(
        answered &&
          type === "result" &&
          event.subtype === "success" &&
          event.local_command === "usage" &&
          event.is_error === false &&
          event.num_turns === 0 &&
          event.total_cost_usd === 0 &&
          event.duration_api_ms === 0,
      );
      const tokens = event.usage;
      const { cache_creation_input_tokens = 0, cache_read_input_tokens = 0 } = tokens;
      check(
        tokens?.input_tokens === 0 &&
          tokens?.output_tokens === 0 &&
          cache_creation_input_tokens === 0 &&
          cache_read_input_tokens === 0 &&
          empty(event.modelUsage) &&
          none(event.permission_denials),
      );
      if (report == null) throw told(NO_PLAN);
      sample ??= observation(report, options, observed);
      const models = names && (await Promise.race([names, undefined]));
      complete = true;
      return models ? { ...sample, models: { claude: models } } : sample;
    }
    throw late(`Claude Code closed the connection before ${missed()} /usage. ` + RETRY);
  };
  try {
    const timeout = new Promise((_, reject) => {
      timer = setTimeout(() => {
        const what = answered ? "finish /usage" : "answer";
        let why =
          `Claude Code did not ${what} in 30 seconds. The computer or the network may be busy. ` + RETRY;
        if (!sent) {
          why = listed
            ? "Spool did not send /usage in 30 seconds. " + RETRY
            : "Claude Code did not list its commands in 30 seconds, so Spool never sent /usage. " + RETRY;
        }
        reject(late(why));
      }, 30000);
    });
    return await Promise.race([run(), timeout]);
  } catch (error) {
    check(error instanceof Told);
    throw error;
  } finally {
    closed = true;
    clearTimeout(timer);
    approve(false);
    try {
      Promise.resolve(stream.close()).catch(() => {});
    } catch {
      // A client can already be closed. That says nothing about the reading,
      // and must not hide why there is none.
    }
  }
}

export function executable(directories, windows, found = {}) {
  // Never select a .cmd or .bat shim for direct native execution. Check
  // the final target as well as the name supplied by the PATH directory.
  const seen = new Set();
  const checked = new Set();
  for (const dir of directories) {
    if (!isAbsolute(dir) || checked.has(dir)) continue;
    checked.add(dir);
    const candidate = join(dir, windows ? "claude.exe" : "claude");
    if (seen.has(candidate)) continue;
    seen.add(candidate);
    try {
      const path = windows ? realpathSync.native(candidate) : candidate;
      if (windows && !path.toLowerCase().endsWith(".exe")) {
        // A claude.exe that links to another kind of file is a shim too.
        found.shim ||= statSync(path).isFile();
        continue;
      }
      accessSync(path, constants.X_OK);
      if (statSync(path).isFile()) return path;
    } catch (error) {
      // Only a candidate that exists can later explain why it did not run.
      if (error.code !== "ENOENT" && error.code !== "ENOTDIR") (found.refused ??= []).push(candidate);
      // Continue to the next directory.
    }
  }
}

// Undefined for a path that is missing or cannot be looked at.
function stats(path) {
  try {
    return statSync(path);
  } catch {
    return undefined;
  }
}

function windowsShim(directories) {
  const seen = new Set();
  for (const dir of directories) {
    for (const name of ["claude.cmd", "claude.bat"]) {
      const candidate = join(dir, name);
      if (seen.has(candidate)) continue;
      seen.add(candidate);
      try {
        const path = realpathSync.native(candidate);
        if (statSync(path).isFile()) return true;
      } catch {
        // Continue to the next candidate.
      }
    }
  }
  return false;
}

async function main() {
  const args = process.argv.slice(2);
  if (!args.every((a) => a === "--dual" || a === "--fable") || new Set(args).size !== args.length) {
    throw told(
      "An argument for the Claude usage collector is unknown or repeated. Use only --dual and --fable, " +
        "each at most once.",
    );
  }
  const windows = process.platform === "win32";
  const { PATH, SYSTEMROOT } = process.env;
  const homes = [process.env.HOME, windows && process.env.USERPROFILE].filter((dir) => dir && isAbsolute(dir));
  const name = windows ? "HOME or USERPROFILE" : "HOME";
  if (!homes.length) {
    throw told(
      `Claude Code needs a full path in ${name} to find your sign-in. Set ${name}, ` +
        "and include it in env for this collector in pool.json.",
    );
  }
  const HOME = homes.find((dir) => stats(dir)?.isDirectory());
  if (!HOME) {
    throw told(
      `Claude Code cannot find your sign-in because ${name} does not name an existing folder. ` +
        `Set ${name} to a full path of an existing folder, ` +
        "and include it in env for this collector in pool.json.",
    );
  }
  const directories = PATH ? [...new Set(PATH.split(delimiter).filter(isAbsolute))] : [];
  const found = {};
  const binary = executable(directories, windows, found);
  if (!binary) {
    if (windows && (found.shim || windowsShim(directories))) {
      throw told(
        "Could not start claude because PATH only has a shim, not a native claude.exe. " +
          "Install the native Windows Claude Code, put the folder with claude.exe on PATH, " +
          "and include PATH in env for this collector in pool.json.",
      );
    }
    if (!windows && found.refused?.some((candidate) => stats(candidate)?.isFile())) {
      throw told(
        "Could not start claude because your user may not run its file on PATH. Run chmod +x on that " +
          "file or install Claude Code again, then run spool usage --refresh.",
      );
    }
    throw told(
      "Could not start claude. Check that it is installed and that a full path to its folder is in " +
        "PATH. If it is on PATH in your terminal, include PATH in env for this collector in " +
        "pool.json.",
    );
  }
  let username = (windows && process.env.USERNAME) || process.env.USER;
  try {
    username = userInfo().username || username;
  } catch {
    // A user that the computer does not know leaves only what the operator passed.
  }
  if (!username) {
    const name = windows ? "USER or USERNAME" : "USER";
    throw told(
      `Claude Code needs the name of your user in ${name}, and this computer does not know it. ` +
        `Set ${name}, and include it in env for this collector in pool.json.`,
    );
  }
  const env = { __proto__: null, HOME, PATH: directories.join(delimiter), USER: username };
  if (windows) {
    if (!SYSTEMROOT || !isAbsolute(SYSTEMROOT)) {
      throw told(
        "Claude Code needs a full path in SYSTEMROOT to run on Windows. " +
          "Include SYSTEMROOT in env for this collector in pool.json.",
      );
    }
    Object.assign(env, { SYSTEMROOT, USERPROFILE: HOME, USERNAME: username });
  }
  const sdk = await import("@anthropic-ai/claude-agent-sdk").catch((error) => {
    if (error?.code === "EMFILE" || error?.code === "ENFILE") {
      throw late(
        "The system has too many open files to load what reads Claude's usage just now. " + RETRY,
      );
    }
  });
  if (typeof sdk?.query !== "function") {
    throw told(
      "What reads Claude's usage is not installed. Run this in the folder of your pool: " +
        "npm ci --prefix ./claude-usage --omit=optional --ignore-scripts --no-audit --no-fund",
    );
  }
  const { query } = sdk;
  let cwd;
  try {
    cwd = mkdtempSync(join(realpathSync.native(tmpdir()), "spool-claude-"));
    Object.assign(env, windows ? { TEMP: cwd, TMP: cwd } : { TMPDIR: cwd });
  } catch (error) {
    // A full disk or quota says nothing about the last reading, and another folder may not help.
    if (error.code === "ENOSPC" || error.code === "EDQUOT") {
      throw late("The disk with the temporary folder for Claude Code is full. Free some space on it. " + RETRY);
    }
    const name = windows ? "TEMP or TMP" : "TMPDIR";
    throw told(
      `Claude Code needs a temporary folder it can write in. Set ${name} to one, ` +
        "and include it in env for this collector in pool.json.",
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
  }).finally(() => {
    // A client that did not close can keep this process alive until Spool stops it and
    // loses the answer. Leave once the answer is written.
    process.stdout.write("", () => process.exit());
  });
}
