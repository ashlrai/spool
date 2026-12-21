import test from "node:test";
import assert from "node:assert/strict";
import { collect, observation } from "./read.mjs";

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
const tools = { tools: [], mcp_servers: [], plugins: [] };
const events = () => [
  { type: "system", subtype: "init", session_id: "s", ...tools },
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

function mock(commands, data, state) {
  return ({ prompt, options }) => {
    assert.deepEqual(options.tools, []);
    assert.equal(options.persistSession, false);
    assert.equal(options.strictMcpConfig, true);
    const first = prompt.next();
    first.then((r) => {
      if (!r.done) state.sent = r.value.message.content;
    });
    return {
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

test("reject mixed sessions, tools, credit fallback and any model execution", async () => {
  for (const edit of [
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
      e[2].duration_api_ms = 1;
    },
    (e) => e.pop(),
  ]) {
    const data = structuredClone(events());
    edit(data);
    await assert.rejects(collect(mock([builtin], data, {}), {}, {}));
  }
});

test("an unexpected session window blocks the weekly profile, dual requires both", () => {
  assert.deepEqual(Object.keys(observation(report(), {}, 1).windows), ["claude-week"]);
  const two = report([week, short]);
  assert.throws(() => observation(two, {}, 1));
  assert.throws(() => observation(report(), { dual: true }, 1));
  assert.throws(() => observation(two, { dual: true, fable: true }, 1));
  assert.equal(observation(two, { dual: true }, 1).windows["claude-short"].remaining_bps, 0);
});

function weeklyReading(fields, now = 1) {
  return observation(report([{ ...week, ...fields }]), {}, now).windows["claude-week"];
}

test("every exact hundredth of a percent leaves the expected whole basis points", () => {
  for (let used = 0; used <= 10000; used++) {
    const percent = used / 100;
    assert.equal(weeklyReading({ percent }).remaining_bps, 10000 - used, String(percent));
  }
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
