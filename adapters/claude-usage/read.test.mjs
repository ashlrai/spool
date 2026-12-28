import test from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs, {
  copyFileSync, mkdirSync, mkdtempSync, realpathSync, rmSync, symlinkSync, writeFileSync,
} from "node:fs";
import { syncBuiltinESMExports } from "node:module";
import { tmpdir } from "node:os";
import path, { delimiter, join, sep } from "node:path";
import { collect, executable, observation } from "./read.mjs";

const reset = "2099-04-13T09:00:00+00:00";
const week = {
  kind: "weekly_all",
  group: "weekly",
  percent: 60.019,
  resets_at: reset,
  scope: null,
};
const short = { kind: "session", percent: 100, resets_at: reset };
const scoped = {
  kind: "weekly_scoped",
  percent: 10,
  resets_at: reset,
  scope: { model: { display_name: "Fable" }, surface: null },
};
function report(limits = [week, scoped]) {
  return {
    session: {
      total_cost_usd: 0,
      total_api_duration_ms: 0,
      total_lines_added: 0,
      total_lines_removed: 0,
      model_usage: {},
    },
    rate_limits: { limits, extra_usage: { is_enabled: false } },
  };
}
const events = () => [
  { type: "system", subtype: "init", session_id: "s", tools: [], mcp_servers: [], plugins: [] },
  { type: "assistant", session_id: "s", usage_report: report() },
  {
    type: "result",
    session_id: "s",
    subtype: "success",
    local_command: "usage",
    is_error: false,
    num_turns: 0,
    total_cost_usd: 0,
    duration_api_ms: 0,
    usage: { input_tokens: 0, output_tokens: 0 },
    modelUsage: {},
    permission_denials: [],
    result: "PRIVATE",
  },
];
const builtin = { name: "usage", builtin: true, aliases: [] };

test("resolve symlinked kits, including mixed argument failures, with a local SDK fixture", (t) => {
  const root = mkdtempSync(join(tmpdir(), "spool fixture "));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const kit = join(root, "kit");
  const link = join(root, "accounts");
  const sdk = join(kit, "node_modules", "@anthropic-ai", "claude-agent-sdk");
  mkdirSync(sdk, { recursive: true });
  copyFileSync(new URL("./read.mjs", import.meta.url), join(kit, "read.mjs"));
  symlinkSync(kit, link, process.platform === "win32" ? "junction" : "dir");
  writeFileSync(join(sdk, "package.json"), JSON.stringify({ type: "module", main: "read.mjs" }));
  writeFileSync(join(sdk, "read.mjs"), `
    export function query({prompt, options}) {
      if (options.persistSession || options.tools.length) throw new Error();
      return {
        async supportedCommands() { return ${JSON.stringify([builtin])} },
        async *[Symbol.asyncIterator]() { await prompt.next(); yield* ${JSON.stringify(events())} },
        close() {},
      };
    }
  `);
  const win = process.platform === "win32";
  const env = { PATH: root, HOME: root, TMPDIR: root, TEMP: root };
  if (win) Object.assign(env, { USERPROFILE: root, SYSTEMROOT: process.env.SYSTEMROOT });
  writeFileSync(join(root, win ? "claude.exe" : "claude"), "", { mode: 0o700 });
  const run = (...flags) => spawnSync(process.execPath, [join(link, "read.mjs"), ...flags], {
    cwd: root, env, timeout: 5000, encoding: "utf8",
  });
  const sample = run("--fable");
  assert.equal(sample.status, 0, sample.stderr);
  assert.equal(JSON.parse(sample.stdout).windows.fable.remaining_bps, 9000);
  for (const invalid of [run("--fable", "--fable"), run("--usage")]) {
    assert.equal(invalid.status, 1);
    assert.deepEqual(JSON.parse(invalid.stdout), {
      version: 1,
      reason:
        "An argument for the Claude usage collector is unknown or repeated. Use only --dual and --fable, " +
        "each at most once.",
    });
  }
  // A temporary folder that is still in use does not spoil a good reading.
  writeFileSync(join(sdk, "read.mjs"), `
    import fs from "node:fs";
    import { syncBuiltinESMExports } from "node:module";
    fs.rmSync = () => { throw Object.assign(new Error("busy"), { code: "EBUSY" }) };
    syncBuiltinESMExports();
  `, { flag: "a" });
  const busy = run("--fable");
  assert.equal(busy.status, 0, busy.stderr);
  assert.deepEqual(JSON.parse(busy.stdout).windows, JSON.parse(sample.stdout).windows);
  // A temporary folder that cannot be made says what to fix, not that Claude changed.
  const missing = join(root, "missing");
  const noTemp = spawnSync(process.execPath, [join(link, "read.mjs"), "--fable"], {
    cwd: root,
    env: { ...env, TMPDIR: missing, TEMP: missing },
    timeout: 5000,
    encoding: "utf8",
  });
  assert.equal(noTemp.status, 1, noTemp.stderr);
  assert.match(
    JSON.parse(noTemp.stdout).reason,
    /^Claude Code needs a temporary folder it can write in\./,
  );
  // An error from the SDK is not late by its own word, and its text stays private.
  writeFileSync(join(sdk, "read.mjs"), `
    export function query() {
      return {
        async supportedCommands() { throw Object.assign(new Error("PRIVATE"), { exitCode: 75 }) },
        close() {},
      };
    }
  `);
  const foreign = run("--fable");
  assert.equal(foreign.status, 75, foreign.stderr);
  assert.match(JSON.parse(foreign.stdout).reason, /^Claude Code could not list its commands, so Spool never sent \/usage\. Run spool usage --refresh/);
  assert.ok(!(foreign.stdout + foreign.stderr).includes("PRIVATE"));
});

