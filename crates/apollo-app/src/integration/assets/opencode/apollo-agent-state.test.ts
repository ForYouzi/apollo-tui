import { afterEach, beforeEach, expect, mock, test } from "bun:test";
import { parseReport, type Report } from "../fake-apollo";

const originalArgv = process.argv;
afterEach(() => { process.argv = originalArgv; });

const requests: Report[] = [];
const children: FakeChild[] = [];
let autoExit = true;
let importCounter = 0;

type FakeChild = {
  exit: (code?: number) => void;
};

mock.module("node:child_process", () => ({
  spawn(_program: string, args: string[]) {
    requests.push(parseReport(args));
    const handlers = new Map<string, (code: number) => void>();
    const exit = (code = 0) => handlers.get("exit")?.(code);
    children.push({ exit });
    if (autoExit) queueMicrotask(exit);
    return {
      on(event: string, handler: (code: number) => void) {
        handlers.set(event, handler);
      },
      kill() {},
      unref() {},
    };
  },
}));

beforeEach(() => {
  requests.length = 0;
  children.length = 0;
  autoExit = true;
  process.argv = ["bun", "/$bunfs/root/src/index.js", "run"];
  process.env.APOLLO_ENV = "1";
  process.env.APOLLO_PANE_ID = "test:p1";
});

async function loadPlugin() {
  importCounter += 1;
  const { ApolloAgentStatePlugin } = await import(`./apollo-agent-state.js?test=${importCounter}`);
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
const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

test("serializes lifecycle reports", async () => {
  autoExit = false;
  const plugin = await loadPlugin();
  const status = (type: string) => plugin.event({
    event: { type: "session.status", properties: { sessionID: "root-session", status: { type } } },
  });
  await status("busy");
  await status("idle");
  await settle();
  expect(children).toHaveLength(1);

  children[0]?.exit();
  await settle();
  expect(children).toHaveLength(2);

  expect(requests.map(requestState)).toEqual(["working", "idle"]);
  const sequences = requests.map(({ options }) => Number(options.seq));
  expect(sequences[1]).toBe(sequences[0]! + 1);
});

test("sends only the newest state and one session of all that wait", async () => {
  autoExit = false;
  const plugin = await loadPlugin();
  await plugin["chat.message"]({ sessionID: "root-session" });
  for (let turn = 0; turn < 3; turn += 1) {
    await plugin.event({ event: { type: "session.updated", properties: { sessionID: "replacement-session" } } });
    await plugin.event({ event: { type: "permission.asked", properties: { sessionID: "root-session" } } });
    await plugin.event({ event: { type: "permission.replied", properties: { sessionID: "root-session" } } });
  }
  autoExit = true;
  children[0]?.exit();
  await settle();

  expect(requests.map(({ command }) => command)).toEqual(["report-agent", "report-agent-session", "report-agent"]);
  expect(requests.map(requestState)).toEqual(["working", undefined, "working"]);
});

test("a message does not wait for its report", async () => {
  autoExit = false;
  const plugin = await loadPlugin();
  await plugin["chat.message"]({ sessionID: "root-session" });
  expect(children).toHaveLength(1);
});

test("suppresses redundant same-session updates", async () => {
  const plugin = await loadPlugin();

  await plugin.event({
    event: {
      type: "session.status",
      properties: { sessionID: "root-session", status: { type: "busy" } },
    },
  });
  await plugin.event({
    event: { type: "session.updated", properties: { sessionID: "root-session" } },
  });
  await plugin.event({
    event: { type: "session.updated", properties: { sessionID: "replacement-session" } },
  });

  expect(requests.map(requestMethod)).toEqual([
    "report-agent",
    "report-agent-session",
  ]);
  expect(requests.map(requestSessionID)).toEqual(["root-session", "replacement-session"]);
});

test("does not classify server activity in another root session as a selection", async () => {
  const plugin = await loadPlugin();

  await plugin["chat.message"]({ sessionID: "visible-session" });
  await plugin["chat.message"]({ sessionID: "attached-client-session" });

  expect(requests.map(requestMethod)).toEqual([
    "report-agent",
    "report-agent",
  ]);
  expect(requests.map(requestSessionID)).toEqual([
    "visible-session",
    "attached-client-session",
  ]);
});

test("does not classify server-global root creation as a local selection", async () => {
  const plugin = await loadPlugin();

  await plugin.event({
    event: { type: "session.created", properties: { sessionID: "attached-session" } },
  });
  await plugin.event({
    event: { type: "session.updated", properties: { sessionID: "attached-session" } },
  });
  await plugin["chat.message"]({ sessionID: "attached-session" });

  expect(requests.map(requestMethod)).toEqual(["report-agent"]);
  expect(requests.map(requestSessionID)).toEqual(["attached-session"]);
});

test("reports retry status as working", async () => {
  const plugin = await loadPlugin();

  await plugin.event({
    event: {
      type: "session.status",
      properties: { sessionID: "root-session", status: { type: "retry" } },
    },
  });

  expect(requests.map(requestMethod)).toEqual(["report-agent"]);
  expect(requests.map(requestState)).toEqual(["working"]);
  expect(requests.map(requestSessionID)).toEqual(["root-session"]);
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

  expect(requests.map(requestState)).toEqual([
    "blocked",
    "blocked",
    "working",
    "working",
    "working",
  ]);
  expect(requests.map(requestSessionID)).toEqual([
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

  expect(requests.map(requestState)).toEqual(["working", "blocked", "working"]);
  expect(requests.map(requestSessionID)).toEqual([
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

function requestMethod(request: Report): string {
  return request.command;
}

test("dual server entrypoint keeps V1 hooks and never reports from the V2 shared server", async () => {
  const module = await import(`./apollo-agent-state.js?test=${++importCounter}`);
  expect(module.default.server).toBe(module.ApolloAgentStatePlugin);
  expect(await module.default.setup({})).toBeUndefined();
  expect(requests).toHaveLength(0);
  const hooks = withSettledReports(await module.default.server());
  await hooks["chat.message"]({ sessionID: "v1-root" });
  expect(requests.map(requestState)).toEqual(["working"]);
});

function requestState(request: Report): string | undefined {
  return request.options.state;
}

function requestSessionID(request: Report): string | undefined {
  return request.options["agent-session-id"];
}
