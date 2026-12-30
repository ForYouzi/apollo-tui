import { afterEach, beforeEach, expect, test } from "bun:test";
import { installed, mockApc, type Told } from "../testing";

const originalArgv = process.argv;
afterEach(() => { process.argv = originalArgv; });

const apc = mockApc();
const requests: Told[] = apc.all;
let importCounter = 0;

beforeEach(() => {
  apc.reset();
  process.argv = ["bun", "/$bunfs/root/src/index.js", "run"];
});

async function loadPlugin() {
  importCounter += 1;
  const { ApolloAgentStatePlugin } = await import(`${installed("opencode/apollo-agent-state.js")}?test=${importCounter}`);
  const plugin = await ApolloAgentStatePlugin();
  return withSettledReports(plugin);
}

// The hooks do not wait for their reports, so the tests let them run after each call.
function withSettledReports<T extends object>(hooks: T): T {
  return Object.fromEntries(Object.entries(hooks).map(([name, hook]) => [name, async (input: unknown) => {
    await hook(input);
    await settle();
  }])) as T;
}

/** Lets every report that has been queued run. */
const settle = () => new Promise((resolve) => setTimeout(resolve, 5));

const status = (sessionID: string, type: string) =>
  ({ event: { type: "session.status", properties: { sessionID, status: { type } } } });
const updated = (sessionID: string) => ({ event: { type: "session.updated", properties: { sessionID } } });

test("tells one thing after the other", async () => {
  apc.hold = true;
  const plugin = await loadPlugin();
  await plugin.event(status("root-session", "busy"));
  await plugin.event(status("root-session", "idle"));
  // The conversation comes first. A state that waits gives way to a newer one.
  expect(apc.held).toHaveLength(1);
  apc.hold = false;
  apc.held[0]?.();
  await settle();
  expect(requests).toMatchObject([{ conversation: "root-session" }, { state: "idle", conversation: "root-session" }]);
});

test("tells only the newest state and each conversation once of all that wait", async () => {
  apc.hold = true;
  const plugin = await loadPlugin();
  await plugin["chat.message"]({ sessionID: "root-session" });
  for (let turn = 0; turn < 3; turn += 1) {
    await plugin.event(updated("replacement-session"));
    await plugin.event({ event: { type: "permission.asked", properties: { sessionID: "replacement-session" } } });
    await plugin.event({ event: { type: "permission.replied", properties: { sessionID: "replacement-session" } } });
  }
  apc.hold = false;
  apc.held[0]?.();
  await settle();
  expect(requests.map(({ state, conversation }) => state ?? conversation)).toEqual(["root-session", "replacement-session", "working"]);
});

test("a message does not wait for its report", async () => {
  apc.hold = true;
  const plugin = await loadPlugin();
  await plugin["chat.message"]({ sessionID: "root-session" });
  expect(apc.held).toHaveLength(1);
});

test("a conversation is told once", async () => {
  const plugin = await loadPlugin();
  await plugin.event(status("root-session", "busy"));
  await plugin.event(updated("root-session"));
  await plugin.event(updated("replacement-session"));
  expect(requests.map(({ state, conversation }) => state ?? conversation)).toEqual(["root-session", "working", "replacement-session"]);
});

test("a message in another root session is about that one", async () => {
  const plugin = await loadPlugin();
  await plugin["chat.message"]({ sessionID: "visible-session" });
  await plugin["chat.message"]({ sessionID: "attached-client-session" });
  expect(states()).toEqual(["working", "working"]);
  expect(conversations()).toEqual(["visible-session", "attached-client-session"]);
});

test("does not classify server-global root creation as a local selection", async () => {
  const plugin = await loadPlugin();
  await plugin.event({ event: { type: "session.created", properties: { sessionID: "attached-session" } } });
  await plugin.event(updated("attached-session"));
  expect(requests).toEqual([]);
  await plugin["chat.message"]({ sessionID: "attached-session" });
  expect(states()).toEqual(["working"]);
  expect(conversations()).toEqual(["attached-session"]);
});

