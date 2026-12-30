// Runs one plugin the way its agent does. For tests only.
// Usage: bun plugin-driver.ts <target> <file with the recorded calls>
import { existsSync, readFileSync } from "node:fs";
import { installed, waitFor } from "./testing";

const [target, calls] = process.argv.slice(2);
let expected = 0;

// Waits until apc was called this often for the step, so that no state replaces a waiting one. A
// conversation takes two calls. Without a file of calls the steps follow each other at once.
async function step(calledFor: number, act: () => unknown) {
  await act();
  expected += calledFor;
  if (!calls) return;
  const count = () => (existsSync(calls) ? readFileSync(calls, "utf8").split("\x1e").length - 1 : 0);
  if (!(await waitFor(() => count() >= expected))) throw new Error(`${target}: report ${expected} is missing`);
}

async function extension(path: string) {
  const handlers = new Map<string, (event: unknown, context: unknown) => unknown>();
  const events = new Map<string, (event: unknown) => unknown>();
  const { default: install } = await import(path);
  install({
    on: (name: string, handler: never) => handlers.set(name, handler),
    events: { on: (name: string, handler: never) => events.set(name, handler) },
  });
  let idle = true;
  const context = {
    hasUI: true,
    mode: "tui",
    isIdle: () => idle,
    sessionManager: { getSessionFile: () => process.env.FAKE_CONVERSATION ?? `/tmp/${target}.jsonl`, getSessionId: () => "unused" },
  };
  const emit = (name: string, event: object = {}) => handlers.get(name)?.(event, context);
  await step(3, () => emit("session_start", { reason: "startup" }));
  idle = false;
  await step(1, () => emit("agent_start"));
  await step(1, () => events.get("apollo:blocked")?.({ active: true, label: "-- run it?" }));
  await step(1, () => events.get("apollo:blocked")?.({ active: false }));
  idle = true;
  await step(1, () => emit(target === "pi" ? "agent_settled" : "agent_end", { messages: [] }));
}

async function serverPlugin(path: string, sessionID: string) {
  const { ApolloAgentStatePlugin } = await import(path);
  const plugin = await ApolloAgentStatePlugin();
  const emit = (type: string) => plugin.event?.({ event: { type, properties: { sessionID } } });
  await step(2, () => emit("session.updated"));
  await step(1, () => plugin["chat.message"]?.({ sessionID }));
  await step(1, () => emit("permission.asked"));
  await step(1, () => emit("session.idle"));
}

async function tuiPlugin() {
  const { default: plugin } = await import(installed("opencode/apollo-tui-session.js"));
  let receive: (event: object) => void = () => {};
  const dispose = plugin.setup({
    ui: { router: { current: () => ({ type: "session", sessionID: "opencode-2" }) } },
    data: {
      session: {
        get: (id: string) => ({ id }),
        family: () => [],
        status: () => "idle",
        permission: { list: () => undefined },
        form: { list: () => undefined },
      },
      listen: (handler: typeof receive) => {
        receive = handler;
        return () => {};
      },
    },
  });
  const emit = (type: string, data: object = {}) =>
    receive({ details: { type, data: { sessionID: "opencode-2", ...data } } });
  await step(3, () => {});
  await step(1, () => emit("session.execution.started"));
  await step(1, () => emit("permission.asked", { id: "p" }));
  await step(1, () => emit("permission.replied", { requestID: "p" }));
  await step(1, () => emit("session.execution.succeeded"));
  dispose?.();
}

if (target === "pi" || target === "omp") await extension(installed(`${target}/apollo-agent-state.ts`));
else if (target === "opencode-tui") await tuiPlugin();
else {
  process.argv = [process.argv[0]!, "opencode", "run"];
  await serverPlugin(installed(`${target}/apollo-agent-state.js`), `${target}-1`);
}
