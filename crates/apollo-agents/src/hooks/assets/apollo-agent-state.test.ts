import { afterEach, expect, test } from "bun:test";
import { fakeApc, installed, waitFor as ready } from "./testing";

const originalEnvironment = {
  APOLLO_OMP_IDLE_DEBOUNCE_MS: process.env.APOLLO_OMP_IDLE_DEBOUNCE_MS,
  APC_TERMINAL_ID: process.env.APC_TERMINAL_ID,
  PATH: process.env.PATH,
  OMPCODE: process.env.OMPCODE,
};

let apc: ReturnType<typeof fakeApc> | undefined;
let importCounter = 0;

afterEach(() => {
  apc?.remove();
  apc = undefined;
  for (const [name, value] of Object.entries(originalEnvironment)) {
    if (value === undefined) {
      delete process.env[name];
    } else {
      process.env[name] = value;
    }
  }
});

const integrations = [
  { name: "Pi", modulePath: "./pi/apollo-agent-state.ts" },
  { name: "Oh My Pi", modulePath: "./omp/apollo-agent-state.ts" },
] as const;

function importFresh(modulePath: string) {
  importCounter += 1;
  return import(`${installed(modulePath)}?test=${importCounter}`);
}

type Handler = (event: unknown, context: unknown) => unknown;

function createExtensionHarness() {
  const handlers = new Map<string, Handler>();
  const eventHandlers = new Map<string, Handler>();
  return {
    handlers,
    eventHandlers,
    pi: {
      on(event: string, handler: Handler) {
        handlers.set(event, handler);
      },
      events: {
        on(event: string, handler: Handler) {
          eventHandlers.set(event, handler);
          return () => {};
        },
      },
    },
  };
}

function startFakeApc() {
  apc = fakeApc();
  process.env.FAKE_AGENT = apc.env.FAKE_AGENT;
  // Tests may run inside an OMP shell; nested-session cases opt in explicitly.
  delete process.env.OMPCODE;
  process.env.PATH = apc.env.PATH;
  process.env.APC_TERMINAL_ID = apc.env.APC_TERMINAL_ID;
  return apc;
}

for (const integration of integrations) {
  test(`${integration.name} reload preserves working state when the agent is active`, async () => {
    const apc = startFakeApc();
    const { handlers, pi } = createExtensionHarness();

    const { default: install } = await importFresh(integration.modulePath);
    install(pi);

    const sessionStart = handlers.get("session_start");
    expect(sessionStart).toBeDefined();
    await sessionStart?.(
      { reason: "reload" },
      {
        hasUI: true,
        mode: "tui",
        isIdle: () => false,
        sessionManager: {
          getSessionFile: () => undefined,
          getSessionId: () => undefined,
        },
      },
    );

    await waitFor(() => states(apc).length === 1);
    expect(states(apc)).toEqual(["working"]);
  });
}

test("OMP ignores nested sessions launched inside another OMP shell", async () => {
  const apc = startFakeApc();
  process.env.OMPCODE = "1";
  const { handlers, pi } = createExtensionHarness();

  const { default: install } = await importFresh("./omp/apollo-agent-state.ts");
  install(pi);

  // OMP sets OMPCODE on every shell it spawns. A nested `omp` inherits it and
  // must not claim the pane's session for its short-lived conversation.
  expect(handlers.size).toBe(0);
  await handlers.get("session_start")?.(
    { reason: "startup" },
    {
      hasUI: true,
      isIdle: () => true,
      sessionManager: {
        getSessionFile: () => "/tmp/omp-nested.jsonl",
        getSessionId: () => "omp-nested",
      },
    },
  );
  await Bun.sleep(100);

  expect(apc.started()).toBe(0);
});

test("OMP accepts POSIX and Windows session paths", async () => {
  const { isAbsoluteSessionPath } = await importFresh("./omp/apollo-agent-state.ts");

  expect(isAbsoluteSessionPath("/tmp/omp-session.jsonl")).toBe(true);
  expect(isAbsoluteSessionPath("C:\\Users\\User\\.omp\\agent\\sessions\\omp-session.jsonl")).toBe(
    true,
  );
  expect(isAbsoluteSessionPath("C:/Users/User/.omp/agent/sessions/omp-session.jsonl")).toBe(true);
  expect(isAbsoluteSessionPath("relative/omp-session.jsonl")).toBe(false);
});