test("without Claude Code or the package it says what to install", (t) => {
  const root = mkdtempSync(join(tmpdir(), "spool-bare-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  copyFileSync(new URL("./read.mjs", import.meta.url), join(root, "read.mjs"));
  const win = process.platform === "win32";
  const env = { PATH: root, HOME: root, TMPDIR: root, TEMP: root };
  if (win) Object.assign(env, { USERPROFILE: root, SYSTEMROOT: process.env.SYSTEMROOT });
  const why = () => {
    const end = spawnSync(process.execPath, [join(root, "read.mjs")], {
      cwd: root, env, timeout: 5000, encoding: "utf8",
    });
    assert.equal(end.status, 1);
    return JSON.parse(end.stdout);
  };
  assert.deepEqual(why(), {
    version: 1,
    reason:
      "Could not start claude. Check that it is installed and that a full path to its folder is in " +
      "PATH. If it is on PATH in your terminal, include PATH in env for this collector in " +
      "pool.json.",
  });
  writeFileSync(join(root, win ? "claude.exe" : "claude"), "", { mode: 0o700 });
  assert.match(why().reason, /in the folder of your pool: npm ci --prefix \.\/claude-usage /);
  const sdk = join(root, "node_modules", "@anthropic-ai", "claude-agent-sdk");
  mkdirSync(sdk, { recursive: true });
  writeFileSync(join(sdk, "package.json"), JSON.stringify({ type: "module", main: "read.mjs" }));
  writeFileSync(join(sdk, "read.mjs"), "export {}");
  assert.match(why().reason, /in the folder of your pool: npm ci --prefix \.\/claude-usage /);
});

test("too many open files while loading the reader are late, not a missing package", (t) => {
  const root = mkdtempSync(join(tmpdir(), "spool-open-files-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const sdk = join(root, "node_modules", "@anthropic-ai", "claude-agent-sdk");
  mkdirSync(sdk, { recursive: true });
  copyFileSync(new URL("./read.mjs", import.meta.url), join(root, "read.mjs"));
  writeFileSync(join(sdk, "package.json"), JSON.stringify({ type: "module", main: "read.mjs" }));
  const win = process.platform === "win32";
  writeFileSync(join(root, win ? "claude.exe" : "claude"), "", { mode: 0o700 });
  const env = { PATH: root, HOME: root, TMPDIR: root, TEMP: root, USER: "someone" };
  if (win) Object.assign(env, { USERPROFILE: root, SYSTEMROOT: process.env.SYSTEMROOT });
  for (const code of ["EMFILE", "ENFILE"]) {
    writeFileSync(
      join(sdk, "read.mjs"),
      `throw Object.assign(new Error("PRIVATE"), { code: "${code}" })`,
    );
    const end = spawnSync(process.execPath, [join(root, "read.mjs")], {
      cwd: root, env, timeout: 5000, encoding: "utf8",
    });
    assert.equal(end.status, 75, end.stdout + end.stderr);
    assert.match(
      JSON.parse(end.stdout).reason,
      /^The system has too many open files to load what reads Claude's usage just now\. Run spool usage --refresh/,
    );
    assert.ok(!(end.stdout + end.stderr).includes("PRIVATE"));
  }
});

test("a PATH without full folders says how to repair the collector", (t) => {
  const root = mkdtempSync(join(tmpdir(), "spool-path-help-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  copyFileSync(new URL("./read.mjs", import.meta.url), join(root, "read.mjs"));
  const win = process.platform === "win32";
  const env = { PATH: "relative", HOME: root, TMPDIR: root, TEMP: root };
  if (win) Object.assign(env, { USERPROFILE: root, SYSTEMROOT: process.env.SYSTEMROOT });
  const end = spawnSync(process.execPath, [join(root, "read.mjs")], {
    cwd: root, env, timeout: 5000, encoding: "utf8",
  });
  assert.equal(end.status, 1, end.stderr);
  assert.deepEqual(JSON.parse(end.stdout), {
    version: 1,
    reason:
      "Could not start claude. Check that it is installed and that a full path to its folder is in " +
      "PATH. If it is on PATH in your terminal, include PATH in env for this collector in " +
      "pool.json.",
  });
});

test("a claude file that may not be run says how to repair it", {
  skip: process.platform === "win32",
}, (t) => {
  const root = mkdtempSync(join(tmpdir(), "spool-denied-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  copyFileSync(new URL("./read.mjs", import.meta.url), join(root, "read.mjs"));
  writeFileSync(join(root, "claude"), "", { mode: 0o600 });
  const end = spawnSync(process.execPath, [join(root, "read.mjs")], {
    cwd: root,
    env: { PATH: root, HOME: root, TMPDIR: root },
    timeout: 5000,
    encoding: "utf8",
  });
  assert.equal(end.status, 1, end.stderr);
  assert.deepEqual(JSON.parse(end.stdout), {
    version: 1,
    reason:
      "Could not start claude because your user may not run its file on PATH. Run chmod +x on that " +
      "file or install Claude Code again, then run spool usage --refresh.",
  });
});

test("look again only at a claude file that was refused, not at every PATH folder", {
  skip: process.platform === "win32",
}, (t) => {
  const root = mkdtempSync(join(tmpdir(), "spool-refused-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  copyFileSync(new URL("./read.mjs", import.meta.url), join(root, "read.mjs"));
  writeFileSync(join(root, "claude"), "", { mode: 0o600 });
  const preload = `
    import fs from 'node:fs';
    import { syncBuiltinESMExports } from 'node:module';
    const original = fs.statSync;
    let calls = 0;
    fs.statSync = (...args) => {
      if (String(args[0]).endsWith('/claude')) calls++;
      return original(...args);
    };
    syncBuiltinESMExports();
    process.on('exit', () => process.stderr.write(String(calls)));
  `;
  const missing = Array.from({ length: 100 }, (_, i) => join(root, `missing-${i}`));
  const end = spawnSync(process.execPath, ["--import", `data:text/javascript,${encodeURIComponent(preload)}`, join(root, "read.mjs")], {
    cwd: root,
    env: { PATH: [...missing, root].join(delimiter), HOME: root, TMPDIR: root },
    timeout: 5000,
    encoding: "utf8",
  });
  assert.equal(end.status, 1, end.stderr);
  assert.match(JSON.parse(end.stdout).reason, /your user may not run its file on PATH/);
  assert.equal(end.stderr, "1");
});

test("never look again below a PATH entry that is not a folder", {
  skip: process.platform === "win32",
}, (t) => {
  const root = mkdtempSync(join(tmpdir(), "spool-no-folder-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  copyFileSync(new URL("./read.mjs", import.meta.url), join(root, "read.mjs"));
  writeFileSync(join(root, "file"), "");
  const preload = `
    import fs from 'node:fs';
    import { syncBuiltinESMExports } from 'node:module';
    const original = fs.statSync;
    let calls = 0;
    fs.statSync = (...args) => {
      if (String(args[0]).endsWith('/claude')) calls++;
      return original(...args);
    };
    syncBuiltinESMExports();
    process.on('exit', () => process.stderr.write(String(calls)));
  `;
  const entries = Array.from({ length: 100 }, (_, i) => join(root, "file", String(i)));
  const end = spawnSync(process.execPath, ["--import", `data:text/javascript,${encodeURIComponent(preload)}`, join(root, "read.mjs")], {
    cwd: root,
    env: { PATH: entries.join(delimiter), HOME: root, TMPDIR: root },
    timeout: 5000,
    encoding: "utf8",
  });
  assert.equal(end.status, 1, end.stderr);
  assert.match(JSON.parse(end.stdout).reason, /Check that it is installed/);
  assert.equal(end.stderr, "0");
});

test("a computer that cannot name its user says so instead of blaming Claude Code", (t) => {
  const root = mkdtempSync(join(tmpdir(), "spool-user-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  copyFileSync(new URL("./read.mjs", import.meta.url), join(root, "read.mjs"));
  const win = process.platform === "win32";
  writeFileSync(join(root, win ? "claude.exe" : "claude"), "", { mode: 0o700 });
  const env = { PATH: root, HOME: root, TMPDIR: root, TEMP: root };
  if (win) Object.assign(env, { USERPROFILE: root, SYSTEMROOT: process.env.SYSTEMROOT });
  const noUser =
    "data:text/javascript,import os from'node:os';" +
    "import{syncBuiltinESMExports}from'node:module';" +
    "os.userInfo=()=>{throw new Error('no user')};syncBuiltinESMExports()";
  const run = (extra, lookup = noUser) =>
    spawnSync(process.execPath, ["--import", lookup, join(root, "read.mjs")], {
      cwd: root, env: { ...env, ...extra }, timeout: 5000, encoding: "utf8",
    });
  const end = run({});
  assert.equal(end.status, 1, end.stderr);
  const reason = JSON.parse(end.stdout).reason;
  assert.match(reason, /USER/);
  assert.ok(!reason.includes("did not answer as"));
  // With USER passed in, the collector goes on to what is really missing.
  const withUser = run({ USER: "someone" });
  assert.match(JSON.parse(withUser.stdout).reason, /npm ci --prefix/);
  const emptyUser = noUser.replace("throw new Error('no user')", "return {username:''}");
  const fallback = run({ USER: "someone" }, emptyUser);
  assert.match(JSON.parse(fallback.stdout).reason, /npm ci --prefix/);
});

test("a Windows user name in USERNAME is enough when the computer cannot look it up", (t) => {
  const root = mkdtempSync(join(tmpdir(), "spool-windows-user-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  copyFileSync(new URL("./read.mjs", import.meta.url), join(root, "read.mjs"));
  writeFileSync(join(root, "claude.exe"), "", { mode: 0o700 });
  const preload =
    "import os from'node:os';" +
    "import{syncBuiltinESMExports}from'node:module';" +
    "Object.defineProperty(process,'platform',{value:'win32'});" +
    "os.userInfo=()=>{throw new Error('no user')};syncBuiltinESMExports()";
  const end = spawnSync(process.execPath, ["--import", `data:text/javascript,${encodeURIComponent(preload)}`, join(root, "read.mjs")], {
    cwd: root,
    env: {
      PATH: root,
      HOME: root,
      USERPROFILE: root,
      TMPDIR: root,
      TEMP: root,
      SYSTEMROOT: root,
      USERNAME: "someone",
    },
    timeout: 5000,
    encoding: "utf8",
  });
  assert.equal(end.status, 1, end.stderr);
  assert.match(JSON.parse(end.stdout).reason, /npm ci --prefix/);
});

test("pass USERNAME to Claude Code and name it when missing on Windows", (t) => {
  const root = mkdtempSync(join(tmpdir(), "spool-win-username-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const sdk = join(root, "node_modules", "@anthropic-ai", "claude-agent-sdk");
  mkdirSync(sdk, { recursive: true });
  copyFileSync(new URL("./read.mjs", import.meta.url), join(root, "read.mjs"));
  writeFileSync(join(root, "claude.exe"), "", { mode: 0o700 });
  writeFileSync(join(sdk, "package.json"), JSON.stringify({ type: "module", main: "read.mjs" }));
  writeFileSync(join(sdk, "read.mjs"), `
    export function query({prompt, options}) {
      if (options.env.USERNAME !== "someone" || options.env.USER !== "someone") {
        throw new Error("missing username");
      }
      return {
        async supportedCommands() { return ${JSON.stringify([builtin])} },
        async *[Symbol.asyncIterator]() { await prompt.next(); yield* ${JSON.stringify(events())} },
        close() {},
      };
    }
  `);
  const preload =
    "import os from'node:os';" +
    "import{syncBuiltinESMExports}from'node:module';" +
    "Object.defineProperty(process,'platform',{value:'win32'});" +
    "os.userInfo=()=>{throw new Error('no user')};syncBuiltinESMExports()";
  const base = {
    PATH: root,
    HOME: root,
    USERPROFILE: root,
    TMPDIR: root,
    TEMP: root,
    TMP: root,
    SYSTEMROOT: process.platform === "win32" ? process.env.SYSTEMROOT : root,
  };
  const run = (extra) => spawnSync(
    process.execPath,
    ["--import", `data:text/javascript,${encodeURIComponent(preload)}`, join(root, "read.mjs")],
    { cwd: root, env: { ...base, ...extra }, timeout: 5000, encoding: "utf8" },
  );
  const missing = run({});
  assert.equal(missing.status, 1, missing.stderr);
  assert.match(JSON.parse(missing.stdout).reason, /USER or USERNAME.*Set USER or USERNAME/);
  const ok = run({ USERNAME: "someone" });
  assert.equal(ok.status, 0, ok.stdout + ok.stderr);
  assert.equal(JSON.parse(ok.stdout).windows["claude-week"].remaining_bps, 3998);
  const preferred = run({ USER: "wrong", USERNAME: "someone" });
  assert.equal(preferred.status, 0, preferred.stdout + preferred.stderr);
});

test("without a full HOME or PATH it says what is missing instead of blaming Claude Code", (t) => {
  const root = mkdtempSync(join(tmpdir(), "spool-env-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  copyFileSync(new URL("./read.mjs", import.meta.url), join(root, "read.mjs"));
  const win = process.platform === "win32";
  const base = { PATH: root, HOME: root, TMPDIR: root, TEMP: root };
  if (win) Object.assign(base, { USERPROFILE: root, SYSTEMROOT: process.env.SYSTEMROOT });
  const why = (patch) => {
    const env = { ...base, ...patch };
    for (const [k, v] of Object.entries(env)) {
      if (v === undefined) delete env[k];
    }
    const end = spawnSync(process.execPath, [join(root, "read.mjs")], {
      cwd: root, env, timeout: 5000, encoding: "utf8",
    });
    assert.equal(end.status, 1, end.stderr);
    return JSON.parse(end.stdout);
  };
  for (const patch of [
    { HOME: undefined, USERPROFILE: undefined },
    { HOME: "relative", USERPROFILE: undefined },
  ]) {
    const out = why(patch);
    assert.equal(out.version, 1);
    assert.match(out.reason, /full path in HOME/);
    assert.match(out.reason, /pool\.json/);
    assert.ok(!out.reason.includes("relative"));
  }

  const fileHome = join(root, "file-home");
  writeFileSync(fileHome, "");
  for (const home of [join(root, "missing-home"), fileHome]) {
    const out = why({ HOME: home, USERPROFILE: undefined });
    assert.equal(out.version, 1);
    assert.match(out.reason, /does not name an existing folder/);
    assert.match(out.reason, /pool\.json/);
    assert.ok(!out.reason.includes(root));
  }
  for (const patch of [{ PATH: undefined }, { PATH: "" }]) {
    assert.deepEqual(why(patch), {
      version: 1,
      reason:
        "Could not start claude. Check that it is installed and that a full path to its folder is in " +
        "PATH. If it is on PATH in your terminal, include PATH in env for this collector in " +
        "pool.json.",
    });
  }

  writeFileSync(join(root, "claude.exe"), "", { mode: 0o700 });
  const asWindows = "data:text/javascript,Object.defineProperty(process,'platform',{value:'win32'})";
  const end = spawnSync(process.execPath, ["--import", asWindows, join(root, "read.mjs")], {
    cwd: root, env: { ...base, SYSTEMROOT: "relative" }, timeout: 5000, encoding: "utf8",
  });
  assert.equal(end.status, 1, end.stderr);
  assert.match(JSON.parse(end.stdout).reason, /full path in SYSTEMROOT.*pool\.json/);
});

test("a full USERPROFILE is enough on Windows when HOME is not a full path", (t) => {
  const root = mkdtempSync(join(tmpdir(), "spool-profile-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  copyFileSync(new URL("./read.mjs", import.meta.url), join(root, "read.mjs"));
  writeFileSync(join(root, "claude.exe"), "", { mode: 0o700 });
  const asWindows = "data:text/javascript,Object.defineProperty(process,'platform',{value:'win32'})";
  const env = {
    PATH: root,
    HOME: "relative",
    USERPROFILE: root,
    TMPDIR: root,
    TEMP: root,
    SYSTEMROOT: process.env.SYSTEMROOT || root,
    USERNAME: "someone",
  };
  const end = spawnSync(process.execPath, ["--import", asWindows, join(root, "read.mjs")], {
    cwd: root, env, timeout: 5000, encoding: "utf8",
  });
  assert.equal(end.status, 1, end.stderr);
  // The collector goes on to what is really missing.
  assert.match(JSON.parse(end.stdout).reason, /npm ci --prefix/);
});

test("an existing USERPROFILE is enough on Windows when HOME names no folder", (t) => {
  const root = mkdtempSync(join(tmpdir(), "spool-stale-home-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  copyFileSync(new URL("./read.mjs", import.meta.url), join(root, "read.mjs"));
  writeFileSync(join(root, "claude.exe"), "", { mode: 0o700 });
  const fileHome = join(root, "file-home");
  writeFileSync(fileHome, "");
  const asWindows = "data:text/javascript,Object.defineProperty(process,'platform',{value:'win32'})";
  for (const home of [join(root, "missing-home"), fileHome]) {
    const env = {
      PATH: root,
      HOME: home,
      USERPROFILE: root,
      TMPDIR: root,
      TEMP: root,
      SYSTEMROOT: process.env.SYSTEMROOT || root,
      USERNAME: "someone",
    };
    const end = spawnSync(process.execPath, ["--import", asWindows, join(root, "read.mjs")], {
      cwd: root, env, timeout: 5000, encoding: "utf8",
    });
    assert.equal(end.status, 1, end.stderr);
    // The collector goes on to what is really missing.
    assert.match(JSON.parse(end.stdout).reason, /npm ci --prefix/);
  }
});

test("pass the private temporary folder to Claude Code in its environment", (t) => {
  const root = mkdtempSync(join(tmpdir(), "spool-tmp-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const scratch = join(root, "scratch");
  const sdk = join(root, "node_modules", "@anthropic-ai", "claude-agent-sdk");
  mkdirSync(scratch);
  mkdirSync(sdk, { recursive: true });
  copyFileSync(new URL("./read.mjs", import.meta.url), join(root, "read.mjs"));
  writeFileSync(join(sdk, "package.json"), JSON.stringify({ type: "module", main: "read.mjs" }));
  writeFileSync(join(sdk, "read.mjs"), `
    import { dirname } from "node:path";
    export function query({prompt, options}) {
      const want = ${JSON.stringify(realpathSync.native(scratch))};
      const got = process.platform === "win32"
        ? options.env.TEMP === options.cwd && options.env.TMP === options.cwd
        : options.env.TMPDIR === options.cwd;
      if (!got || dirname(options.cwd) !== want) throw new Error("missing temp");
      return {
        async supportedCommands() { return ${JSON.stringify([builtin])} },
        async *[Symbol.asyncIterator]() { await prompt.next(); yield* ${JSON.stringify(events())} },
        close() {},
      };
    }
  `);
  const win = process.platform === "win32";
  writeFileSync(join(root, win ? "claude.exe" : "claude"), "", { mode: 0o700 });
  for (const dir of [scratch, "scratch"]) {
    const env = { PATH: root, HOME: root, TMPDIR: dir, TEMP: dir, TMP: dir };
    if (win) Object.assign(env, { USERPROFILE: root, SYSTEMROOT: process.env.SYSTEMROOT });
    const end = spawnSync(process.execPath, [join(root, "read.mjs")], {
      cwd: root, env, timeout: 5000, encoding: "utf8",
    });
    assert.equal(end.status, 0, end.stdout + end.stderr);
    assert.equal(JSON.parse(end.stdout).windows["claude-week"].remaining_bps, 3998);
  }
});

for (const code of ["ENOSPC", "EDQUOT"]) test(`a full disk is late and says to free some space: ${code}`, (t) => {
  const root = mkdtempSync(join(tmpdir(), "spool-full-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const sdk = join(root, "node_modules", "@anthropic-ai", "claude-agent-sdk");
  mkdirSync(sdk, { recursive: true });
  copyFileSync(new URL("./read.mjs", import.meta.url), join(root, "read.mjs"));
  writeFileSync(join(sdk, "package.json"), JSON.stringify({ type: "module", main: "read.mjs" }));
  writeFileSync(join(sdk, "read.mjs"), "export function query() {}");
  const win = process.platform === "win32";
  writeFileSync(join(root, win ? "claude.exe" : "claude"), "", { mode: 0o700 });
  const env = { PATH: root, HOME: root, TMPDIR: root, TEMP: root, USER: "someone" };
  if (win) Object.assign(env, { USERPROFILE: root, SYSTEMROOT: process.env.SYSTEMROOT });
  const preload =
    "import fs from'node:fs';" +
    "import{syncBuiltinESMExports}from'node:module';" +
    `fs.mkdtempSync=()=>{throw Object.assign(new Error('PRIVATE'),{code:'${code}'})};` +
    "syncBuiltinESMExports()";
  const end = spawnSync(
    process.execPath,
    ["--import", `data:text/javascript,${encodeURIComponent(preload)}`, join(root, "read.mjs")],
    { cwd: root, env, timeout: 5000, encoding: "utf8" },
  );
  assert.equal(end.status, 75, end.stdout + end.stderr);
  assert.match(
    JSON.parse(end.stdout).reason,
    /^The disk with the temporary folder for Claude Code is full\. Free some space on it\. Run spool usage --refresh/,
  );
  assert.ok(!(end.stdout + end.stderr).includes("PRIVATE"));
});

test("drop relative and empty PATH entries before passing PATH to Claude Code", (t) => {
  const root = mkdtempSync(join(tmpdir(), "spool-path-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const extra = join(root, "extra");
  const sdk = join(root, "node_modules", "@anthropic-ai", "claude-agent-sdk");
  mkdirSync(extra);
  mkdirSync(sdk, { recursive: true });
  copyFileSync(new URL("./read.mjs", import.meta.url), join(root, "read.mjs"));
  writeFileSync(join(sdk, "package.json"), JSON.stringify({ type: "module", main: "read.mjs" }));
  const want = [root, extra].join(delimiter);
  writeFileSync(join(sdk, "read.mjs"), `
    export function query({prompt, options}) {
      if (options.env.PATH !== ${JSON.stringify(want)}) throw new Error("unsafe path");
      Object.prototype.ANTHROPIC_API_KEY = "PRIVATE";
      try {
        for (const key in options.env) {
          if (key === "ANTHROPIC_API_KEY") throw new Error("inherited key");
        }
      } finally {
        delete Object.prototype.ANTHROPIC_API_KEY;
      }
      return {
        async supportedCommands() { return ${JSON.stringify([builtin])} },
        async *[Symbol.asyncIterator]() { await prompt.next(); yield* ${JSON.stringify(events())} },
        close() {},
      };
    }
  `);
  const win = process.platform === "win32";
  writeFileSync(join(root, win ? "claude.exe" : "claude"), "", { mode: 0o700 });
  const env = {
    PATH: ["", ".", "..", "relative", root, "", extra, "."].join(delimiter),
    HOME: root,
    TMPDIR: root,
    TEMP: root,
    TMP: root,
  };
  if (win) Object.assign(env, { USERPROFILE: root, SYSTEMROOT: process.env.SYSTEMROOT });
  const end = spawnSync(process.execPath, [join(root, "read.mjs")], {
    cwd: root, env, timeout: 5000, encoding: "utf8",
  });
  assert.equal(end.status, 0, end.stdout + end.stderr);
  assert.equal(JSON.parse(end.stdout).windows["claude-week"].remaining_bps, 3998);
});

test("Windows lookup skips cmd, bat, directories and links to non-exe files", (t) => {
  const root = mkdtempSync(join(tmpdir(), "spool-bin-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const programs = join(root, "programs");
  mkdirSync(programs);
  for (const name of ["claude.cmd", "claude.bat", "claude"]) {
    writeFileSync(join(root, name), "", { mode: 0o700 });
  }
  assert.equal(executable([root], true), undefined);
  const shim = join(root, "claude.exe");
  if (process.platform !== "win32") symlinkSync(join(root, "claude.cmd"), shim);
  else mkdirSync(shim);
  assert.equal(executable([root], true), undefined);
  const native = join(programs, "claude.exe");
  writeFileSync(native, "", { mode: 0o700 });
  assert.equal(executable([root, programs], true), realpathSync.native(native));
});

test("a Windows shim on PATH says that a native claude.exe is needed", (t) => {
  const root = mkdtempSync(join(tmpdir(), "spool-shim-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  copyFileSync(new URL("./read.mjs", import.meta.url), join(root, "read.mjs"));
  const asWindows = "data:text/javascript,Object.defineProperty(process,'platform',{value:'win32'})";
  const run = (dir) => {
    const env = {
      PATH: dir,
      HOME: root,
      USERPROFILE: root,
      TMPDIR: root,
      TEMP: root,
      SYSTEMROOT: root,
    };
    const end = spawnSync(process.execPath, ["--import", asWindows, join(root, "read.mjs")], {
      cwd: root, env, timeout: 5000, encoding: "utf8",
    });
    assert.equal(end.status, 1, end.stderr);
    return JSON.parse(end.stdout);
  };
  for (const name of ["claude.cmd", "claude.bat"]) {
    const dir = join(root, name.replace(".", "-"));
    mkdirSync(dir);
    writeFileSync(join(dir, name), "", { mode: 0o700 });
    const out = run(dir);
    assert.equal(out.version, 1);
    assert.match(out.reason, /shim, not a native claude\.exe/);
    assert.match(out.reason, /pool\.json/);
    assert.ok(!out.reason.includes(root));
  }
  if (process.platform !== "win32") {
    const linked = join(root, "linked");
    mkdirSync(linked);
    const target = join(root, "claude-target");
    writeFileSync(target, "", { mode: 0o700 });
    symlinkSync(target, join(linked, "claude.exe"));
    const out = run(linked);
    assert.equal(out.version, 1);
    assert.match(out.reason, /shim, not a native claude\.exe/);
  }
  const folder = join(root, "folder");
  mkdirSync(join(folder, "claude.cmd"), { recursive: true });
  assert.match(run(folder).reason, /Check that it is installed/);
});

test("probe each Windows shim candidate only once", (t) => {
  const root = mkdtempSync(join(tmpdir(), "spool-shim-dedup-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  copyFileSync(new URL("./read.mjs", import.meta.url), join(root, "read.mjs"));
  const preload = `
    import fs from 'node:fs';
    import { syncBuiltinESMExports } from 'node:module';
    Object.defineProperty(process, 'platform', { value: 'win32' });
    const original = fs.realpathSync.native;
    let calls = 0;
    fs.realpathSync.native = (...args) => {
      if (/claude\\.(cmd|bat|exe)$/.test(args[0])) calls++;
      return original(...args);
    };
    syncBuiltinESMExports();
    process.on('exit', () => process.stderr.write(String(calls)));
  `;
  const env = {
    PATH: [root, root + sep, root, root + sep].join(delimiter),
    HOME: root,
    USERPROFILE: root,
    SYSTEMROOT: root,
  };
  const end = spawnSync(process.execPath, ["--import", `data:text/javascript,${encodeURIComponent(preload)}`, join(root, "read.mjs")], {
    cwd: root, env, timeout: 5000, encoding: "utf8",
  });
  assert.equal(end.status, 1);
  assert.match(JSON.parse(end.stdout).reason, /Could not start claude/);
  assert.equal(end.stderr, "3");
});

test("a client that stays alive does not keep the collector running", (t) => {
  const root = mkdtempSync(join(tmpdir(), "spool-alive-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const sdk = join(root, "node_modules", "@anthropic-ai", "claude-agent-sdk");
  mkdirSync(sdk, { recursive: true });
  copyFileSync(new URL("./read.mjs", import.meta.url), join(root, "read.mjs"));
  writeFileSync(join(sdk, "package.json"), JSON.stringify({ type: "module", main: "read.mjs" }));
  const win = process.platform === "win32";
  writeFileSync(join(root, win ? "claude.exe" : "claude"), "", { mode: 0o700 });
  const env = { PATH: root, HOME: root, TMPDIR: root, TEMP: root };
  if (win) Object.assign(env, { USERPROFILE: root, SYSTEMROOT: process.env.SYSTEMROOT });
  for (const [commands, status] of [[[builtin], 0], [[], 1]]) {
    writeFileSync(join(sdk, "read.mjs"), `
      export function query({prompt}) {
        setInterval(() => {}, 1000);
        return {
          async supportedCommands() { return ${JSON.stringify(commands)} },
          async *[Symbol.asyncIterator]() { await prompt.next(); yield* ${JSON.stringify(events())} },
          close() { throw new Error("still running") },
        };
      }
    `);
    const end = spawnSync(process.execPath, [join(root, "read.mjs")], {
      cwd: root, env, timeout: 5000, encoding: "utf8",
    });
    assert.equal(end.status, status, end.stdout + end.stderr);
    assert.equal(JSON.parse(end.stdout).version, 1);
  }
});

test("join a repeated PATH folder only once", (t) => {
  const root = mkdtempSync(join(tmpdir(), "spool-join-dedup-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const original = path.join;
  let joins = 0;
  path.join = (...args) => {
    if (args[0] === root && args[1] === "claude") joins++;
    return original(...args);
  };
  syncBuiltinESMExports();
  try {
    assert.equal(executable(Array(100).fill(root), false), undefined);
    assert.equal(joins, 1);
  } finally {
    path.join = original;
    syncBuiltinESMExports();
  }
});

test("probe and pass each repeated PATH directory only once", (t) => {
  const root = mkdtempSync(join(tmpdir(), "spool-dedup-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const empty = join(root, "empty");
  const bin = join(root, "bin");
  mkdirSync(empty);
  mkdirSync(bin);
  const posixBin = join(bin, "claude");
  const winBin = join(bin, "claude.exe");
  writeFileSync(posixBin, "", { mode: 0o700 });
  writeFileSync(winBin, "", { mode: 0o700 });
  const repeated = [...Array(50).fill(empty), ...Array(50).fill(empty + sep), bin];
  const origAccess = fs.accessSync;
  const origRealpath = fs.realpathSync;
  let accessCalls = 0;
  let realpathCalls = 0;
  fs.accessSync = (...args) => {
    accessCalls++;
    return origAccess(...args);
  };
  fs.realpathSync = Object.assign((...args) => origRealpath(...args), origRealpath, {
    native: (...args) => {
      realpathCalls++;
      return origRealpath.native(...args);
    },
  });
  syncBuiltinESMExports();
  try {
    assert.equal(executable(repeated, false), posixBin);
    assert.equal(accessCalls, 2);
    accessCalls = 0;
    assert.equal(executable(repeated, true), origRealpath.native(winBin));
    assert.equal(realpathCalls, 2);
    assert.equal(accessCalls, 1);
  } finally {
    fs.accessSync = origAccess;
    fs.realpathSync = origRealpath;
    syncBuiltinESMExports();
  }
  const sdk = join(root, "node_modules", "@anthropic-ai", "claude-agent-sdk");
  mkdirSync(sdk, { recursive: true });
  copyFileSync(new URL("./read.mjs", import.meta.url), join(root, "read.mjs"));
  writeFileSync(join(sdk, "package.json"), JSON.stringify({ type: "module", main: "read.mjs" }));
  const want = [empty, bin].join(delimiter);
  writeFileSync(join(sdk, "read.mjs"), `
    export function query({prompt, options}) {
      if (options.env.PATH !== ${JSON.stringify(want)}) throw new Error("duplicate path");
      return {
        async supportedCommands() { return ${JSON.stringify([builtin])} },
        async *[Symbol.asyncIterator]() { await prompt.next(); yield* ${JSON.stringify(events())} },
        close() {},
      };
    }
  `);
  const win = process.platform === "win32";
  const env = {
    PATH: [...Array(50).fill(empty), ...Array(50).fill(bin)].join(delimiter),
    HOME: root,
    TMPDIR: root,
    TEMP: root,
    TMP: root,
  };
  if (win) Object.assign(env, { USERPROFILE: root, SYSTEMROOT: process.env.SYSTEMROOT });
  const end = spawnSync(process.execPath, [join(root, "read.mjs")], {
    cwd: root, env, timeout: 5000, encoding: "utf8",
  });
  assert.equal(end.status, 0, end.stdout + end.stderr);
  assert.equal(JSON.parse(end.stdout).windows["claude-week"].remaining_bps, 3998);
});

function mock(commands, data, state, models) {
  return ({ prompt, options }) => {
    assert.deepEqual(options.tools, []);
    assert.equal(options.persistSession, false);
    assert.equal(options.strictMcpConfig, true);
    const first = prompt.next();
    first.then((r) => {
      if (!r.done) state.sent = r.value.message.content;
    });
    return {
      async supportedModels() {
        state.models = true;
        return models;
      },
      async supportedCommands() {
        return commands;
      },
      async *[Symbol.asyncIterator]() {
        await first;
        yield* data;
      },
      close() {
        state.closed = true;
      },
    };
  };
}

test("send only the negotiated built-in command and retain just mapped limits", async () => {
  const state = {};
  const sample = await collect(mock([builtin], events(), state), { fable: true }, {});
  assert.deepEqual(state, { sent: "/usage", closed: true });
  assert.equal(sample.windows["claude-week"].remaining_bps, 3998);
  assert.equal(sample.windows.fable.remaining_bps, 9000);
  assert.equal(sample.windows.fable.reset_at, Date.parse(reset) / 1000);
  assert.ok(!JSON.stringify(sample).includes("PRIVATE"));
});

test("a temporary process limit says to retry starting Claude Code", async () => {
  const query = () => {
    throw Object.assign(new Error("spawn PRIVATE"), { code: "EAGAIN" });
  };
  const end = await collect(query, {}, {}).catch((e) => e);
  assert.equal(end.exitCode, 75);
  assert.equal(
    end.message,
    "The system could not start another process for Claude Code just now. Run " +
      "spool usage --refresh again in a few minutes. Until then the last reading counts while it is fresh.",
  );
});

test("too little memory to start Claude Code is late, not a broken install", async () => {
  const query = () => {
    throw Object.assign(new Error("spawn PRIVATE"), { code: "ENOMEM" });
  };
  const end = await collect(query, {}, {}).catch((e) => e);
  assert.equal(end.exitCode, 75);
  assert.equal(
    end.message,
    "The system could not start another process for Claude Code just now. Run " +
      "spool usage --refresh again in a few minutes. Until then the last reading counts while it is fresh.",
  );
});

test("too many open files makes starting Claude Code late", async () => {
  for (const code of ["EMFILE", "ENFILE"]) {
    const query = () => {
      throw Object.assign(new Error("spawn PRIVATE"), { code });
    };
    const end = await collect(query, {}, {}).catch((e) => e);
    assert.equal(end.exitCode, 75);
    assert.equal(
      end.message,
      "The system has too many open files to start Claude Code just now. Run " +
        "spool usage --refresh again in a few minutes. Until then the last reading counts while it is fresh.",
    );
  }
});

test("a busy Claude binary during an update is late, not a broken install", async () => {
  const query = () => {
    throw Object.assign(new Error("spawn PRIVATE"), { code: "ETXTBSY" });
  };
  const end = await collect(query, {}, {}).catch((e) => e);
  assert.equal(end.exitCode, 75);
  assert.equal(
    end.message,
    "The file for Claude Code is busy just now, such as while it updates. Run " +
      "spool usage --refresh again in a few minutes. Until then the last reading counts while it is fresh.",
  );
});

test("a claude that cannot start says to install it again", async () => {
  const query = () => {
    throw Object.assign(new Error("spawn PRIVATE"), { code: "ENOEXEC" });
  };
  const end = await collect(query, {}, {}).catch((e) => e);
  assert.deepEqual([end.constructor.name, end.exitCode], ["Told", undefined]);
  assert.equal(
    end.message,
    "Could not start claude. Its file may be incomplete or made for another kind of computer. " +
      "Install Claude Code again, then run spool usage --refresh.",
  );
});

test("a claude that keeps failing to list its commands says to update it", async () => {
  const state = {};
  const query = () => ({
    async supportedCommands() { throw new Error("PRIVATE unknown option"); },
    close() { state.closed = true; },
  });
  const end = await collect(query, {}, {}).catch((e) => e);
  assert.equal(end.exitCode, 75);
  assert.equal(
    end.message,
    "Claude Code could not list its commands, so Spool never sent /usage. Run " +
      "spool usage --refresh again in a few minutes. Until then the last reading counts while it is fresh. " +
      "If this repeats, run claude update.",
  );
  assert.deepEqual(state, { closed: true });
});

test("reject a usage report if the command was never sent", async () => {
  const state = {};
  const query = () => ({
    async supportedCommands() { return [builtin]; },
    async *[Symbol.asyncIterator]() { yield* events(); },
    close() { state.closed = true; },
  });
  await assert.rejects(collect(query, {}, {}), (err) => err.constructor === Error);
  assert.deepEqual(state, { closed: true });
});

test("what the aliases stand for comes along when Spool asks, and never costs the limits", async () => {
  const rows = [
    { value: "default", resolvedModel: "claude-opus-5-6[1m]" },
    {
      value: "opus",
      resolvedModel: "claude-opus-5-6",
      description: "PRIVATE",
      supportedEffortLevels: ["low", "max"],
    },
    { value: "claude-haiku-5-5" },
    { value: "haiku" },
    { value: "opusplan", resolvedModel: "claude-opus-6-0" },
    { value: "PRIVATE", resolvedModel: "claude-sonnet-9-8" },
  ];
  const options = { fable: true, names: true };
  const sample = await collect(mock([builtin], events(), {}, rows), options, {});
  // What JSON leaves out was not told.
  assert.deepEqual(JSON.parse(JSON.stringify(sample.models)), {
    claude: {
      opus: { model: "claude-opus-5-6", place: 0, efforts: ["low", "max"] },
      default: { model: "claude-opus-5-6", place: 0 },
      "claude-haiku-5-5": { model: "claude-haiku-5-5", place: 1 },
    },
  });
  const opus = { value: "opus", resolvedModel: "claude-opus-5-6" };
  for (const broken of [
    undefined,
    [],
    [{ value: 1 }],
    Array(257).fill(opus),
    [{ value: "default" }],
    [{ value: "opus", resolvedModel: "claude-opus-latest" }],
    [{ value: "sonnet", resolvedModel: "claude-fable-5-2" }],
    [{ value: "claude-haiku-5-5", resolvedModel: "claude-opus-5-6" }],
    [opus, { value: "opus", resolvedModel: "claude-opus-5-7" }],
    [{ ...opus, supportedEffortLevels: ["--print"] }],
    [{ value: "claude-opus-5-6\nPRIVATE" }],
  ]) {
    const plain = await collect(mock([builtin], events(), {}, broken), options, {});
    assert.equal(plain.windows.fable.remaining_bps, 9000);
    assert.ok(!("models" in plain));
  }
});

test("a model that offers xhigh effort keeps the model list", async () => {
  const levels = ["low", "medium", "high", "xhigh", "max"];
  const rows = [{ value: "opus", resolvedModel: "claude-opus-5-6", supportedEffortLevels: levels }];
  const sample = await collect(mock([builtin], events(), {}, rows), { names: true }, {});
  assert.deepEqual(sample.models?.claude.opus.efforts, levels);
});

test("copy effort levels without a second scan", async () => {
  const levels = ["low", "high", "max"];
  const rows = Array.from({ length: 256 }, (_, i) => ({
    value: `claude-sonnet-${i}`,
    supportedEffortLevels: levels,
  }));
  const original = Array.prototype.every;
  let scanned = 0;
  Array.prototype.every = function (...args) {
    scanned += this.length;
    return original.apply(this, args);
  };
  let sample;
  try {
    sample = await collect(mock([builtin], events(), {}, rows), { names: true }, {});
  } finally {
    Array.prototype.every = original;
  }
  assert.deepEqual(sample.models.claude["claude-sonnet-255"].efforts, levels);
  assert.equal(scanned, 0);
});

test("a slow model inventory never holds back the reading", async () => {
  const rows = [{ value: "opus", resolvedModel: "claude-opus-5-6" }];
  const query = (spec) => {
    const stream = mock([builtin], events(), {}, rows)(spec);
    stream.supportedModels = () =>
      new Promise((done) => setTimeout(() => done(rows), 20));
    return stream;
  };
  const sample = await collect(query, { names: true }, {});
  assert.equal(sample.windows["claude-week"].remaining_bps, 3998);
  assert.ok(!("models" in sample));
});

test("do not scan a model list that arrives after the reading", async () => {
  let reply;
  let reads = 0;
  const query = (spec) => {
    const stream = mock([builtin], events(), {})(spec);
    stream.supportedModels = () => new Promise((done) => { reply = done; });
    return stream;
  };
  const sample = await collect(query, { names: true }, {});
  assert.ok(!("models" in sample));
  reply(Array.from({ length: 256 }, () => ({
    get value() { reads++; return "opus"; },
    resolvedModel: "claude-opus-5-6",
  })));
  await new Promise((done) => setImmediate(done));
  assert.equal(reads, 0);
});

test("a full model id stays in the list beside an alias that resolves to it", async () => {
  const rows = [
    { value: "opus", resolvedModel: "claude-opus-5-6" },
    { value: "claude-opus-5-6" },
  ];
  const sample = await collect(mock([builtin], events(), {}, rows), { names: true }, {});
  assert.deepEqual(JSON.parse(JSON.stringify(sample.models)), {
    claude: {
      opus: { model: "claude-opus-5-6", place: 0 },
      "claude-opus-5-6": { model: "claude-opus-5-6", place: 0 },
    },
  });
});

test("keep the names of each model together in their fixed order", async () => {
  const rows = [
    { value: "claude-opus-5-6" },
    { value: "claude-sonnet-5-5" },
    { value: "default", resolvedModel: "claude-opus-5-6" },
    { value: "opus", resolvedModel: "claude-opus-5-6" },
    { value: "sonnet", resolvedModel: "claude-sonnet-5-5" },
  ];
  const sample = await collect(mock([builtin], events(), {}, rows), { names: true }, {});
  assert.deepEqual(Object.keys(sample.models.claude), [
    "opus",
    "default",
    "claude-opus-5-6",
    "sonnet",
    "claude-sonnet-5-5",
  ]);
  assert.equal(sample.models.claude.sonnet.place, 1);
});

test("a full model list is read in one pass instead of rescanning for every model", async () => {
  let reads = 0;
  const rows = Array.from({ length: 256 }, (_, i) => {
    if (i === 0) {
      return {
        get value() {
          reads++;
          return "opus";
        },
        resolvedModel: "claude-opus-1",
        supportedEffortLevels: ["low"],
      };
    }
    if (i === 1) {
      return {
        get value() {
          reads++;
          return "opus";
        },
        resolvedModel: "claude-opus-1",
        supportedEffortLevels: ["max"],
      };
    }
    const id = `claude-sonnet-${i}`;
    return {
      get value() {
        reads++;
        return id;
      },
      supportedEffortLevels: ["low", "high"],
    };
  });
  const sample = await collect(mock([builtin], events(), {}, rows), { names: true }, {});
  assert.equal(reads, rows.length);
  assert.equal(Object.keys(sample.models.claude).length, 255);
  assert.deepEqual(sample.models.claude.opus, {
    model: "claude-opus-1",
    place: 0,
    efforts: ["low"],
  });
  assert.deepEqual(sample.models.claude["claude-sonnet-255"], {
    model: "claude-sonnet-255",
    place: 254,
    efforts: ["low", "high"],
  });
});

test("keep inherited aliases out of the model list", async () => {
  const rows = [{ value: "claude-sonnet-5-5" }];
  const original = Object.getOwnPropertyDescriptor(Object.prototype, "default");
  Object.defineProperty(Object.prototype, "default", {
    configurable: true,
    writable: true,
    value: { model: "PRIVATE" },
  });
  let sample;
  try {
    sample = await collect(mock([builtin], events(), {}, rows), { names: true }, {});
  } finally {
    if (original) Object.defineProperty(Object.prototype, "default", original);
    else delete Object.prototype.default;
  }
  assert.deepEqual(Object.keys(sample.models.claude), ["claude-sonnet-5-5"]);
  assert.ok(!JSON.stringify(sample).includes("PRIVATE"));
});

test("an inherited setter cannot intercept a model name", async () => {
  const rows = [
    { value: "default", resolvedModel: "claude-opus-5-6" },
    { value: "opus", resolvedModel: "claude-opus-5-6" },
  ];
  const original = Object.getOwnPropertyDescriptor(Object.prototype, "opus");
  let calls = 0;
  Object.defineProperty(Object.prototype, "opus", {
    configurable: true,
    set() { calls++; },
  });
  let sample;
  try {
    sample = await collect(mock([builtin], events(), {}, rows), { names: true }, {});
  } finally {
    if (original) Object.defineProperty(Object.prototype, "opus", original);
    else delete Object.prototype.opus;
  }
  assert.deepEqual(Object.keys(sample.models.claude), ["opus", "default"]);
  assert.equal(sample.models.claude.opus.model, "claude-opus-5-6");
  assert.equal(calls, 0);
});

test("skip names that cannot belong to a model group", async () => {
  const rows = Array.from({ length: 256 }, (_, i) => ({ value: `claude-sonnet-${i}` }));
  const original = Object.getOwnPropertyDescriptor(Object.prototype, "opus");
  let reads = 0;
  Object.defineProperty(Object.prototype, "opus", {
    configurable: true,
    get() {
      reads++;
      return undefined;
    },
  });
  let sample;
  try {
    sample = await collect(mock([builtin], events(), {}, rows), { names: true }, {});
  } finally {
    if (original) Object.defineProperty(Object.prototype, "opus", original);
    else delete Object.prototype.opus;
  }
  assert.equal(Object.keys(sample.models.claude).length, rows.length);
  assert.equal(reads, 0);
});

test("build the model list without rescanning every name for every model", async () => {
  const rows = Array.from({ length: 256 }, (_, i) => ({ value: `claude-sonnet-${i}` }));
  const original = Map.prototype.get;
  let gets = 0;
  Map.prototype.get = function (key) {
    gets++;
    return original.call(this, key);
  };
  let sample;
  try {
    sample = await collect(mock([builtin], events(), {}, rows), { names: true }, {});
  } finally {
    Map.prototype.get = original;
  }
  assert.equal(Object.keys(sample.models.claude).length, rows.length);
  assert.equal(gets, rows.length * 2);
});

test("1M suffixes and skipped rows still match and check effort levels", async () => {
  const rows = [
    { value: "opus[1m]", resolvedModel: "claude-opus-5-6[1m]", supportedEffortLevels: ["low", "max"] },
    { value: "claude-sonnet-5-5[1m]", supportedEffortLevels: ["low", "high"] },
    { value: "haiku", resolvedModel: "claude-haiku-latest", supportedEffortLevels: ["low"] },
    { value: "haiku", resolvedModel: "claude-haiku-5-5", supportedEffortLevels: ["medium", "high"] },
  ];
  const sample = await collect(mock([builtin], events(), {}, rows), { names: true }, {});
  assert.deepEqual(sample.models, {
    claude: {
      opus: { model: "claude-opus-5-6", place: 0, efforts: ["low", "max"] },
      "claude-sonnet-5-5": { model: "claude-sonnet-5-5", place: 1, efforts: ["low", "high"] },
      haiku: { model: "claude-haiku-5-5", place: 2, efforts: ["medium", "high"] },
    },
  });
  const broken = [
    { value: "opus[1m]", resolvedModel: "claude-opus-5-6[1m]", supportedEffortLevels: ["--print"] },
  ];
  const plain = await collect(mock([builtin], events(), {}, broken), { names: true }, {});
  assert.equal(plain.windows["claude-week"].remaining_bps, 3998);
  assert.ok(!("models" in plain));
});

test("a late result does not make the usage report look newer", async (t) => {
  let clock = 1893456000000;
  t.mock.method(Date, "now", () => clock);
  const [init, usage, result] = events();
  function* data() {
    yield init;
    yield usage;
    clock += 10000;
    yield result;
  }
  const sample = await collect(mock([builtin], data(), {}), {}, {});
  assert.equal(sample.observed_at, 1893456000);
});

test("read the plugin list of an init event only once", async () => {
  const data = events();
  let reads = 0;
  Object.defineProperty(data[0], "plugins", {
    configurable: true,
    enumerable: true,
    get() {
      reads++;
      return [];
    },
  });
  const sample = await collect(mock([builtin], data, {}), {}, {});
  assert.equal(sample.windows["claude-week"].remaining_bps, 3998);
  assert.equal(reads, 1);
});

test("2.1.354 adds two built-ins, both still require an exact builtin source", async () => {
  const data = events();
  for (const name of ["cc-plugin-flag-gate", "cc-plugin-flag"]) {
    data[0].plugins.push({ name, source: name + "@builtin" });
  }
  const result = await collect(mock([builtin], data, {}), { fable: true }, {});
  assert.equal(result.windows.fable.remaining_bps, 9000);
  data[0].plugins[1].source = "cc-plugin-flag@other";
  await assert.rejects(collect(mock([builtin], data, {}), { fable: true }, {}));
});

test("reject an oversized plugin list without reading its entries", async () => {
  const data = events();
  let reads = 0;
  data[0].plugins = Array.from({ length: 100 }, () => ({
    get name() { reads++; return "cc-plugin-flag"; },
    source: "cc-plugin-flag@builtin",
  }));
  await assert.rejects(collect(mock([builtin], data, {}), {}, {}));
  assert.equal(reads, 0);
});

test("reject a plugin list with an empty slot", async () => {
  const data = events();
  data[0].plugins = Array(1);
  await assert.rejects(collect(mock([builtin], data, {}), {}, {}));
});

test("a plugin name that changes while it is checked never passes as built-in", async () => {
  const data = events();
  let reads = 0;
  data[0].plugins.push({
    get name() {
      reads++;
      return reads === 1 ? "cc-plugin-flag" : "PRIVATE";
    },
    source: "PRIVATE@builtin",
  });
  await assert.rejects(
    collect(mock([builtin], data, {}), {}, {}),
    (err) => err.constructor === Error,
  );
  assert.equal(reads, 1);
});

test("lines for a display never hide a report, not even before the first event", async () => {
  const [init, usage, result] = events();
  // Claude Code 2.1.355 writes the first one before "init".
  const redraw = { type: "system", subtype: "ui_invalidate", event: "ui.render", session_id: "s" };
  const other = { type: "another", session_id: "s" };
  const data = [redraw, other, init, redraw, other, usage, redraw, result];
  const sample = await collect(mock([builtin], data, {}), {}, {});
  assert.ok(sample.windows["claude-week"]);
  const retry = { type: "system", subtype: "api_retry", session_id: "s" };
  for (const bad of [
    [{ ...redraw, usage_report: report() }, init, usage, result],
    [{ ...redraw, message: { role: "assistant", content: "PRIVATE" } }, init, usage, result],
    [init, usage, { ...other, result: "PRIVATE" }, result],
    [init, usage, { ...other, total_cost_usd: 0.01 }, result],
    [init, usage, { ...other, duration_api_ms: 1 }, result],
    [init, usage, { ...other, total_lines_added: 1 }, result],
    [init, usage, { ...other, total_lines_removed: 1 }, result],
    [{ ...redraw, usage: { input_tokens: 1 } }, init, usage, result],
    [init, usage, { ...other, modelUsage: { someModel: {} } }, result],
    [init, usage, { ...other, permission_denials: [{ tool_name: "shell" }] }, result],
    [init, usage, { ...other, is_error: true }, result],
    [redraw, usage, result],
    [redraw, init, usage],
    [redraw, init, retry, usage, result],
    [{ ...redraw, session_id: "other" }, init, usage, result],
    [{ ...redraw, session_id: "other" }, redraw, init, usage, result],
    [redraw, init, { ...other, session_id: "other" }, usage, result],
    [redraw, init, { ...init }, usage, result],
  ]) {
    await assert.rejects(collect(mock([builtin], bad, {}), {}, {}));
  }
});

test("work inside a tool call is never skipped as a display line", async () => {
  const [init, usage, result] = events();
  const orders = (extra) => [
    [extra, init, usage, result],
    [init, extra, usage, result],
    [init, usage, extra, result],
  ];
  const other = { type: "another", session_id: "s" };
  for (const data of orders({ ...other, parent_tool_use_id: null })) {
    const sample = await collect(mock([builtin], data, {}), {}, {});
    assert.equal(sample.windows["claude-week"].remaining_bps, 3998);
  }
  for (const bad of orders({ ...other, parent_tool_use_id: "t" })) {
    await assert.rejects(
      collect(mock([builtin], bad, {}), {}, {}),
      (err) => err.constructor === Error,
    );
  }
});

test("API time and model use are never skipped as display lines", async () => {
  const [init, usage, result] = events();
  for (const activity of [{ total_api_duration_ms: 1 }, { model_usage: { someModel: {} } }]) {
    const extra = { type: "another", session_id: "s", ...activity };
    for (const bad of [
      [extra, init, usage, result],
      [init, extra, usage, result],
      [init, usage, extra, result],
    ]) {
      await assert.rejects(
        collect(mock([builtin], bad, {}), {}, {}),
        (err) => err.constructor === Error,
      );
    }
  }
});

test("hooks, tools, tasks, persisted files and streamed replies are never skipped as display lines", async () => {
  const [init, usage, result] = events();
  const forbidden = [
    { type: "system", subtype: "hook_started", session_id: "s" },
    { type: "system", subtype: "hook_progress", session_id: "s" },
    { type: "system", subtype: "hook_response", session_id: "s" },
    { type: "system", subtype: "files_persisted", session_id: "s" },
    { type: "system", subtype: "task_started", session_id: "s" },
    { type: "system", subtype: "task_progress", session_id: "s" },
    { type: "system", subtype: "task_notification", session_id: "s" },
    // Names that the reader does not know still show what they did.
    { type: "system", subtype: "task_updated", task_id: "t", session_id: "s" },
    { type: "system", subtype: "permission_denied", tool_name: "shell", session_id: "s" },
    { type: "another", tool_use_id: "t", session_id: "s" },
    { type: "tool_progress", session_id: "s" },
    { type: "tool_use_summary", session_id: "s" },
    { type: "stream_event", session_id: "s" },
    { type: "system", subtype: 1, session_id: "s" },
    { type: 1, session_id: "s" },
  ];
  for (const extra of forbidden) {
    for (const bad of [
      [extra, init, usage, result],
      [init, extra, usage, result],
      [init, usage, extra, result],
    ]) {
      const state = {};
      await assert.rejects(
        collect(mock([builtin], bad, state), {}, {}),
        (err) => err.constructor === Error,
      );
      assert.equal(state.closed, true);
    }
  }
});

test("a hook or tool event cannot change into an expected event", async () => {
  for (const [index, field, first] of [
    [0, "subtype", "hook_started"],
    [1, "type", "tool_progress"],
    [2, "type", "tool_progress"],
  ]) {
    const data = events();
    const expected = data[index][field];
    let reads = 0;
    Object.defineProperty(data[index], field, {
      get() { return ++reads === 1 ? first : expected; },
    });
    await assert.rejects(
      collect(mock([builtin], data, {}), {}, {}),
      (err) => err.constructor === Error,
    );
    assert.equal(reads, 1);
  }
});

test("read no subtype for non-system display events", async () => {
  let reads = 0;
  const other = {
    type: "another",
    get subtype() {
      reads++;
      return "ui_invalidate";
    },
  };
  const data = [...Array(256).fill(other), ...events()];
  const sample = await collect(mock([builtin], data, {}), {}, {});
  assert.equal(sample.windows["claude-week"].remaining_bps, 3998);
  assert.equal(reads, 0);
});

test("read the session of a display event only once", async () => {
  let reads = 0;
  const redraw = {
    type: "system",
    subtype: "ui_invalidate",
    event: "ui.render",
    get session_id() {
      reads++;
      return "s";
    },
  };
  const data = [...Array(256).fill(redraw), ...events()];
  const sample = await collect(mock([builtin], data, {}), {}, {});
  assert.equal(sample.windows["claude-week"].remaining_bps, 3998);
  assert.equal(reads, 256);
});

test("inspect a display event once for report fields instead of once per field", async () => {
  const redraw = { type: "system", subtype: "ui_invalidate", event: "ui.render", session_id: "s" };
  let inspections = 0;
  const hasOwn = Object.hasOwn;
  const names = Object.getOwnPropertyNames;
  Object.hasOwn = (object, key) => {
    if (object === redraw) inspections++;
    return hasOwn(object, key);
  };
  Object.getOwnPropertyNames = (object) => {
    if (object === redraw) inspections++;
    return names(object);
  };
  let sample;
  try {
    sample = await collect(mock([builtin], [redraw, ...events()], {}), {}, {});
  } finally {
    Object.hasOwn = hasOwn;
    Object.getOwnPropertyNames = names;
  }
  assert.equal(sample.windows["claude-week"].remaining_bps, 3998);
  assert.equal(inspections, 1);
});

test("stop reading after too many display events without a result", async () => {
  const [init, usage, result] = events();
  const redraw = { type: "system", subtype: "ui_invalidate", event: "ui.render", session_id: "s" };
  const allowed = [
    ...Array(100).fill(redraw),
    init,
    ...Array(100).fill(redraw),
    usage,
    ...Array(56).fill(redraw),
    result,
  ];
  const ok = await collect(mock([builtin], allowed, {}), {}, {});
  assert.equal(ok.windows["claude-week"].remaining_bps, 3998);
  let reads = 0;
  function* flood() {
    for (let i = 0; i < 4000; i++) {
      reads++;
      yield redraw;
    }
  }
  const state = {};
  await assert.rejects(
    collect(mock([builtin], flood(), state), {}, {}),
    (err) => err.constructor === Error,
  );
  assert.equal(reads, 257);
  assert.deepEqual(state, { sent: "/usage", closed: true });
});

test("reject oversized command and alias lists before scanning their entries", async () => {
  let names = 0;
  const longCommands = Array.from({ length: 257 }, (_, i) => ({
    name: i ? `cmd-${i}` : "usage",
    builtin: !i,
    aliases: [],
  }));
  Object.defineProperty(longCommands[0], "name", {
    get() {
      names++;
      return "usage";
    },
  });
  let aliases = 0;
  const longAliases = Array(257).fill("other");
  Object.defineProperty(longAliases, 0, {
    get() {
      aliases++;
      return "other";
    },
  });
  for (const commands of [longCommands, [builtin, { name: "other", aliases: longAliases }]]) {
    const state = {};
    await assert.rejects(
      collect(mock(commands, events(), state), {}, {}),
      (err) => err.constructor === Error,
    );
    assert.deepEqual(state, { closed: true });
  }
  assert.equal(names, 0);
  assert.equal(aliases, 0);
});

test("unsupported, custom and shadowed names close input without submitting a prompt", async () => {
  for (const commands of [
    [],
    [{ name: "usage" }],
    [{ __proto__: { builtin: true }, name: "usage" }],
    [{ __proto__: { name: "usage" }, builtin: true }],
    [{ ...builtin, builtin: false }],
    [builtin, { name: "other", aliases: ["usage"] }],
    [{ ...builtin, aliases: ["/Usage"] }],
  ]) {
    const state = {};
    await assert.rejects(collect(mock(commands, events(), state), {}, {}));
    assert.deepEqual(state, { closed: true });
  }
});

test("match repeated command aliases only once", async () => {
  const commands = [builtin, ...Array.from({ length: 100 }, (_, i) => ({
    name: `cmd-${i}`, aliases: ["other"],
  }))];
  const original = RegExp.prototype.exec;
  let matches = 0;
  RegExp.prototype.exec = function (text) {
    if (text === "other" && this.source.includes("[Uu]")) matches++;
    return original.call(this, text);
  };
  let sample;
  try {
    sample = await collect(mock(commands, events(), {}), {}, {});
  } finally {
    RegExp.prototype.exec = original;
  }
  assert.equal(sample.windows["claude-week"].remaining_bps, 3998);
  assert.equal(matches, 1);
});

test("compare command names without rewriting them", async () => {
  const commands = [
    builtin,
    ...Array.from({ length: 9 }, (_, i) => ({ name: `cmd-${i}`, aliases: [] })),
  ];
  const methods = ["trim", "replace", "toLowerCase"];
  const originals = new Map(methods.map((name) => [name, String.prototype[name]]));
  let rewrites = 0;
  for (const [name, original] of originals) {
    String.prototype[name] = function (...args) {
      rewrites++;
      return original.apply(this, args);
    };
  }
  let sample;
  try {
    sample = await collect(mock(commands, events(), {}), { fable: true }, {});
  } finally {
    for (const [name, original] of originals) String.prototype[name] = original;
  }
  assert.equal(sample.windows.fable.remaining_bps, 9000);
  assert.equal(rewrites, 0);
});

test("reject case, slash and whitespace variants that could shadow usage", async () => {
  for (const commands of [
    [builtin, { name: "Usage", builtin: false }],
    [builtin, { name: "/usage", builtin: false }],
    [builtin, { name: " usage ", builtin: false }],
    [builtin, { name: "other", aliases: ["USAGE"] }],
    [builtin, { name: "other", aliases: ["/usage"] }],
    [builtin, { name: "other", aliases: [" /Usage "] }],
    [{ name: "Usage", builtin: true }],
    [{ name: "/usage", builtin: true }],
    [builtin, { name: "other", aliases: "other" }],
    "usage",
  ]) {
    const state = {};
    await assert.rejects(
      collect(mock(commands, events(), state), {}, {}),
      (err) => err.constructor === Error,
    );
    assert.deepEqual(state, { closed: true });
  }
});

test("reject non-string command names and aliases before submitting /usage", async () => {
  const sparse = [];
  sparse[1] = "other";
  for (const commands of [
    [builtin, {}],
    [builtin, { name: null }],
    [builtin, { name: { value: "usage" } }],
    [builtin, { name: "other", aliases: [{ name: "usage" }] }],
    [builtin, { name: "other", aliases: [null] }],
    [builtin, { name: "other", aliases: null }],
    [{ ...builtin, aliases: null }],
    [builtin, { name: "other", aliases: sparse }],
    [{ ...builtin, aliases: "other" }],
    [{ ...builtin, aliases: [null] }],
    [{ ...builtin, aliases: sparse }],
  ]) {
    const state = {};
    await assert.rejects(
      collect(mock(commands, events(), state), {}, {}),
      (err) => err.constructor === Error,
    );
    assert.deepEqual(state, { closed: true });
  }
  let reads = 0;
  const shifting = {
    name: "other",
    get aliases() {
      reads++;
      return reads < 3 ? ["usage"] : [];
    },
  };
  const state = {};
  await assert.rejects(
    collect(mock([builtin, shifting], events(), state), {}, {}),
    (err) => err.constructor === Error,
  );
  assert.equal(reads, 1);
  assert.deepEqual(state, { closed: true });
});

test("stop scanning supported commands as soon as usage is custom or shadowed", async () => {
  const rest = Array.from({ length: 200 }, (_, i) => ({ name: `cmd-${i}`, aliases: ["other"] }));
  for (const [head, limit] of [
    [[{ ...builtin, builtin: false }], 1],
    [[{ name: "other", aliases: ["usage"] }], 1],
    [[builtin, { name: "other", aliases: ["usage"] }], 2],
    [[builtin, builtin], 2],
  ]) {
    let reads = 0;
    const commands = [...head, ...rest].map((item) => ({
      ...item,
      get name() {
        reads++;
        return item.name;
      },
    }));
    const state = {};
    await assert.rejects(
      collect(mock(commands, events(), state), {}, {}),
      (err) => err.constructor === Error,
    );
    assert.equal(reads, limit);
    assert.deepEqual(state, { closed: true });
  }
  await assert.rejects(
    collect(mock([builtin, ...rest, { name: "other", aliases: ["usage"] }], events(), {}), {}, {}),
    (err) => err.constructor === Error,
  );
});

test("reject mixed sessions, tools, credit fallback and any model execution", async () => {
  for (const edit of [
    (e) => delete e[0].plugins,
    (e) => {
      e[0].plugins = null;
    },
    (e) => e[0].tools.push("shell"),
    (e) => e[0].plugins.push({ name: "cc-plugin-other", source: "cc-plugin-other@builtin" }),
    (e) =>
      e[0].plugins.push(
        ...Array(2).fill({ name: "cc-plugin-verbs", source: "cc-plugin-verbs@builtin" }),
      ),
    (e) => e[0].plugins.push({ name: "cc-plugin-verbs", source: "cc-plugin-verbs@custom" }),
    (e) => {
      e[1].session_id = "other";
    },
    (e) => {
      e[1].usage_report.session.total_cost_usd = 1;
    },
    (e) => {
      e[1].usage_report.rate_limits.extra_usage.is_enabled = true;
    },
    (e) => {
      e[2].local_command = "other";
    },
    (e) => {
      e[2].num_turns = 1;
    },
    (e) => {
      e[2].modelUsage = { someModel: {} };
    },
    (e) => {
      e[2].usage.input_tokens = 1;
    },
    (e) => {
      e[2].usage.cache_creation_input_tokens = 1;
    },
    (e) => {
      e[2].usage.cache_read_input_tokens = 1;
    },
    (e) => {
      e[2].duration_api_ms = 1;
    },
    (e) => e.pop(),
  ]) {
    const data = structuredClone(events());
    edit(data);
    await assert.rejects(collect(mock([builtin], data, {}), {}, {}));
  }
});

test("an init session that changes cannot join another session", async () => {
  const data = events();
  let reads = 0;
  Object.defineProperty(data[0], "session_id", {
    get() { return ++reads <= 2 ? "s" : "other"; },
  });
  data[1].session_id = "other";
  data[2].session_id = "other";
  await assert.rejects(collect(mock([builtin], data, {}), {}, {}));
  assert.equal(reads, 1);
});

test("null cache token counts are not evidence of zero usage", async () => {
  for (const field of ["cache_creation_input_tokens", "cache_read_input_tokens"]) {
    const data = events();
    data[2].usage[field] = null;
    await assert.rejects(
      collect(mock([builtin], data, {}), {}, {}),
      (err) => err.constructor === Error,
    );
  }
});

test("a changing cache token count cannot hide model use", async () => {
  for (const field of ["cache_creation_input_tokens", "cache_read_input_tokens"]) {
    const data = events();
    let reads = 0;
    Object.defineProperty(data[2].usage, field, {
      get() { return ++reads === 1 ? 1 : 0; },
    });
    await assert.rejects(
      collect(mock([builtin], data, {}), {}, {}),
      (err) => err.constructor === Error,
    );
    assert.equal(reads, 1);
  }
});

test("read the usage of a result only once", async () => {
  const data = events();
  const counted = {
    input_tokens: 0,
    output_tokens: 0,
    cache_creation_input_tokens: 1,
  };
  const emptyUsage = { input_tokens: 0, output_tokens: 0 };
  let reads = 0;
  Object.defineProperty(data[2], "usage", {
    configurable: true,
    enumerable: true,
    get() {
      reads++;
      return reads === 1 ? counted : emptyUsage;
    },
  });
  await assert.rejects(
    collect(mock([builtin], data, {}), {}, {}),
    (err) => err.constructor === Error,
  );
  assert.equal(reads, 1);
});

test("a client that never answers is late, which is no bad report", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const state = {};
  const silent = new Promise(() => {});
  const reading = collect(mock(silent, events(), state), {}, {});
  t.mock.timers.tick(30000);
  const end = await reading.catch((e) => e);
  assert.equal(end.exitCode, 75);
  assert.equal(
    end.message,
    "Claude Code did not list its commands in 30 seconds, so Spool never sent /usage. Run " +
      "spool usage --refresh again in a few minutes. Until then the last reading counts while it is fresh.",
  );
  assert.deepEqual(state, { closed: true });

  async function* data() {
    await new Promise(() => {});
  }
  const asked = {};
  const quiet = collect(mock([builtin], data(), asked), {}, {});
  while (!asked.sent) await new Promise((done) => setImmediate(done));
  t.mock.timers.tick(30000);
  const quietEnd = await quiet.catch((e) => e);
  assert.equal(quietEnd.exitCode, 75);
  assert.equal(
    quietEnd.message,
    "Claude Code did not answer in 30 seconds. The computer or the network may be busy. Run " +
      "spool usage --refresh again in a few minutes. Until then the last reading counts while it is fresh.",
  );
  assert.deepEqual(asked, { sent: "/usage", closed: true });
});

test("report unsent usage after the command list arrives", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const state = {};
  let started = false;
  let input;
  const reading = collect(({ prompt }) => ({
    async supportedCommands() { input = prompt; return [builtin]; },
    async *[Symbol.asyncIterator]() {
      started = true;
      await new Promise(() => {});
    },
    close() { state.closed = true; },
  }), {}, {});
  while (!started) await new Promise((done) => setImmediate(done));
  t.mock.timers.tick(30000);
  const end = await reading.catch((e) => e);
  assert.equal(end.exitCode, 75);
  assert.equal(
    end.message,
    "Spool did not send /usage in 30 seconds. Run " +
      "spool usage --refresh again in a few minutes. Until then the last reading counts while it is fresh.",
  );
  assert.deepEqual(state, { closed: true });
  assert.deepEqual(await input.next(), { value: undefined, done: true });
});

test("ignore commands that arrive after the reader times out", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  let reply;
  const commands = new Promise((done) => {
    reply = done;
  });
  const state = {};
  const reading = collect(mock(commands, events(), state), { names: true }, {});
  t.mock.timers.tick(30000);
  await assert.rejects(reading, (err) => err.exitCode === 75);
  let reads = 0;
  reply(Array.from({ length: 256 }, (_, i) => ({
    get name() {
      reads++;
      return i === 0 ? "usage" : `cmd-${i}`;
    },
    builtin: true,
  })));
  await new Promise((done) => setImmediate(done));
  assert.equal(reads, 0);
  assert.deepEqual(state, { closed: true });
});

test("ignore events that arrive after the reader times out", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  let reply;
  let started = false;
  let reads = 0;
  const pending = new Promise((done) => { reply = done; });
  const state = {};
  async function* data() {
    started = true;
    yield await pending;
  }
  const reading = collect(mock([builtin], data(), state), {}, {});
  while (!started) await new Promise((done) => setImmediate(done));
  t.mock.timers.tick(30000);
  await assert.rejects(reading, (err) => err.exitCode === 75);
  reply({ get type() { reads++; return "another"; } });
  await new Promise((done) => setImmediate(done));
  assert.equal(reads, 0);
  assert.deepEqual(state, { sent: "/usage", closed: true });
});

test("answering without finishing is not the same as never answering", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const [init, usage] = events();
  let open = false;
  async function* data() {
    yield init;
    yield usage;
    open = true;
    await new Promise(() => {});
  }
  const state = {};
  const reading = collect(mock([builtin], data(), state), {}, {});
  while (!open) await new Promise((done) => setImmediate(done));
  t.mock.timers.tick(30000);
  const end = await reading.catch((e) => e);
  assert.equal(end.exitCode, 75);
  assert.equal(
    end.message,
    "Claude Code did not finish /usage in 30 seconds. The computer or the network may be busy. Run " +
      "spool usage --refresh again in a few minutes. Until then the last reading counts while it is fresh.",
  );
  assert.deepEqual(state, { sent: "/usage", closed: true });
});

test("a client that closes before answering is late, which is no bad report", async () => {
  const state = {};
  const [init] = events();
  const reading = collect(mock([builtin], [init], state), {}, {});
  const end = await reading.catch((e) => e);
  assert.equal(end.exitCode, 75);
  assert.match(
    end.message,
    /^Claude Code closed the connection before it answered \/usage\./,
  );
  assert.deepEqual(state, { sent: "/usage", closed: true });
});

test("a connection that ends before /usage is sent does not blame a missing answer", async () => {
  for (const [fails, what] of [[false, "closed"], [true, "lost"]]) {
    const state = {};
    const query = () => ({
      async supportedCommands() { return [builtin]; },
      async *[Symbol.asyncIterator]() {
        yield events()[0];
        if (fails) throw new Error("PRIVATE");
      },
      close() { state.closed = true; },
    });
    const end = await collect(query, {}, {}).catch((e) => e);
    assert.equal(end.exitCode, 75);
    assert.equal(
      end.message,
      `Claude Code ${what} the connection before Spool sent /usage. Run ` +
        "spool usage --refresh again in a few minutes. Until then the last reading counts while it is fresh.",
    );
    assert.deepEqual(state, { closed: true });
  }
});

test("a client that closes after answering is late, which is no bad report", async () => {
  const [init, usage] = events();
  const withoutReport = { ...usage };
  delete withoutReport.usage_report;
  for (const data of [[init, usage], [init, withoutReport]]) {
    const state = {};
    const reading = collect(mock([builtin], data, state), {}, {});
    const end = await reading.catch((e) => e);
    assert.equal(end.exitCode, 75);
    assert.match(
      end.message,
      /^Claude Code closed the connection before it finished \/usage\./,
    );
    assert.deepEqual(state, { sent: "/usage", closed: true });
  }
});

test("a connection that fails after answering is late, not a bad report", async () => {
  const [init, usage] = events();
  function* data() {
    yield init;
    yield usage;
    throw new Error("PRIVATE");
  }
  const state = {};
  const reading = collect(mock([builtin], data(), state), {}, {});
  const end = await reading.catch((e) => e);
  assert.equal(end.exitCode, 75);
  assert.match(
    end.message,
    /^Claude Code lost the connection before it finished \/usage\./,
  );
  assert.ok(!end.message.includes("PRIVATE"));
  assert.deepEqual(state, { sent: "/usage", closed: true });
});

test("an event stream that fails as it closes still returns the reading", async () => {
  const state = {};
  async function* data() {
    try {
      yield* events();
    } finally {
      throw new Error("PRIVATE");
    }
  }
  const sample = await collect(mock([builtin], data(), state), {}, {});
  assert.equal(sample.windows["claude-week"].remaining_bps, 3998);
  assert.deepEqual(state, { sent: "/usage", closed: true });
  assert.ok(!JSON.stringify(sample).includes("PRIVATE"));
});

test("an event stream that hangs as it closes still returns the reading", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const state = {};
  let closing = false;
  async function* data() {
    try {
      yield* events();
    } finally {
      closing = true;
      await new Promise(() => {});
    }
  }
  const reading = collect(mock([builtin], data(), state), {}, {}).catch((e) => e);
  while (!closing) await new Promise((done) => setImmediate(done));
  await new Promise((done) => setImmediate(done));
  t.mock.timers.tick(30000);
  const sample = await reading;
  assert.ok(!(sample instanceof Error), String(sample));
  assert.equal(sample.windows["claude-week"].remaining_bps, 3998);
  assert.deepEqual(state, { sent: "/usage", closed: true });
});

test("an event stream that hangs as it closes cannot make paid usage look late", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const state = {};
  let closing = false;
  async function* data() {
    const paid = events();
    paid[1].usage_report.rate_limits.extra_usage.is_enabled = true;
    try {
      yield* paid;
    } finally {
      closing = true;
      await new Promise(() => {});
    }
  }
  const reading = collect(mock([builtin], data(), state), {}, {}).catch((e) => e);
  while (!closing) await new Promise((done) => setImmediate(done));
  await new Promise((done) => setImmediate(done));
  t.mock.timers.tick(30000);
  const end = await reading;
  assert.deepEqual([end.constructor.name, end.exitCode], ["Told", undefined], String(end));
  assert.match(end.message, /^Paid extra usage is switched on/);
  assert.deepEqual(state, { sent: "/usage", closed: true });
});

test("refuse API activity, file edits and model use without reading past the answer", async () => {
  for (const activity of [
    { total_api_duration_ms: 1 },
    { total_lines_added: 1 },
    { total_lines_removed: 1 },
    { model_usage: { someModel: {} } },
  ]) {
    const [init, usage, result] = events();
    Object.assign(usage.usage_report.session, activity);
    let reads = 0;
    function* data() {
      yield init;
      yield usage;
      for (let i = 0; i < 256; i++) {
        reads++;
        yield { type: "system", subtype: "ui_invalidate", session_id: "s" };
      }
      yield result;
    }
    const state = {};
    await assert.rejects(
      collect(mock([builtin], data(), state), {}, {}),
      (err) => err.constructor === Error,
    );
    assert.equal(reads, 0);
    assert.deepEqual(state, { sent: "/usage", closed: true });
  }
});

test("refuse a session cost without reading any event after the answer", async () => {
  const [init, usage, result] = events();
  usage.usage_report.session.total_cost_usd = 0.01;
  let reads = 0;
  function* data() {
    yield init;
    yield usage;
    for (let i = 0; i < 256; i++) {
      reads++;
      yield { type: "system", subtype: "ui_invalidate", session_id: "s" };
    }
    yield result;
  }
  const state = {};
  await assert.rejects(
    collect(mock([builtin], data(), state), {}, {}),
    (err) => err.constructor === Error,
  );
  assert.equal(reads, 0);
  assert.deepEqual(state, { sent: "/usage", closed: true });
});

test("refuse limits that cannot be used without reading any event after the answer", async () => {
  const other = { ...scoped, scope: { model: { display_name: "PRIVATE" }, surface: null } };
  for (const [limits, options, name, message] of [
    [[week, short], {}, "Told", /with claude-cli-dual in place of claude-cli\./],
    [[week], { fable: true }, "Told", /without fable\./],
    [[week, other], {}, "Told", /a model that this version of Spool does not know/],
    [[], {}, "Error", /^No reliable Claude usage observation$/],
  ]) {
    const [init, usage, result] = events();
    usage.usage_report.rate_limits.limits = limits;
    let reads = 0;
    function* data() {
      yield init;
      yield usage;
      for (let i = 0; i < 256; i++) {
        reads++;
        yield { type: "system", subtype: "ui_invalidate", session_id: "s" };
      }
      yield result;
    }
    const state = {};
    const end = await collect(mock([builtin], data(), state), options, {}).catch((e) => e);
    assert.deepEqual([end.constructor.name, end.exitCode], [name, undefined], String(end));
    assert.match(end.message, message);
    assert.equal(reads, 0);
    assert.deepEqual(state, { sent: "/usage", closed: true });
  }
  // Limits that could not be fetched never make a result with a cost look late.
  const paid = events();
  paid[1].usage_report.rate_limits.limits = null;
  paid[2].total_cost_usd = 0.01;
  const end = await collect(mock([builtin], paid, {}), {}, {}).catch((e) => e);
  assert.deepEqual([end.constructor.name, end.exitCode], ["Error", undefined], String(end));
});

test("refuse paid usage without reading any event after the answer", async () => {
  const [init, usage] = events();
  usage.usage_report.rate_limits.extra_usage.is_enabled = true;
  let reads = 0;
  function* data() {
    yield init;
    yield usage;
    for (let i = 0; i < 256; i++) {
      reads++;
      yield { type: "system", subtype: "ui_invalidate", session_id: "s" };
    }
    throw new Error("PRIVATE");
  }
  const state = {};
  const end = await collect(mock([builtin], data(), state), {}, {}).catch((e) => e);
  assert.equal(reads, 0);
  // The last reading must not go on, as it would for a lost connection.
  assert.deepEqual([end.constructor.name, end.exitCode], ["Told", undefined], String(end));
  assert.match(end.message, /^Paid extra usage is switched on/);
  assert.deepEqual(state, { sent: "/usage", closed: true });
});

test("a client that fails as it closes still returns the reading", async () => {
  const state = {};
  const query = mock([builtin], events(), state);
  const sample = await collect((spec) => {
    const stream = query(spec);
    stream.close = () => {
      state.closed = true;
      throw new Error("PRIVATE");
    };
    return stream;
  }, {}, {});
  assert.equal(sample.windows["claude-week"].remaining_bps, 3998);
  assert.equal(state.closed, true);
  assert.ok(!JSON.stringify(sample).includes("PRIVATE"));
});

test("an asynchronously failing close still returns the reading", async () => {
  const state = {};
  const query = mock([builtin], events(), state);
  let handled = false;
  const sample = await collect((spec) => {
    const stream = query(spec);
    stream.close = () => ({
      then(resolve, reject) {
        handled = true;
        reject(new Error("PRIVATE"));
      },
    });
    return stream;
  }, {}, {});
  await new Promise((done) => setImmediate(done));
  assert.equal(sample.windows["claude-week"].remaining_bps, 3998);
  assert.equal(handled, true);
});

test("limits that could not be fetched are late too, a paid or missing plan is not", async () => {
  const ends = async (edit) => {
    const data = events();
    edit(data[1].usage_report);
    const end = await collect(mock([builtin], data, {}), {}, {}).catch((e) => e);
    assert.ok(end instanceof Error);
    return end.exitCode;
  };
  assert.equal(await ends((r) => (r.rate_limits.limits = null)), 75);
  assert.equal(await ends((r) => (r.rate_limits.limits = undefined)), undefined);
  assert.equal(await ends((r) => (r.rate_limits = null)), undefined);
  assert.equal(await ends((r) => (r.rate_limits.extra_usage.is_enabled = true)), undefined);
  assert.equal(await ends((r) => delete r.rate_limits.extra_usage), undefined);
  assert.equal(await ends((r) => (r.rate_limits.extra_usage = null)), undefined);
  assert.equal(await ends((r) => {
    r.rate_limits.limits = null;
    r.rate_limits.extra_usage.is_enabled = true;
  }), undefined);
});

test("when Claude cannot fetch limits, say when to read them again", async () => {
  const data = events();
  data[1].usage_report.rate_limits.limits = null;
  const end = await collect(mock([builtin], data, {}), {}, {}).catch((e) => e);
  assert.equal(end.exitCode, 75);
  assert.equal(
    end.message,
    "Claude Code could not fetch your limits just now. Run spool usage --refresh again in a few " +
      "minutes. Until then the last reading counts while it is fresh.",
  );
});

test("an event that fails while it is read cannot expose its own words", async () => {
  const data = events();
  Object.defineProperty(data[1], "session_id", {
    get() {
      throw new Error("PRIVATE");
    },
  });
  const end = await collect(mock([builtin], data, {}), {}, {}).catch((e) => e);
  assert.equal(end.constructor, Error);
  assert.equal(end.message, "No reliable Claude usage observation");
});

test("refuse a malformed usage report without reading past the answer", async () => {
  for (const value of [false, 0, "", []]) {
    const [init, usage, result] = events();
    usage.usage_report = value;
    let reads = 0;
    function* data() {
      yield init;
      yield usage;
      for (let i = 0; i < 256; i++) {
        reads++;
        yield { type: "system", subtype: "ui_invalidate", session_id: "s" };
      }
      yield result;
    }
    await assert.rejects(
      collect(mock([builtin], data(), {}), {}, {}),
      (err) => err.constructor === Error,
    );
    assert.equal(reads, 0);
  }
});

test("a report without rate limits is no evidence of a missing plan", async () => {
  const data = events();
  delete data[1].usage_report.rate_limits;
  await assert.rejects(
    collect(mock([builtin], data, {}), {}, {}),
    (err) => err.constructor === Error,
  );
});

test("a person reads why their plan has no reading and what to do", async () => {
  const why = async (edit, options = {}, commands = [builtin]) => {
    const data = events();
    edit(data[1]);
    const end = await collect(mock(commands, data, {}), options, {}).catch((e) => e);
    // The last reading must not go on for any of these.
    assert.deepEqual([end.constructor.name, end.exitCode], ["Told", undefined], String(end));
    return end.message;
  };
  // Signed out, with a token and with an API key the answer is only text.
  const none = await why((e) => delete e.usage_report);
  const steps = ["claude auth login", "no token or key from your terminal", "claude update"];
  for (const step of [...steps, "docs/usage.md#limits-of-your-own"]) {
    assert.ok(none.includes(step), none);
  }
  assert.equal(await why((e) => (e.usage_report.rate_limits = null)), none);
  assert.equal(
    await why(() => {}, {}, []),
    "Claude Code did not list its built-in /usage command. Run claude update, then run spool usage --refresh.",
  );
  assert.match(
    await why((e) => (e.usage_report.rate_limits.extra_usage.is_enabled = true)),
    /extra usage is switched on.*Switch it off.*run spool usage --refresh\./,
  );
  const plan = (...limits) => (e) => (e.usage_report.rate_limits.limits = limits);
  assert.match(await why(plan(week, short)), /with claude-cli-dual in place of claude-cli\./);
  assert.match(await why(plan(week), { dual: true }), /with claude-cli in place of claude-cli-dual\./);
  assert.match(
    await why(plan(week, scoped), { dual: true, fable: true }),
    /no limit for a few hours\..*with claude-cli in place of claude-cli-dual\./,
  );
  assert.match(await why(plan(week), { fable: true }), /without fable\./);
});

test("name both plan mismatches before asking to start over", async () => {
  for (const [limits, options, expected] of [
    [
      [week, short],
      { fable: true },
      "Your plan also has a limit for a few hours and has no limit of its own for Fable. " +
        "Start over in a new folder with claude-cli-dual in place of claude-cli and without fable.",
    ],
    [
      [week],
      { dual: true, fable: true },
      "Your plan has no limit for a few hours and has no limit of its own for Fable. " +
        "Start over in a new folder with claude-cli in place of claude-cli-dual and without fable.",
    ],
  ]) {
    const data = events();
    data[1].usage_report.rate_limits.limits = limits;
    const end = await collect(mock([builtin], data, {}), options, {}).catch((e) => e);
    assert.deepEqual([end.constructor.name, end.exitCode], ["Told", undefined], String(end));
    assert.equal(end.message, expected);
  }
});

test("check the result before blaming a missing plan on an answer without a report", async () => {
  for (const edit of [
    (e) => {
      e[2].local_command = "other";
    },
    (e) => {
      e[2].num_turns = 1;
      e[2].total_cost_usd = 0.01;
      e[2].usage.input_tokens = 10;
    },
    (e) => {
      e[2].session_id = "other";
    },
    (e) => e.splice(2, 0, { type: "assistant", session_id: "s" }),
  ]) {
    const data = structuredClone(events());
    delete data[1].usage_report;
    edit(data);
    await assert.rejects(
      collect(mock([builtin], data, {}), {}, {}),
      (err) => err.constructor === Error,
    );
  }
});

test("an inherited switch is no evidence that paid extra usage is off", () => {
  const data = report();
  data.rate_limits.extra_usage = { __proto__: { is_enabled: false } };
  assert.throws(() => observation(data, {}, 1));
  data.rate_limits = { __proto__: { extra_usage: { is_enabled: false } }, limits: [week] };
  assert.throws(() => observation(data, {}, 1));
});

test("read the extra usage switch once before trusting it", () => {
  let reads = 0;
  const data = report();
  Object.defineProperty(data.rate_limits.extra_usage, "is_enabled", {
    configurable: true,
    get() {
      reads++;
      return reads === 1 ? undefined : false;
    },
  });
  assert.throws(
    () => observation(data, {}, 1),
    (err) => err.constructor === Error,
  );
  assert.equal(reads, 1);
});

test("a changing limit list cannot hide a session window", () => {
  const data = report();
  let reads = 0;
  Object.defineProperty(data.rate_limits, "limits", {
    get() {
      reads++;
      return reads === 1 ? [week, short] : [week];
    },
  });
  assert.throws(
    () => observation(data, {}, 1),
    (err) => err.constructor.name === "Told" && /claude-cli-dual/.test(err.message),
  );
  assert.equal(reads, 1);
});

test("an unexpected session window blocks the weekly profile, dual requires both", () => {
  assert.deepEqual(Object.keys(observation(report(), {}, 1).windows), ["claude-week"]);
  const two = report([week, short]);
  assert.throws(() => observation(two, {}, 1));
  assert.throws(() => observation(report(), { dual: true }, 1));
  assert.throws(() => observation(two, { dual: true, fable: true }, 1));
  assert.equal(observation(two, { dual: true }, 1).windows["claude-short"].remaining_bps, 0);
});

test("validate all limits before advising a switch to claude-cli-dual", () => {
  assert.throws(
    () => observation(report([short, week]), {}, 1),
    (err) => err.constructor.name === "Told" && /claude-cli-dual/.test(err.message),
  );
  for (const limits of [
    [short],
    [short, { ...week, kind: "other" }],
    [short, { ...week, percent: 101 }],
    [week, { ...short, resets_at: "1970-01-01T00:00:00Z" }],
    [week, short, short],
  ]) {
    assert.throws(
      () => observation(report(limits), {}, 1),
      (err) => err.constructor === Error,
    );
  }
});

function weeklyReading(fields, now = 1) {
  return observation(report([{ ...week, ...fields }]), {}, now).windows["claude-week"];
}

test("read the kind of a usage limit only once", () => {
  let reads = 0;
  const row = {
    ...scoped,
    get kind() {
      reads++;
      return "weekly_scoped";
    },
  };
  const sample = observation(report([week, row]), { fable: true }, 1);
  assert.equal(sample.windows.fable.remaining_bps, 9000);
  assert.equal(reads, 1);
});

test("read the percent and reset of a usage limit only once", () => {
  const reads = { percent: 0, resets_at: 0 };
  const row = {
    ...week,
    get percent() {
      reads.percent++;
      return 60.019;
    },
    get resets_at() {
      reads.resets_at++;
      return reset;
    },
  };
  const sample = observation(report([row]), {}, 1).windows["claude-week"];
  assert.equal(sample.remaining_bps, 3998);
  assert.deepEqual(reads, { percent: 1, resets_at: 1 });
});

test("every exact hundredth of a percent leaves the expected whole basis points", (t) => {
  const conversions = t.mock.method(globalThis, "BigInt");
  for (let used = 0; used <= 10000; used++) {
    const percent = used / 100;
    assert.equal(weeklyReading({ percent }).remaining_bps, 10000 - used, String(percent));
  }
  assert.equal(conversions.mock.callCount(), 0);
  assert.equal(weeklyReading({ percent: 60.019 }).remaining_bps, 3998);
  assert.equal(conversions.mock.callCount(), 2);
});

test("round down even at the smallest decimal and exponent boundaries", () => {
  for (const [percent, remaining] of [
    [-0, 10000],
    [Number.MIN_VALUE, 9999],
    [1e-15, 9999],
    [1.235e-7, 9999],
    [0.009999999999999998, 9999],
    [0.010000000000000002, 9998],
    [64.01, 3599],
    [64.01000000000002, 3598],
    [99.98999999999998, 1],
    [99.99000000000001, 0],
    [99.99999999999999, 0],
  ]) {
    assert.equal(weeklyReading({ percent }).remaining_bps, remaining, String(percent));
  }
  for (const percent of [-Number.MIN_VALUE, NaN, Infinity, "64.01", 100.00000000000001]) {
    assert.throws(() => weeklyReading({ percent }));
  }
});

test("accept absolute resets only, truncating fractions before the freshness check", () => {
  const now = 1893456000; // 2030-01-01 00:00:00 UTC
  for (const resets_at of [
    "2030-01-01T00:00:01Z",
    "2029-12-31T19:00:01.9-05:00",
    "2030-01-01T05:30:01.999999999+05:30",
  ]) {
    assert.equal(weeklyReading({ resets_at }, now).reset_at, now + 1);
  }
  for (const resets_at of [
    "2030-01-01T00:00:00.999999999Z",
    "2030-01-01T24:00:00Z",
    "2030-01-01T00:01:00+24:00",
    "2030-01-01T01:00:00-00:60",
    "2030-01-01T00:01:00.0000000001Z",
    "2030-01-01T00:01:00",
    "2030-02-29T00:01:00Z",
    "9999-12-31T23:59:59-00:01",
  ]) {
    assert.throws(() => weeklyReading({ resets_at }, now), resets_at);
  }
});

test("a limit nobody has used yet has no reset, and still gives work", () => {
  const unused = { percent: 0, resets_at: null };
  const limits = [{ ...week, ...unused }, { ...short, ...unused }];
  const full = { remaining_bps: 10000, reset_at: 1300 };
  assert.deepEqual(observation(report(limits), { dual: true }, 1000).windows,
    { "claude-week": full, "claude-short": full });
  // Without a reset, any use is unclear.
  for (const percent of [0.1, 100, null, undefined]) {
    assert.throws(() => weeklyReading({ percent, resets_at: null }, 1000));
  }
  assert.throws(() => weeklyReading({ percent: 0, resets_at: undefined }, 1000));
});

test("reject missing, duplicate, malformed, stale and unmapped readings", () => {
  for (const limits of [
    [],
    [week, week],
    [week, { ...scoped, scope: { surface: {} } }],
    [{ ...week, percent: true }],
    [{ ...week, percent: 100.01 }],
    [{ ...week, resets_at: null }],
    [{ ...week, resets_at: "2099-02-30T00:00:00Z" }],
    [{ ...week, resets_at: "1970-01-01T00:00:00Z" }],
    [{ ...week, kind: "other" }],
  ]) {
    assert.throws(() => observation(report(limits), {}, 1));
  }
});

test("an inherited setter cannot intercept a weekly reading", () => {
  const original = Object.getOwnPropertyDescriptor(Object.prototype, "claude-week");
  let calls = 0;
  Object.defineProperty(Object.prototype, "claude-week", {
    configurable: true,
    set() { calls++; },
  });
  try {
    const windows = observation(report([week]), {}, 1).windows;
    assert.equal(windows["claude-week"].remaining_bps, 3998);
    assert.equal(calls, 0);
  } finally {
    if (original) Object.defineProperty(Object.prototype, "claude-week", original);
    else delete Object.prototype["claude-week"];
  }
});

test("an inherited weekly property is not a plan limit", () => {
  const original = Object.getOwnPropertyDescriptor(Object.prototype, "claude-week");
  Object.defineProperty(Object.prototype, "claude-week", {
    configurable: true,
    writable: true,
    value: { remaining_bps: 10000 },
  });
  try {
    assert.throws(
      () => observation(report([]), {}, 1),
      (err) => err.constructor === Error,
    );
  } finally {
    if (original) Object.defineProperty(Object.prototype, "claude-week", original);
    else delete Object.prototype["claude-week"];
  }
});

test("an inherited short property is not a plan limit", () => {
  const original = Object.getOwnPropertyDescriptor(Object.prototype, "claude-short");
  Object.defineProperty(Object.prototype, "claude-short", {
    configurable: true,
    writable: true,
    value: { remaining_bps: 10000 },
  });
  try {
    assert.deepEqual(Object.keys(observation(report([week]), {}, 1).windows), ["claude-week"]);
    assert.throws(
      () => observation(report([week]), { dual: true }, 1),
      (err) => err.constructor.name === "Told" && /has no limit for a few hours/.test(err.message),
    );
  } finally {
    if (original) Object.defineProperty(Object.prototype, "claude-short", original);
    else delete Object.prototype["claude-short"];
  }
});

test("an inherited Fable property is not a plan limit", () => {
  const original = Object.getOwnPropertyDescriptor(Object.prototype, "fable");
  Object.defineProperty(Object.prototype, "fable", {
    configurable: true,
    writable: true,
    value: { remaining_bps: 10000 },
  });
  try {
    assert.throws(
      () => observation(report([week]), { fable: true }, 1),
      (err) => err.constructor.name === "Told" && /without fable/.test(err.message),
    );
  } finally {
    if (original) Object.defineProperty(Object.prototype, "fable", original);
    else delete Object.prototype.fable;
  }
});

test("an answer that no update repairs still names a way to go on", (t) => {
  const root = mkdtempSync(join(tmpdir(), "spool-unknown-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const sdk = join(root, "node_modules", "@anthropic-ai", "claude-agent-sdk");
  mkdirSync(sdk, { recursive: true });
  copyFileSync(new URL("./read.mjs", import.meta.url), join(root, "read.mjs"));
  writeFileSync(join(sdk, "package.json"), JSON.stringify({ type: "module", main: "read.mjs" }));
  const data = events();
  data[1].usage_report.rate_limits.limits = [week, { ...week, kind: "PRIVATE" }];
  writeFileSync(join(sdk, "read.mjs"), `
    export function query({prompt}) {
      return {
        async supportedCommands() { return ${JSON.stringify([builtin])} },
        async *[Symbol.asyncIterator]() { await prompt.next(); yield* ${JSON.stringify(data)} },
        close() {},
      };
    }
  `);
  const win = process.platform === "win32";
  writeFileSync(join(root, win ? "claude.exe" : "claude"), "", { mode: 0o700 });
  const env = { PATH: root, HOME: root, TMPDIR: root, TEMP: root, USER: "someone" };
  if (win) Object.assign(env, { USERPROFILE: root, SYSTEMROOT: process.env.SYSTEMROOT });
  const end = spawnSync(process.execPath, [join(root, "read.mjs")], {
    cwd: root, env, timeout: 5000, encoding: "utf8",
  });
  assert.equal(end.status, 1, end.stdout + end.stderr);
  assert.deepEqual(JSON.parse(end.stdout), {
    version: 1,
    reason:
      "Claude Code did not answer as this version of Spool expects. Update both: run claude update, " +
      "and the install line on https://spoolsf.com again, then run spool usage --refresh. If that " +
      "does not help, set a limit of your own: " +
      "https://github.com/ashlrai/spool/blob/main/docs/usage.md#limits-of-your-own",
  });
  assert.ok(!(end.stdout + end.stderr).includes("PRIVATE"));
});

test("a weekly limit for an unknown model says what to do", async () => {
  const data = events();
  const other = { ...scoped, scope: { model: { display_name: "PRIVATE" }, surface: null } };
  data[1].usage_report.rate_limits.limits = [week, other];
  const end = await collect(mock([builtin], data, {}), {}, {}).catch((e) => e);
  assert.deepEqual([end.constructor.name, end.exitCode], ["Told", undefined], String(end));
  assert.equal(
    end.message,
    "Your plan has a weekly limit for a model that this version of Spool does not know. Run the " +
      "install line on https://spoolsf.com again, then run spool usage --refresh. If that does not " +
      "help, set a limit of your own: " +
      "https://github.com/ashlrai/spool/blob/main/docs/usage.md#limits-of-your-own",
  );
});

test("validate ignored Fable limits even without --fable", () => {
  const unused = { ...scoped, percent: 0, resets_at: null };
  assert.deepEqual(Object.keys(observation(report([week, unused]), {}, 1).windows), ["claude-week"]);
  for (const limits of [
    [week, scoped, scoped],
    [week, { ...scoped, percent: 101 }],
    [week, { ...scoped, resets_at: "1970-01-01T00:00:00Z" }],
    [short, week, { ...scoped, percent: 101 }],
    [short, week, scoped, scoped],
  ]) {
    assert.throws(
      () => observation(report(limits), {}, 1),
      (err) => err.constructor === Error,
    );
  }
});

test("read no model target for a name outside every model group", async () => {
  let reads = 0;
  const rows = [
    { value: "opus", resolvedModel: "claude-opus-5-6" },
    ...Array.from({ length: 255 }, (_, i) => ({
      value: `other-${i}`,
      get resolvedModel() {
        reads++;
        return "claude-sonnet-1";
      },
    })),
  ];
  const sample = await collect(mock([builtin], events(), {}, rows), { names: true }, {});
  assert.deepEqual(Object.keys(sample.models.claude), ["opus"]);
  assert.equal(reads, 0);
});

test("match a repeated invalid model name only once", async () => {
  const rows = [
    { value: "opus", resolvedModel: "claude-opus-5-6" },
    ...Array(256).fill({ value: "claude-sonnet-latest" }),
  ];
  // The inventory accepts at most 256 rows.
  rows.pop();
  const original = RegExp.prototype.exec;
  let matches = 0;
  RegExp.prototype.exec = function (text) {
    if (text === "claude-sonnet-latest") matches++;
    return original.call(this, text);
  };
  let sample;
  try {
    sample = await collect(mock([builtin], events(), {}, rows), { names: true }, {});
  } finally {
    RegExp.prototype.exec = original;
  }
  assert.equal(matches, 1);
  assert.deepEqual(Object.keys(sample.models.claude), ["opus"]);
});

test("match a repeated exact picker name only once", async () => {
  const rows = Array.from({ length: 256 }, () => ({ value: "claude-opus-5-6" }));
  const original = RegExp.prototype.exec;
  let matches = 0;
  RegExp.prototype.exec = function (text) {
    if (this.source.includes("claude-") && text === "claude-opus-5-6") matches++;
    return original.call(this, text);
  };
  let sample;
  try {
    sample = await collect(mock([builtin], events(), {}, rows), { names: true }, {});
  } finally {
    RegExp.prototype.exec = original;
  }
  assert.equal(matches, 1);
  assert.deepEqual(Object.keys(sample.models.claude), ["claude-opus-5-6"]);
});

test("match a shared model target once across picker names", async () => {
  const rows = [
    { value: "default", resolvedModel: "claude-opus-5-6" },
    { value: "opus", resolvedModel: "claude-opus-5-6" },
    { value: "claude-opus-5-6" },
  ];
  const original = RegExp.prototype.exec;
  let matches = 0;
  RegExp.prototype.exec = function (text) {
    if (this.source.includes("claude-") && text === "claude-opus-5-6") matches++;
    return original.call(this, text);
  };
  let sample;
  try {
    sample = await collect(mock([builtin], events(), {}, rows), { names: true }, {});
  } finally {
    RegExp.prototype.exec = original;
  }
  assert.equal(matches, 1);
  assert.deepEqual(Object.keys(sample.models.claude), ["opus", "default", "claude-opus-5-6"]);
});

test("strip a repeated model target only once", async () => {
  const target = "claude-opus-5-6[1m]";
  const rows = Array.from({ length: 100 }, () => ({
    value: "opus[1m]",
    resolvedModel: target,
  }));
  const original = String.prototype.endsWith;
  let strips = 0;
  String.prototype.endsWith = function (...args) {
    if (this.valueOf() === target) strips++;
    return original.apply(this, args);
  };
  let sample;
  try {
    sample = await collect(mock([builtin], events(), {}, rows), { names: true }, {});
  } finally {
    String.prototype.endsWith = original;
  }
  assert.deepEqual(Object.keys(sample.models.claude), ["opus"]);
  assert.equal(strips, 1);
});

test("match a repeated model target once when its picker name repeats", async () => {
  const rows = Array.from({ length: 256 }, () => ({
    value: "opus",
    resolvedModel: "claude-opus-5-6",
  }));
  const origExec = RegExp.prototype.exec;
  let matches = 0;
  RegExp.prototype.exec = function (text) {
    if (this.source.includes("claude-")) matches++;
    return origExec.call(this, text);
  };
  let sample;
  try {
    sample = await collect(mock([builtin], events(), {}, rows), { names: true }, {});
  } finally {
    RegExp.prototype.exec = origExec;
  }
  assert.equal(matches, 1);
  assert.deepEqual(JSON.parse(JSON.stringify(sample.models)), {
    claude: { opus: { model: "claude-opus-5-6", place: 0 } },
  });
});

test("match each model name once without rewriting or scanning aliases or effort levels", async () => {
  const rows = [
    { value: "opus[1m]", resolvedModel: "claude-opus-5-6[1m]" },
    { value: "claude-opus-5-6[1m]" },
    { value: "haiku" },
    ...Array.from({ length: 253 }, (_, i) => ({
      value: `claude-sonnet-${i}`,
      supportedEffortLevels: ["low", "high", "max"],
    })),
  ];
  const origExec = RegExp.prototype.exec;
  const origReplace = String.prototype.replace;
  const origIncludes = Array.prototype.includes;
  let modelMatches = 0;
  let rewrites = 0;
  let aliasScans = 0;
  RegExp.prototype.exec = function (text) {
    if (this.source.includes("claude-")) modelMatches++;
    return origExec.call(this, text);
  };
  String.prototype.replace = function (...args) {
    rewrites++;
    return origReplace.apply(this, args);
  };
  Array.prototype.includes = function (...args) {
    aliasScans++;
    return origIncludes.apply(this, args);
  };
  let sample;
  try {
    sample = await collect(mock([builtin], events(), {}, rows), { names: true }, {});
  } finally {
    RegExp.prototype.exec = origExec;
    String.prototype.replace = origReplace;
    Array.prototype.includes = origIncludes;
  }
  assert.equal(Object.keys(sample.models.claude).length, 255);
  assert.equal(sample.models.claude.opus.model, "claude-opus-5-6");
  assert.equal(sample.models.claude["claude-opus-5-6"].model, "claude-opus-5-6");
  assert.deepEqual(sample.models.claude["claude-sonnet-252"].efforts, ["low", "high", "max"]);
  assert.equal(modelMatches, 254);
  assert.equal(rewrites, 0);
  assert.equal(aliasScans, 0);
});

test("build the model list without a property definition for each name", async () => {
  const rows = Array.from({ length: 256 }, (_, i) => ({ value: `claude-sonnet-${i}` }));
  const original = Object.defineProperty;
  let definitions = 0;
  Object.defineProperty = (object, key, descriptor) => {
    if (typeof key === "string" && key.startsWith("claude-sonnet-")) definitions++;
    return original(object, key, descriptor);
  };
  let sample;
  try {
    sample = await collect(mock([builtin], events(), {}, rows), { names: true }, {});
  } finally {
    Object.defineProperty = original;
  }
  assert.deepEqual(Object.keys(sample.models.claude), rows.map((row) => row.value));
  assert.equal(sample.models.claude["claude-sonnet-255"].place, 255);
  assert.equal(definitions, 0);
});

test("build the model list without empty lookups", async () => {
  const rows = Array.from({ length: 256 }, (_, i) => ({ value: `claude-sonnet-${i}` }));
  const original = Object.hasOwn;
  let lookups = 0;
  Object.hasOwn = (object, key) => {
    const has = original(object, key);
    const modelKey =
      typeof key === "string" &&
      (key === "sonnet" || key === "default" || key.startsWith("claude-sonnet-"));
    if (!has && modelKey) lookups++;
    return has;
  };
  let sample;
  try {
    sample = await collect(mock([builtin], events(), {}, rows), { names: true }, {});
  } finally {
    Object.hasOwn = original;
  }
  assert.equal(Object.keys(sample.models.claude).length, rows.length);
  assert.equal(lookups, 0);
});

test("reject non-string resolved models before they reach the model list", async () => {
  let called = false;
  const spoofed = {
    length: 15,
    endsWith: () => {
      called = true;
      return false;
    },
    toString: () => "claude-opus-5-6",
    toJSON: () => "--print",
    extra: "PRIVATE",
  };
  for (const resolvedModel of [spoofed, new String("claude-opus-5-6")]) {
    const rows = [{ value: "opus", resolvedModel }];
    const sample = await collect(mock([builtin], events(), {}, rows), { names: true }, {});
    assert.equal(sample.windows["claude-week"].remaining_bps, 3998);
    assert.ok(!("models" in sample));
    assert.ok(!JSON.stringify(sample).includes("--print"));
    assert.ok(!JSON.stringify(sample).includes("PRIVATE"));
  }
  assert.equal(called, false);
});

test("match an invalid model target once when it is also a picker name", async () => {
  const targets = Array.from({ length: 100 }, (_, i) => `claude-sonnet-latest-${i}`);
  const rows = [
    { value: "opus", resolvedModel: "claude-opus-5-6" },
    ...targets.map((target) => ({ value: "sonnet", resolvedModel: target })),
    ...targets.map((value) => ({ value })),
  ];
  const original = RegExp.prototype.exec;
  let matches = 0;
  RegExp.prototype.exec = function (text) {
    if (this.source.includes("claude-") && text.startsWith("claude-sonnet-latest-")) matches++;
    return original.call(this, text);
  };
  let sample;
  try {
    sample = await collect(mock([builtin], events(), {}, rows), { names: true }, {});
  } finally {
    RegExp.prototype.exec = original;
  }
  assert.deepEqual(Object.keys(sample.models.claude), ["opus"]);
  assert.equal(matches, targets.length);
});

test("match a repeated rejected model target only once", async () => {
  const rows = Array.from({ length: 256 }, () => ({
    value: "claude-opus-5-6",
    resolvedModel: "claude-opus-latest",
  }));
  const original = RegExp.prototype.exec;
  let matches = 0;
  RegExp.prototype.exec = function (text) {
    if (this.source.includes("claude-")) matches++;
    return original.call(this, text);
  };
  let sample;
  try {
    sample = await collect(mock([builtin], events(), {}, rows), { names: true }, {});
  } finally {
    RegExp.prototype.exec = original;
  }
  assert.equal(matches, 2);
  assert.ok(!("models" in sample));
  assert.equal(sample.windows["claude-week"].remaining_bps, 3998);
});
