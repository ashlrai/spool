import test from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs, {
  copyFileSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, symlinkSync, writeFileSync,
} from "node:fs";
import { syncBuiltinESMExports } from "node:module";
import { tmpdir, userInfo } from "node:os";
import { delimiter, join, sep } from "node:path";
import { pathToFileURL } from "node:url";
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
      if (options.env.CLAUDE_CONFIG_DIR !== process.env.CLAUDE_CONFIG_DIR) throw new Error();
      return {
        async supportedCommands() { return ${JSON.stringify([builtin])} },
        async *[Symbol.asyncIterator]() { await prompt.next(); yield* ${JSON.stringify(events())} },
        async close() { throw new Error("PRIVATE CLOSE") },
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
  assert.ok(!(sample.stdout + sample.stderr).includes("PRIVATE"));
  // The settings folder of a second account comes along, if the pool names one.
  env.CLAUDE_CONFIG_DIR = join(root, "second");
  assert.equal(run("--fable").status, 0);
  delete env.CLAUDE_CONFIG_DIR;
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
  // The number of a user in a container can have no name, and a computer can reach the internet
  // only through a proxy.
  const preload = join(root, "nameless.mjs");
  writeFileSync(preload, `
    import os from "node:os";
    import { syncBuiltinESMExports } from "node:module";
    os.userInfo = () => { throw new Error("uv_os_get_passwd returned ENOENT") };
    syncBuiltinESMExports();
  `);
  const kept = readFileSync(join(sdk, "read.mjs"), "utf8");
  writeFileSync(join(sdk, "read.mjs"), kept.replace(
    "if (options.persistSession",
    `if ("USER" in options.env || options.env.HTTPS_PROXY !== "http://proxy.example:3128") throw new Error();
      if (options.persistSession`,
  ));
  const nameless = spawnSync(
    process.execPath,
    ["--import", pathToFileURL(preload).href, join(link, "read.mjs"), "--fable"],
    { cwd: root, env: { ...env, HTTPS_PROXY: "http://proxy.example:3128" }, timeout: 5000, encoding: "utf8" },
  );
  assert.equal(nameless.status, 0, nameless.stdout + nameless.stderr);
  assert.deepEqual(JSON.parse(nameless.stdout).windows, JSON.parse(sample.stdout).windows);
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
  assert.equal(foreign.status, 1, foreign.stderr);
  assert.match(JSON.parse(foreign.stdout).reason, /^Claude Code did not answer as/);
  assert.ok(!(foreign.stdout + foreign.stderr).includes("PRIVATE"));
  writeFileSync(join(sdk, "read.mjs"), "throw new Error(\"PRIVATE LOAD\");\n");
  const unloadable = run("--fable");
  assert.equal(unloadable.status, 1, unloadable.stderr);
  assert.match(
    JSON.parse(unloadable.stdout).reason,
    /^What reads Claude's usage is installed but could not be loaded\./,
  );
  assert.ok(!(unloadable.stdout + unloadable.stderr).includes("PRIVATE"));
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

test("pass the resolved temporary folder to Claude Code in its environment", (t) => {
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
        ? options.env.TEMP === want && options.env.TMP === want
        : options.env.TMPDIR === want;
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

test("a Windows shim on PATH says why Spool skipped it instead of blaming missing claude", (t) => {
  const root = mkdtempSync(join(tmpdir(), "spool-win-shim-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  copyFileSync(new URL("./read.mjs", import.meta.url), join(root, "read.mjs"));
  const asWindows = "data:text/javascript,Object.defineProperty(process,'platform',{value:'win32'})";
  const run = (pathEnv) => {
    const env = {
      PATH: pathEnv,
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
    const shim = join(root, name);
    writeFileSync(shim, "", { mode: 0o700 });
    const out = run(root);
    assert.equal(out.version, 1);
    assert.match(out.reason, /\.cmd or \.bat shim/);
    assert.match(out.reason, /native claude\.exe/);
    assert.ok(!out.reason.includes(root));
    rmSync(shim);
  }
  if (process.platform !== "win32") {
    const target = join(root, "target.cmd");
    const link = join(root, "claude.exe");
    writeFileSync(target, "", { mode: 0o700 });
    symlinkSync(target, link);
    const out = run(root);
    assert.equal(out.version, 1);
    assert.match(out.reason, /non-\.exe/);
    assert.match(out.reason, /native claude\.exe/);
    assert.ok(!out.reason.includes(root));
    rmSync(link);
    rmSync(target);
  }
  const dirShim = join(root, "claude.cmd");
  mkdirSync(dirShim);
  assert.match(run(root).reason, /^Could not start claude\. Check that it is installed/);
  rmSync(dirShim, { recursive: true });
  const nativeDir = join(root, "native");
  mkdirSync(nativeDir);
  writeFileSync(join(root, "claude.cmd"), "", { mode: 0o700 });
  writeFileSync(join(nativeDir, "claude.exe"), "", { mode: 0o700 });
  assert.match(
    run([root, nativeDir].join(delimiter)).reason,
    /in the folder of your pool: npm ci --prefix \.\/claude-usage /,
  );
});

test("a non-executable claude file on PATH says to fix permissions instead of blaming PATH", (t) => {
  if (process.platform === "win32") return;
  const root = mkdtempSync(join(tmpdir(), "spool-chmod-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  copyFileSync(new URL("./read.mjs", import.meta.url), join(root, "read.mjs"));
  const run = (pathEnv, extra = []) => {
    const env = { PATH: pathEnv, HOME: root, TMPDIR: root };
    const end = spawnSync(process.execPath, [...extra, join(root, "read.mjs")], {
      cwd: root, env, timeout: 5000, encoding: "utf8",
    });
    assert.equal(end.status, 1, end.stderr);
    return JSON.parse(end.stdout);
  };
  const blocked = join(root, "claude");
  writeFileSync(blocked, "", { mode: 0o600 });
  const out = run(root);
  assert.equal(out.version, 1);
  assert.match(out.reason, /not executable/);
  assert.match(out.reason, /chmod \+x/);
  assert.ok(!out.reason.includes(root));
  rmSync(blocked);

  const target = join(root, "target");
  writeFileSync(target, "", { mode: 0o600 });
  symlinkSync(target, blocked);
  assert.match(run(root).reason, /not executable/);
  rmSync(blocked);
  rmSync(target);

  symlinkSync(join(root, "missing"), blocked);
  assert.match(run(root).reason, /^Could not start claude\. Check that it is installed/);
  rmSync(blocked);

  const unsearchable = join(root, "unsearchable");
  mkdirSync(unsearchable);
  const denied =
    "data:text/javascript,import fs from 'node:fs';" +
    "import {syncBuiltinESMExports} from 'node:module';" +
    "for(const name of ['statSync','accessSync']){" +
    "const original=fs[name];" +
    "fs[name]=(...args)=>{" +
    "if(String(args[0]).endsWith('/claude')){" +
    "throw Object.assign(new Error('permission denied'),{code:'EACCES'})" +
    "}return original(...args)" +
    "}};syncBuiltinESMExports()";
  assert.match(
    run(unsearchable, ["--import", denied]).reason,
    /^Could not start claude\. Check that it is installed/,
  );

  mkdirSync(blocked);
  assert.match(run(root).reason, /^Could not start claude\. Check that it is installed/);
  rmSync(blocked, { recursive: true });

  const runnable = join(root, "runnable");
  mkdirSync(runnable);
  writeFileSync(blocked, "", { mode: 0o600 });
  writeFileSync(join(runnable, "claude"), "", { mode: 0o700 });
  assert.match(
    run([root, runnable].join(delimiter)).reason,
    /in the folder of your pool: npm ci --prefix \.\/claude-usage /,
  );

  rmSync(blocked);
  writeFileSync(blocked, "", { mode: 0o700 });
  const flaky =
    "data:text/javascript,import fs from 'node:fs';" +
    "import {syncBuiltinESMExports} from 'node:module';" +
    "const stat=fs.statSync;let failed=false;" +
    "fs.statSync=(...args)=>{" +
    "if(!failed&&String(args[0]).endsWith('/claude')){" +
    "failed=true;" +
    "throw Object.assign(new Error('input/output error'),{code:'EIO'})" +
    "}return stat(...args)};syncBuiltinESMExports()";
  assert.match(
    run(root, ["--import", flaky]).reason,
    /^Could not start claude\. Check that it is installed/,
  );
});

test("read quoted PATH folders on Windows", (t) => {
  const root = mkdtempSync(join(tmpdir(), "spool-win-quote-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const spaced = join(root, "Program Files");
  const sdk = join(root, "node_modules", "@anthropic-ai", "claude-agent-sdk");
  mkdirSync(spaced);
  mkdirSync(sdk, { recursive: true });
  copyFileSync(new URL("./read.mjs", import.meta.url), join(root, "read.mjs"));
  writeFileSync(join(sdk, "package.json"), JSON.stringify({ type: "module", main: "read.mjs" }));
  writeFileSync(join(sdk, "read.mjs"), `
    export function query({prompt, options}) {
      if (options.env.PATH !== ${JSON.stringify(spaced)}) throw new Error("bad path");
      return {
        async supportedCommands() { return ${JSON.stringify([builtin])} },
        async *[Symbol.asyncIterator]() { await prompt.next(); yield* ${JSON.stringify(events())} },
        close() {},
      };
    }
  `);
  const asWindows = "data:text/javascript,Object.defineProperty(process,'platform',{value:'win32'})";
  const run = (pathEnv, extra = ["--import", asWindows]) =>
    spawnSync(process.execPath, [...extra, join(root, "read.mjs")], {
      cwd: root,
      env: {
        PATH: pathEnv,
        HOME: root,
        USERPROFILE: root,
        TMPDIR: root,
        TEMP: root,
        TMP: root,
        SYSTEMROOT: root,
      },
      timeout: 5000,
      encoding: "utf8",
    });
  const shim = join(spaced, "claude.cmd");
  writeFileSync(shim, "", { mode: 0o700 });
  const shimmed = run(`"${spaced}"`);
  assert.equal(shimmed.status, 1, shimmed.stderr);
  assert.match(JSON.parse(shimmed.stdout).reason, /\.cmd or \.bat shim/);
  rmSync(shim);
  writeFileSync(join(spaced, "claude.exe"), "", { mode: 0o700 });
  for (const pathEnv of [
    [`"${spaced}"`, `"relative"`, `""`, `"${spaced}" "${spaced}"`].join(delimiter),
    [`"${spaced}"`, spaced].join(delimiter),
  ]) {
    const end = run(pathEnv);
    assert.equal(end.status, 0, end.stdout + end.stderr);
    assert.equal(JSON.parse(end.stdout).windows["claude-week"].remaining_bps, 3998);
  }
  if (process.platform !== "win32") {
    writeFileSync(join(spaced, "claude"), "", { mode: 0o700 });
    const posix = run(`"${spaced}"`, []);
    assert.equal(posix.status, 1, posix.stderr);
    assert.match(
      JSON.parse(posix.stdout).reason,
      /^Could not start claude\. Check that it is installed/,
    );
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
    [{ ...opus, supportedEffortLevels: ["low", "low"] }],
    [{ ...opus, supportedEffortLevels: ["high", "low", "high"] }],
    [
      {
        value: "opus",
        resolvedModel: {
          length: 15,
          replace() {
            return this;
          },
          toString() {
            return "claude-opus-5-6";
          },
          toJSON() {
            return "PRIVATE";
          },
        },
      },
    ],
    [{ value: "claude-opus-5-6\nPRIVATE" }],
  ]) {
    const plain = await collect(mock([builtin], events(), {}, broken), options, {});
    assert.equal(plain.windows.fable.remaining_bps, 9000);
    assert.ok(!JSON.stringify(plain).includes("PRIVATE"));
    assert.ok(!("models" in plain));
  }
});

test("a model that offers xhigh effort keeps the model list", async () => {
  const levels = ["low", "medium", "high", "xhigh", "max"];
  const rows = [{ value: "opus", resolvedModel: "claude-opus-5-6", supportedEffortLevels: levels }];
  const sample = await collect(mock([builtin], events(), {}, rows), { names: true }, {});
  assert.deepEqual(sample.models?.claude.opus.efforts, levels);
});

test("copy and check effort levels in one pass", async () => {
  const passes = async (levels) => {
    const rows = [
      {
        value: "opus",
        resolvedModel: "claude-opus-5-6",
        ...(levels ? { supportedEffortLevels: levels } : {}),
      },
    ];
    const original = Array.prototype[Symbol.iterator];
    let scanned = 0;
    Array.prototype[Symbol.iterator] = function () {
      const iterator = original.call(this);
      return {
        next() {
          const step = iterator.next();
          if (!step.done) scanned++;
          return step;
        },
      };
    };
    let sample;
    try {
      sample = await collect(mock([builtin], events(), {}, rows), { names: true }, {});
    } finally {
      Array.prototype[Symbol.iterator] = original;
    }
    assert.equal(sample.windows["claude-week"].remaining_bps, 3998);
    if (levels) assert.deepEqual(sample.models.claude.opus.efforts, levels);
    return scanned;
  };
  const levels = ["low", "medium", "high", "xhigh", "max"];
  const bare = await passes();
  assert.equal(await passes(levels), bare + levels.length);
});

test("a slow model inventory never holds back the reading", async () => {
  let finish;
  const pending = new Promise((done) => {
    finish = done;
  });
  const state = {};
  const sample = await collect(mock([builtin], events(), state, pending), { names: true }, {});
  assert.deepEqual(state, { models: true, sent: "/usage", closed: true });
  let reads = 0;
  const rows = Array.from({ length: 256 }, (_, i) => ({
    get value() {
      reads++;
      return `claude-sonnet-${i}`;
    },
  }));
  finish(rows);
  await new Promise(setImmediate);
  assert.equal(reads, 0);
  assert.equal(sample.windows["claude-week"].remaining_bps, 3998);
  assert.ok(!("models" in sample));
});

test("reject repeated model names with conflicting effort levels", async () => {
  const rows = [
    { value: "opus", resolvedModel: "claude-opus-5-6", supportedEffortLevels: ["low"] },
    { value: "opus", resolvedModel: "claude-opus-5-6", supportedEffortLevels: ["max"] },
  ];
  const sample = await collect(mock([builtin], events(), {}, rows), { names: true }, {});
  assert.equal(sample.windows["claude-week"].remaining_bps, 3998);
  assert.ok(!("models" in sample));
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
          return "default";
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
  const options = { names: true };
  const data = events();
  data[1].usage_report.rate_limits.extra_usage.is_enabled = true;
  await assert.rejects(
    collect(mock([builtin], data, {}, rows), options, {}),
    /extra usage is switched on/,
  );
  assert.equal(reads, 0);

  const sample = await collect(mock([builtin], events(), {}, rows), options, {});
  assert.equal(reads, rows.length);
  assert.equal(Object.keys(sample.models.claude).length, 256);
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

test("read each plugin name once when checking its source", async () => {
  const [init, usage, result] = events();
  let reads = 0;
  const shifting = {
    get name() {
      reads++;
      return reads === 1 ? "cc-plugin-verbs" : "cc-plugin-other";
    },
    source: "cc-plugin-other@builtin",
  };
  init.plugins.push(shifting);
  const state = {};
  await assert.rejects(
    collect(mock([builtin], [init, usage, result], state), {}, {}),
    (err) => err.constructor === Error,
  );
  assert.equal(reads, 1);
  assert.deepEqual(state, { sent: "/usage", closed: true });
});

test("read the plugin list once while checking it", async () => {
  const [init, usage, result] = events();
  let reads = 0;
  const shifting = {
    ...init,
    get plugins() {
      reads++;
      return reads === 1
        ? [{ name: "cc-plugin-other", source: "cc-plugin-other@builtin" }]
        : [];
    },
  };
  const state = {};
  await assert.rejects(
    collect(mock([builtin], [shifting, usage, result], state), {}, {}),
    (err) => err.constructor === Error,
  );
  assert.equal(reads, 1);
  assert.deepEqual(state, { sent: "/usage", closed: true });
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
  const paid = report();
  paid.rate_limits.extra_usage.is_enabled = true;
  for (const bad of [
    [{ ...redraw, usage_report: paid }, init, usage, result],
    [init, { ...other, usage_report: report() }, usage, result],
    [init, usage, { ...redraw, usage_report: paid }, result],
    [redraw, usage, result],
    [redraw, init, usage],
    [redraw, init, retry, usage, result],
    [redraw, init, { ...init }, usage, result],
  ]) {
    await assert.rejects(collect(mock([builtin], bad, {}), {}, {}));
  }
});

test("reject display events from another session or with a malformed session id", async () => {
  const [init, usage, result] = events();
  const unnamed = { type: "system", subtype: "ui_invalidate", event: "ui.render" };
  const ok = await collect(mock([builtin], [unnamed, init, unnamed, usage, result], {}), {}, {});
  assert.equal(ok.windows["claude-week"].remaining_bps, 3998);
  for (const bad of [
    [{ type: "system", subtype: "ui_invalidate", session_id: "other" }, init, usage, result],
    [
      { type: "system", subtype: "ui_invalidate", session_id: "s" },
      { type: "another", session_id: "other" },
      init,
      usage,
      result,
    ],
    [init, { type: "system", subtype: "ui_invalidate", session_id: "other" }, usage, result],
    [init, usage, { type: "another", session_id: "other" }, result],
    [{ type: "system", subtype: "ui_invalidate", session_id: "" }, init, usage, result],
    [init, { type: "system", subtype: "ui_invalidate", session_id: "" }, usage, result],
    [init, { type: "system", subtype: "ui_invalidate", session_id: null }, usage, result],
    [init, { type: "another", session_id: 1 }, usage, result],
  ]) {
    const state = {};
    await assert.rejects(
      collect(mock([builtin], bad, state), {}, {}),
      (err) => err.constructor === Error,
    );
    assert.equal(state.closed, true);
  }
  let reads = 0;
  const shifting = {
    type: "system",
    subtype: "ui_invalidate",
    get session_id() {
      reads++;
      return reads === 1 ? "other" : "s";
    },
  };
  const state = {};
  await assert.rejects(
    collect(mock([builtin], [init, shifting, usage, result], state), {}, {}),
    (err) => err.constructor === Error,
  );
  assert.equal(reads, 1);
  assert.equal(state.closed, true);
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

test("read subtypes only for events whose type needs them", async () => {
  const [init, usage, result] = events();
  let otherReads = 0;
  let systemReads = 0;
  const other = {
    type: "another",
    session_id: "s",
    get subtype() {
      otherReads++;
      return "ignored";
    },
  };
  const redraw = {
    type: "system",
    session_id: "s",
    get subtype() {
      systemReads++;
      return "ui_invalidate";
    },
  };
  const data = [
    init,
    ...Array(200).fill(other),
    ...Array(56).fill(redraw),
    usage,
    result,
  ];
  const sample = await collect(mock([builtin], data, {}), {}, {});
  assert.equal(sample.windows["claude-week"].remaining_bps, 3998);
  assert.equal(otherReads, 0);
  assert.equal(systemReads, 56);
});

test("check display events without allocating or iterating a pair for each event", async () => {
  const count = async (data) => {
    const original = Array.prototype[Symbol.iterator];
    let iterators = 0;
    Array.prototype[Symbol.iterator] = function () {
      iterators++;
      return original.call(this);
    };
    let sample;
    try {
      sample = await collect(mock([builtin], data, {}), {}, {});
    } finally {
      Array.prototype[Symbol.iterator] = original;
    }
    assert.equal(sample.windows["claude-week"].remaining_bps, 3998);
    return iterators;
  };
  const base = await count(events());
  const [init, usage, result] = events();
  const redraw = { type: "system", subtype: "ui_invalidate", event: "ui.render", session_id: "s" };
  const other = { type: "another", session_id: "s" };
  const many = await count([
    ...Array(100).fill(redraw),
    init,
    ...Array(100).fill(other),
    usage,
    ...Array(56).fill(redraw),
    result,
  ]);
  assert.equal(many, base);
});

test("unsupported, custom and shadowed names close input without submitting a prompt", async () => {
  for (const commands of [
    [],
    [{ name: "usage" }],
    [{ ...builtin, builtin: false }],
    [builtin, { name: "other", aliases: ["usage"] }],
  ]) {
    const state = {};
    await assert.rejects(collect(mock(commands, events(), state), {}, {}));
    assert.deepEqual(state, { closed: true });
  }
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

test("reject a name or alias that appears twice before submitting /usage", async () => {
  // Claude Code names each command once, so a repeat is no list it sends.
  const unique = [builtin, { name: "one", aliases: ["uno"] }, { name: "two", aliases: ["dos"] }];
  const sample = await collect(mock(unique, events(), {}), {}, {});
  assert.equal(sample.windows["claude-week"].remaining_bps, 3998);
  for (const commands of [
    [builtin, { name: "other", aliases: ["again", "other"] }],
    [builtin, { name: "other", aliases: ["again"] }, { name: "other" }],
    [builtin, { name: "one", aliases: ["both"] }, { name: "two", aliases: ["both"] }],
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
    [builtin, { name: "other", aliases: sparse }],
    [{ ...builtin, aliases: [null] }],
    [{ ...builtin, aliases: sparse }],
    [{ ...builtin, aliases: "other" }],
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

test("reject empty command names and aliases before submitting /usage", async () => {
  for (const commands of [
    [builtin, { name: "" }],
    [builtin, { name: "other", aliases: [""] }],
    [{ ...builtin, aliases: [""] }],
  ]) {
    const state = {};
    await assert.rejects(
      collect(mock(commands, events(), state), {}, {}),
      (err) => err.constructor === Error,
    );
    assert.deepEqual(state, { closed: true });
  }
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

test("check command aliases in one pass without copying lists", async () => {
  const count = async (commands) => {
    const original = Array.prototype[Symbol.iterator];
    let iterators = 0;
    Array.prototype[Symbol.iterator] = function () {
      iterators++;
      return original.call(this);
    };
    let sample;
    try {
      sample = await collect(mock(commands, events(), {}), {}, {});
    } finally {
      Array.prototype[Symbol.iterator] = original;
    }
    assert.equal(sample.windows["claude-week"].remaining_bps, 3998);
    return iterators;
  };
  const base = await count([builtin]);
  const many = await count([
    builtin,
    { name: "cmd-null", aliases: null },
    ...Array.from({ length: 199 }, (_, i) => ({
      name: `cmd-${i}`,
      ...(i % 2 ? { aliases: [`alias-${i}`] } : {}),
    })),
  ]);
  assert.equal(many, base);

  const tracked = (values) => {
    const state = { reads: 0 };
    const list = Array.from({ length: values.length });
    for (let i = 0; i < values.length; i++) {
      Object.defineProperty(list, i, {
        enumerable: true,
        get() {
          state.reads++;
          return values[i];
        },
      });
    }
    return { list, state };
  };
  const valid = tracked(Array.from({ length: 200 }, (_, i) => `alias-${i}`));
  const sample = await collect(
    mock([builtin, { name: "other", aliases: valid.list }], events(), {}),
    {},
    {},
  );
  assert.equal(sample.windows["claude-week"].remaining_bps, 3998);
  assert.equal(valid.state.reads, 200);

  const tail = Array.from({ length: 199 }, (_, i) => `extra-${i}`);
  for (const [item, limit] of [
    [(list) => ({ name: "other", aliases: list }), 1],
    [(list) => ({ name: "usage", builtin: false, aliases: list }), 0],
    [(list) => ({ name: null, aliases: list }), 0],
  ]) {
    const values = limit ? ["usage", ...tail] : ["alias-0", ...tail];
    const probe = tracked(values);
    const state = {};
    await assert.rejects(
      collect(mock([item(probe.list)], events(), state), {}, {}),
      (err) => err.constructor === Error,
    );
    assert.equal(probe.state.reads, limit);
    assert.deepEqual(state, { closed: true });
  }
  for (const first of [null, "other"]) {
    const probe = tracked([first, ...tail]);
    const state = {};
    await assert.rejects(
      collect(mock([builtin, { name: "other", aliases: probe.list }], events(), state), {}, {}),
      (err) => err.constructor === Error,
    );
    assert.equal(probe.state.reads, 1);
    assert.deepEqual(state, { closed: true });
  }
});

test("read the result's usage once for all four token checks", async () => {
  const [init, answer, result] = events();
  for (const first of [result.usage, { ...result.usage, output_tokens: 1 }]) {
    let reads = 0;
    const counted = {
      ...result,
      get usage() {
        reads++;
        return reads === 1 ? first : result.usage;
      },
    };
    const reading = collect(mock([builtin], [init, answer, counted], {}), {}, {});
    if (first.output_tokens) await assert.rejects(reading, (err) => err.constructor === Error);
    else assert.equal((await reading).windows["claude-week"].remaining_bps, 3998);
    assert.equal(reads, 1);
  }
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
    "Claude Code did not answer in 30 seconds. The computer or the network may be busy. Run " +
      "spool usage --refresh again in a few minutes. Until then the last reading counts while it is fresh.",
  );
  assert.deepEqual(state, { closed: true });
});

test("a client that answers but never finishes in time is late too, and says so", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const [init, usage] = events();
  const state = {};
  const held = (async function* () {
    yield init;
    yield usage;
    await new Promise(() => {});
  })();
  const reading = collect(mock([builtin], held, state), {}, {});
  // Let the answer arrive before the clock runs out.
  await new Promise(setImmediate);
  t.mock.timers.tick(30000);
  const end = await reading.catch((e) => e);
  assert.equal(end.exitCode, 75);
  assert.match(end.message, /^Claude Code did not finish \/usage in 30 seconds\. /);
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

test("a report without rate limits is no evidence of a missing plan", async () => {
  const data = events();
  delete data[1].usage_report.rate_limits;
  await assert.rejects(
    collect(mock([builtin], data, {}), {}, {}),
    (err) => err.constructor === Error,
  );
});

test("a malformed usage report is no evidence of a missing plan", async () => {
  for (const bad of [false, 0, "", 1, "none", []]) {
    const data = events();
    data[1].usage_report = bad;
    await assert.rejects(
      collect(mock([builtin], data, {}), {}, {}),
      (err) => err.constructor === Error,
    );
  }
  const data = events();
  data[1].usage_report = null;
  const end = await collect(mock([builtin], data, {}), {}, {}).catch((e) => e);
  assert.deepEqual([end.constructor.name, end.exitCode], ["Told", undefined]);
  assert.match(end.message, /claude auth login/);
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
  const own = "--limit claude=CALLS/TIME in place of its --track, or change pool.json";
  for (const step of [...steps, own, "docs/usage.md#limits-of-your-own"]) {
    assert.ok(none.includes(step), none);
  }
  assert.equal(await why((e) => (e.usage_report.rate_limits = null)), none);
  assert.equal(await why(() => {}, {}, []), none);
  const paid = await why((e) => (e.usage_report.rate_limits.extra_usage.is_enabled = true));
  assert.match(paid, /extra usage is switched on/);
  assert.match(paid, /Switch it off.*spool usage --refresh --collector claude\./);
  const plan = (...limits) => (e) => (e.usage_report.rate_limits.limits = limits);
  assert.equal(await why(plan()), none);
  assert.match(await why(plan(week, short)), /Start over in a new folder with spool init\./);
  assert.match(await why(plan(week), { fable: true }), /without fable\./);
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

test("a pool that knows both limits takes a plan with only one, an older pool not the other way", () => {
  const two = report([week, short]);
  assert.throws(() => observation(two, {}, 1));
  assert.throws(() => observation(two, { dual: true, fable: true }, 1));
  const both = observation(two, { dual: true }, 1);
  assert.equal(both.windows["claude-short"].remaining_bps, 0);
  assert.equal(both.absent_windows, undefined);
  const one = observation(report(), { dual: true }, 1);
  assert.deepEqual(Object.keys(one.windows), ["claude-week"]);
  assert.deepEqual(one.absent_windows, ["claude-short"]);
  assert.equal(observation(report(), {}, 1).absent_windows, undefined);
});

test("validate all limits before advising a new pool", () => {
  assert.throws(
    () => observation(report([short, week]), {}, 1),
    (err) => err.constructor.name === "Told" && /spool init/.test(err.message),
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

test("read the kind of each usage limit only once", () => {
  const reads = [0, 0, 0];
  const limits = [week, short, scoped].map((row, i) => ({
    ...row,
    get kind() {
      reads[i]++;
      return row.kind;
    },
  }));
  const sample = observation(report(limits), { dual: true, fable: true }, 1);
  assert.deepEqual(Object.keys(sample.windows), ["claude-week", "claude-short", "fable"]);
  assert.deepEqual(reads, [1, 1, 1]);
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

test("read extra usage and the limits list once while validating a report", () => {
  const reads = { extra: 0, enabled: 0, limits: 0 };
  const base = report([week]);
  const observed = observation(
    {
      ...base,
      rate_limits: {
        get extra_usage() {
          reads.extra++;
          return {
            get is_enabled() {
              reads.enabled++;
              return false;
            },
          };
        },
        get limits() {
          reads.limits++;
          return [week];
        },
      },
    },
    {},
    1,
  );
  assert.equal(observed.windows["claude-week"].remaining_bps, 3998);
  assert.deepEqual(reads, { extra: 1, enabled: 1, limits: 1 });

  let enabledReads = 0;
  assert.throws(
    () =>
      observation(
        {
          ...base,
          rate_limits: {
            extra_usage: {
              get is_enabled() {
                enabledReads++;
                return enabledReads === 1 ? undefined : false;
              },
            },
            limits: [week],
          },
        },
        {},
        1,
      ),
    (err) => err.constructor === Error,
  );
  assert.equal(enabledReads, 1);

  let limitReads = 0;
  const swapped = observation(
    {
      ...base,
      rate_limits: {
        extra_usage: { is_enabled: false },
        get limits() {
          limitReads++;
          return limitReads === 1 ? [week] : [short];
        },
      },
    },
    {},
    1,
  );
  assert.equal(swapped.windows["claude-week"].remaining_bps, 3998);
  assert.equal(limitReads, 1);

  let paidLimitReads = 0;
  assert.throws(
    () =>
      observation(
        {
          ...base,
          rate_limits: {
            extra_usage: { is_enabled: true },
            get limits() {
              paidLimitReads++;
              return [week];
            },
          },
        },
        {},
        1,
      ),
    /extra usage is switched on/,
  );
  assert.equal(paidLimitReads, 0);
});

test("every exact hundredth of a percent leaves the expected whole basis points", (t) => {
  const conversions = t.mock.method(globalThis, "BigInt");
  for (let used = 0; used <= 10000; used++) {
    const percent = used / 100;
    assert.equal(weeklyReading({ percent }).remaining_bps, 10000 - used, String(percent));
  }
  assert.equal(conversions.mock.callCount(), 0);
});

test("round down even at the smallest decimal and exponent boundaries", () => {
  for (const [percent, remaining] of [
    [-0, 10000],
    [Number.MIN_VALUE, 9999],
    [1e-15, 9999],
    [1.235e-7, 9999],
    [0.009999999999999998, 9999],
    [0.010000000000000002, 9998],
    [0.35000000000000003, 9964], // Multiplying by 100 rounds this to 35.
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
  const full = { remaining_bps: 10000, reset_at: 1300, unbegun: true };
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

test("scan each model name once and rewrite only a target that is given", async () => {
  const rows = [
    { value: "opus", resolvedModel: "claude-opus-5-6" },
    { value: "claude-opus-5-6" },
    { value: "claude-sonnet-5-5[1m]", supportedEffortLevels: ["low"] },
    { value: "other-1" },
    { value: "default", resolvedModel: "claude-opus-5-6" },
    { value: "haiku" },
  ];
  const replace = String.prototype.replace;
  const exec = RegExp.prototype.exec;
  let rewrites = 0;
  let scans = 0;
  String.prototype.replace = function (...args) {
    rewrites++;
    return replace.apply(this, args);
  };
  RegExp.prototype.exec = function (...args) {
    if (this.source.startsWith("^claude-(")) scans++;
    return exec.apply(this, args);
  };
  let sample;
  try {
    sample = await collect(mock([builtin], events(), {}, rows), { names: true }, {});
  } finally {
    String.prototype.replace = replace;
    RegExp.prototype.exec = exec;
  }
  assert.deepEqual(Object.keys(sample.models.claude), [
    "opus",
    "default",
    "claude-opus-5-6",
    "claude-sonnet-5-5",
  ]);
  // Once per name, and once more for each of the two targets that are given.
  assert.equal(rewrites, rows.length + 2);
  // The three names that are not aliases and the two given targets. An alias
  // is never scanned, and a name without a target is not scanned again.
  assert.equal(scans, 5);
});

test("a user with no entry in the password file still gets a reading", (t) => {
  const root = mkdtempSync(join(tmpdir(), "spool-user-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const sdk = join(root, "node_modules", "@anthropic-ai", "claude-agent-sdk");
  mkdirSync(sdk, { recursive: true });
  copyFileSync(new URL("./read.mjs", import.meta.url), join(root, "read.mjs"));
  writeFileSync(join(sdk, "package.json"), JSON.stringify({ type: "module", main: "read.mjs" }));
  const win = process.platform === "win32";
  writeFileSync(join(root, win ? "claude.exe" : "claude"), "", { mode: 0o700 });
  const env = { PATH: root, HOME: root, TMPDIR: root, TEMP: root };
  if (win) Object.assign(env, { USERPROFILE: root, SYSTEMROOT: process.env.SYSTEMROOT });
  let name;
  try {
    name = userInfo().username;
  } catch {}
  const noUser =
    "data:text/javascript,import os from 'node:os';" +
    "import {syncBuiltinESMExports} from 'node:module';" +
    "os.userInfo=()=>{throw Object.assign(new Error('PRIVATE'),{code:'ENOENT'})};" +
    "syncBuiltinESMExports()";
  // Without the name the reading must go on, and USER must not be made up.
  for (const broken of [false, true]) {
    writeFileSync(join(sdk, "read.mjs"), `
      export function query({prompt, options}) {
        if (options.env.USER !== ${JSON.stringify(broken ? undefined : name)}) throw new Error("user");
        return {
          async supportedCommands() { return ${JSON.stringify([builtin])} },
          async *[Symbol.asyncIterator]() { await prompt.next(); yield* ${JSON.stringify(events())} },
          close() {},
        };
      }
    `);
    const end = spawnSync(
      process.execPath,
      [...(broken ? ["--import", noUser] : []), join(root, "read.mjs")],
      { cwd: root, env, timeout: 5000, encoding: "utf8" },
    );
    assert.equal(end.status, 0, end.stdout + end.stderr);
    assert.equal(JSON.parse(end.stdout).windows["claude-week"].remaining_bps, 3998);
    assert.ok(!(end.stdout + end.stderr).includes("PRIVATE"));
  }
});