test("Pi reports a Windows session path", async () => {
  const apc = startFakeApc();
  const { handlers, pi } = createExtensionHarness();
  const { default: install } = await importFresh("./pi/apollo-agent-state.ts");
  install(pi);

  const sessionPath = "C:\\Users\\User\\.pi\\agent\\sessions\\pi-session.jsonl";
  await handlers.get("session_start")?.(
    { reason: "startup" },
    {
      ...piContext(() => true),
      sessionManager: {
        getSessionFile: () => sessionPath,
        getSessionId: () => "pi-session",
      },
    },
  );
  await waitFor(() => apc.told().length === 2);

  expect(apc.told()).toMatchObject([{ conversation: sessionPath }, { state: "idle" }]);
});

test("Pi reports idle only after the agent settles", async () => {
  const apc = startFakeApc();
  const { handlers, pi } = createExtensionHarness();
  const { default: install } = await importFresh("./pi/apollo-agent-state.ts");
  install(pi);

  expect(completionHandlers(handlers)).toEqual(["agent_settled"]);
  let idle = true;
  const context = piContext(() => idle);
  await handlers.get("session_start")?.({ reason: "startup" }, context);
  await waitFor(() => states(apc).length === 1);

  idle = false;
  handlers.get("agent_start")?.({}, context);
  await waitFor(() => states(apc).length === 2);
  expect(states(apc)).toEqual(["idle", "working"]);
  expect(handlers.has("agent_end")).toBe(false);

  const reportsBeforeStaleSettlement = apc.started();
  handlers.get("agent_settled")?.({}, context);
  await Bun.sleep(100);
  expect(apc.started()).toBe(reportsBeforeStaleSettlement);
  expect(states(apc)).toEqual(["idle", "working"]);

  idle = true;
  handlers.get("agent_settled")?.({}, context);
  await waitFor(() => states(apc).length === 3);
  expect(states(apc)).toEqual(["idle", "working", "idle"]);
});

test("Pi ignores RPC sessions even when UI APIs are available", async () => {
  const apc = startFakeApc();
  const { handlers, pi } = createExtensionHarness();
  const { default: install } = await importFresh("./pi/apollo-agent-state.ts");
  install(pi);

  const context = {
    ...piContext(() => true),
    hasUI: true,
    mode: "rpc",
  };
  await handlers.get("session_start")?.({ reason: "startup" }, context);
  handlers.get("agent_start")?.({}, context);
  handlers.get("agent_settled")?.({}, context);
  await Bun.sleep(100);

  expect(apc.started()).toBe(0);
});

test("Pi settlement preserves explicit blocked-state precedence", async () => {
  const apc = startFakeApc();
  const { eventHandlers, handlers, pi } = createExtensionHarness();
  const { default: install } = await importFresh("./pi/apollo-agent-state.ts");
  install(pi);

  let idle = true;
  const context = piContext(() => idle);
  await handlers.get("session_start")?.({ reason: "startup" }, context);
  await waitFor(() => states(apc).length === 1);
  idle = false;
  handlers.get("agent_start")?.({}, context);
  await waitFor(() => states(apc).length === 2);
  eventHandlers.get("apollo:blocked")?.({ active: true, label: "approval" }, context);
  await waitFor(() => states(apc).length === 3);

  idle = true;
  handlers.get("agent_settled")?.({}, context);
  await Bun.sleep(100);
  expect(states(apc)).toEqual(["idle", "working", "blocked"]);

  eventHandlers.get("apollo:blocked")?.({ active: false }, context);
  await waitFor(() => states(apc).length === 4);
  expect(states(apc)).toEqual(["idle", "working", "blocked", "idle"]);
});

test("Pi reports the conversation that replaces another", async () => {
  const apc = startFakeApc();
  const { handlers, pi } = createExtensionHarness();

  const { default: install } = await importFresh("./pi/apollo-agent-state.ts");
  install(pi);

  const sessionStart = handlers.get("session_start");
  expect(sessionStart).toBeDefined();
  await sessionStart?.(
    { reason: "new" },
    {
      hasUI: true,
      mode: "tui",
      isIdle: () => true,
      sessionManager: {
        getSessionFile: () => "/tmp/pi-new.jsonl",
        getSessionId: () => "pi-new",
      },
    },
  );

  await waitFor(() => apc.told().length === 2);
  expect(apc.told()[0]?.conversation).toBe("/tmp/pi-new.jsonl");
});