test("reports retry status as working", async () => {
  const plugin = await loadPlugin();

  await plugin.event({
    event: {
      type: "session.status",
      properties: { sessionID: "root-session", status: { type: "retry" } },
    },
  });

  expect(states()).toEqual(["working"]);
  expect(conversations()).toEqual(["root-session"]);
});

test("reports child prompts without replacing the root session", async () => {
  const plugin = await loadPlugin();

  await plugin.event({
    event: {
      type: "session.created",
      properties: {
        info: { id: "child-session", parentID: "root-session" },
      },
    },
  });

  for (const type of ["permission.asked", "question.asked"]) {
    await plugin.event({ event: { type, properties: { sessionID: "child-session" } } });
  }
  for (const type of ["permission.replied", "question.replied", "question.rejected"]) {
    await plugin.event({ event: { type, properties: { sessionID: "child-session" } } });
  }

  expect(states()).toEqual([
    "blocked",
    "blocked",
    "working",
    "working",
    "working",
  ]);
  expect(conversations()).toEqual([
    "root-session",
    "root-session",
    "root-session",
    "root-session",
    "root-session",
  ]);
});

test("routes nested child prompts to their own root, not the last active root", async () => {
  const plugin = await loadPlugin();
  for (const info of [
    { id: "child-session", parentID: "root-session" },
    { id: "nested-session", parentID: "child-session" },
  ]) {
    await plugin.event({ event: { type: "session.created", properties: { info } } });
  }
  await plugin["chat.message"]({ sessionID: "other-root" });
  await plugin.event({
    event: { type: "permission.asked", properties: { sessionID: "nested-session" } },
  });
  await plugin.event({
    event: { type: "permission.replied", properties: { sessionID: "nested-session" } },
  });
  await plugin.event({
    event: { type: "session.idle", properties: { sessionID: "nested-session" } },
  });
  await plugin["chat.message"]({ sessionID: "nested-session" });

  expect(states()).toEqual(["working", "blocked", "working"]);
  expect(conversations()).toEqual([
    "other-root",
    "root-session",
    "root-session",
  ]);
});

test("only local run and Mini own server lifecycle, never shared servers or TUI workers", async () => {
  for (const args of [
    ["run"], ["run", "--session", "existing"], ["--mini"], ["--mini", "--session", "existing"],
    ["--print-logs", "--log-level", "DEBUG", "run"], ["run", "--", "--attach"],
  ]) {
    process.argv = ["bun", "/$bunfs/root/src/index.js", ...args];
    expect((await loadPlugin()).event).toBeFunction();
  }
  for (const args of [
    [], ["--session", "existing"], ["serve"], ["web"], ["attach", "http://localhost:4096"],
    ["run", "--attach", "http://localhost:4096"], ["--mini", "--attach=http://localhost:4096"],
    ["serve", "--", "--mini"],
  ]) {
    process.argv = ["bun", "/$bunfs/root/src/index.js", ...args];
    expect(await loadPlugin()).toEqual({});
  }
  process.argv = ["bun", "/$bunfs/root/src/cli/tui/worker.js"];
  expect(await loadPlugin()).toEqual({});
  expect(requests).toHaveLength(0);
});

test("dual server entrypoint keeps V1 hooks and never reports from the V2 shared server", async () => {
  const module = await import(`${installed("opencode/apollo-agent-state.js")}?test=${++importCounter}`);
  expect(module.default.server).toBe(module.ApolloAgentStatePlugin);
  expect(await module.default.setup({})).toBeUndefined();
  expect(requests).toHaveLength(0);
  const hooks = withSettledReports(await module.default.server());
  await hooks["chat.message"]({ sessionID: "v1-root" });
  expect(states()).toEqual(["working"]);
});

/** The states, each with the conversation it is about. */
const about = () => requests.filter(({ state }) => state);
const states = () => about().map(({ state }) => state);
const conversations = () => about().map(({ conversation }) => conversation);