for (const integration of integrations) {
  test(`${integration.name} reports one after the other, and only the newest waiting state`, async () => {
    const apc = startFakeApc();
    process.env.APOLLO_OMP_IDLE_DEBOUNCE_MS = "0";
    const { eventHandlers, handlers, pi } = createExtensionHarness();
    const { default: install } = await importFresh(integration.modulePath);
    install(pi);

    const context = {
      ...piContext(() => true),
      sessionManager: { getSessionFile: () => undefined, getSessionId: () => "session-1" },
    };
    // Apollo has not taken the session when the states follow.
    handlers.get("session_start")?.({ reason: "startup" }, context);
    for (const active of [true, false, true]) eventHandlers.get("apollo:blocked")?.({ active, label: "approval" });

    await waitFor(() => apc.told().length === 2);
    await Bun.sleep(100);
    expect(apc.told()).toMatchObject([{ conversation: "session-1" }, { state: "blocked", message: "approval" }]);
  });

  test(`${integration.name} tells a conversation once`, async () => {
    const apc = startFakeApc();
    const { handlers, pi } = createExtensionHarness();
    const { default: install } = await importFresh(integration.modulePath);
    install(pi);

    let idle = true;
    const context = {
      ...piContext(() => idle),
      sessionManager: { getSessionFile: () => undefined, getSessionId: () => "session-1" },
    };
    handlers.get("session_start")?.({ reason: "startup" }, context);
    await waitFor(() => states(apc).length === 1);
    idle = false;
    handlers.get("agent_start")?.({}, context);
    await waitFor(() => states(apc).length === 2);
    expect(apc.told().map(({ state, conversation }) => state ?? conversation)).toEqual(["session-1", "idle", "working"]);
  });

  test(`${integration.name} tries a failed report once more before the next one`, async () => {
    const apc = startFakeApc();
    apc.set("fail-once");
    const { handlers, eventHandlers, pi } = createExtensionHarness();
    const { default: install } = await importFresh(integration.modulePath);
    install(pi);

    handlers.get("session_start")?.({ reason: "startup" }, piContext(() => false));
    eventHandlers.get("apollo:blocked")?.({ active: true });

    await waitFor(() => apc.told().length === 3);
    expect(states(apc)).toEqual(["working", "working", "blocked"]);
  });
}

test("Oh My Pi keeps working when a turn ends with a scheduled continuation", async () => {
  const apc = startFakeApc();
  process.env.APOLLO_OMP_IDLE_DEBOUNCE_MS = "0";
  const { handlers, pi } = createExtensionHarness();

  const { default: install } = await importFresh("./omp/apollo-agent-state.ts");
  install(pi);

  let idle = true;
  const context = {
    hasUI: true,
    isIdle: () => idle,
    sessionManager: {
      getSessionFile: () => undefined,
      getSessionId: () => undefined,
    },
  };

  handlers.get("session_start")?.({ reason: "startup" }, context);
  await waitFor(() => states(apc).length === 1);

  idle = false;
  handlers.get("agent_start")?.({}, context);
  await waitFor(() => states(apc).length === 2);
  expect(states(apc)).toEqual(["idle", "working"]);

  // OMP already scheduled an automatic continuation, so this loop end is not a
  // user-visible settle and must not publish idle. See issue #2851.
  handlers.get("agent_end")?.({ messages: [], willContinue: true }, context);
  await Bun.sleep(100);
  expect(states(apc)).toEqual(["idle", "working"]);

  // The real terminal end still settles the pane.
  idle = true;
  handlers.get("agent_end")?.({ messages: [] }, context);
  await waitFor(() => states(apc).length === 3);
  expect(states(apc)).toEqual(["idle", "working", "idle"]);
});

function completionHandlers(handlers: Map<string, Handler>): string[] {
  return ["agent_end", "agent_settled"].filter((event) => handlers.has(event));
}

function piContext(isIdle: () => boolean) {
  return {
    hasUI: true,
    mode: "tui",
    isIdle,
    sessionManager: {
      getSessionFile: () => undefined,
      getSessionId: () => undefined,
    },
  };
}

function states(apc: ReturnType<typeof fakeApc>): Array<string | undefined> {
  return apc.told().filter(({ state }) => state).map(({ state }) => state);
}

async function waitFor(predicate: () => boolean): Promise<void> {
  expect(await ready(predicate)).toBe(true);
}
