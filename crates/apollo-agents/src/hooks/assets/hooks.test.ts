// Runs every hook with its fixture input against a stand-in for `apc`. The crate runs the same
// inputs against a real core.
import { afterEach, expect, test } from "bun:test";
import { spawn } from "node:child_process";
import { chmodSync, existsSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { basename, join } from "node:path";
import { fakeApc, installed, script, type Told } from "./testing";
import fixtures from "./hooks.fixture.json";

type Fixture = {
  target: string;
  case?: string;
  /** The kind of script the case is for, when it is not for all. */
  only?: string;
  action?: string;
  env?: Record<string, string>;
  input?: object;
  /** What `devin list` answers. */
  devin?: object[];
  /** What the agent reads, for each kind of script. */
  stdout?: Record<string, string>;
  told: Array<Omit<Told, "agent">>;
};

const windows = process.platform === "win32";
const powershell = windows ? "powershell" : Bun.which("pwsh");
const python = windows ? "python" : "python3";
const LABELS: Record<string, string> = { antigravity_cli: "agy", "opencode-tui": "opencode" };

// Calls the plugin like Hermes does, and prints how long the calls held it up.
const HERMES = `
import importlib.util, sys, threading, time
spec = importlib.util.spec_from_file_location("hook", sys.argv[1])
hook = importlib.util.module_from_spec(spec)
spec.loader.exec_module(hook)
hooks = {}
class Context:
    def register_hook(self, name, callback): hooks[name] = callback
hook.register(Context())
held_up = 0
for name, session in [("on_session_start", "hermes-1"), ("on_session_reset", "hermes-2"), ("pre_llm_call", "hermes-2")]:
    started = time.monotonic()
    hooks[name](session_id=session, platform="cli")
    held_up += time.monotonic() - started
    if sys.argv[2:] == ["in-turn"]:
        [thread.join() for thread in threading.enumerate() if thread is not threading.main_thread()]
print(int(held_up * 1000))
sys.stdout.flush()
[thread.join() for thread in threading.enumerate() if thread is not threading.main_thread()]
`;

const started: Array<ReturnType<typeof fakeApc>> = [];
afterEach(() => {
  for (const apc of started.splice(0)) apc.remove();
});

function newApc() {
  const apc = fakeApc();
  started.push(apc);
  return apc;
}

type Runner = { name: string; plugin: boolean; command: (calls?: string) => string[] };

function runners({ target, only, action }: Fixture): Runner[] {
  if (target === "hermes") {
    const plugin = installed("hermes/__init__.py");
    return [{ name: "python", plugin: true, command: (calls) => [python, "-c", HERMES, plugin, ...(calls ? ["in-turn"] : [])] }];
  }
  if (existsSync(join(import.meta.dir, target.replace(/-tui$/, "")))) {
    return [{
      name: "plugin", plugin: true,
      command: (calls) => [process.execPath, join(import.meta.dir, "plugin-driver.ts"), target, ...(calls ? [calls] : [])],
    }];
  }
  const args = action ? [action] : [];
  const found: Runner[] = [];
  if (!windows) {
    // The hook has to work in the plain shell of every system.
    for (const shell of ["bash", "dash"]) {
      if (Bun.which(shell)) found.push({ name: shell, plugin: false, command: () => [shell, script(target, "sh"), ...args] });
    }
  }
  if (powershell) {
    found.push({
      name: "powershell", plugin: false,
      command: () => [powershell, "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", script(target, "ps1"), ...args],
    });
  }
  return found.filter(({ name }) => !only || (name === "powershell" ? only === name : only === "sh"));
}

const OWN = ["APC_TERMINAL_ID", "CLAUDE_CONFIG_DIR", "CODEX_HOME", "CODEX_THREAD_ID", "CURSOR_VERSION", "GROK_SESSION_ID", "OMPCODE"];

/** Ends when the hook has exited and nothing it started still runs. */
async function run(command: string[], fixture: Fixture, env: Record<string, string | undefined>) {
  const base: NodeJS.ProcessEnv = { ...process.env };
  for (const name of OWN) delete base[name];
  const begun = Date.now();
  // Everything a shell hook starts keeps the fifth stream open. On Windows a hook ends last.
  const child = spawn(command[0]!, command.slice(1), {
    env: { ...base, ...fixture.env, ...env },
    stdio: windows ? ["pipe", "pipe", "pipe"] : ["pipe", "pipe", "pipe", "ignore", "ignore", "pipe"],
  });
  let stdout = "";
  let stderr = "";
  child.stdout!.on("data", (chunk) => (stdout += chunk));
  child.stderr!.on("data", (chunk) => (stderr += chunk));
  const finished = new Promise<void>((resolve) => {
    if (windows) resolve();
    else child.stdio[5]!.on("close", () => resolve()).resume();
  });
  child.stdin!.on("error", () => {});
  child.stdin!.end(fixture.input ? JSON.stringify(fixture.input) : "");
  // Agents wait for the end of the output, not only for the exit.
  const closed = [child.stdout!, child.stderr!].map((stream) => new Promise((resolve) => stream.on("close", resolve)));
  const code = await new Promise<number | null>((resolve, reject) => {
    child.on("error", reject);
    child.on("exit", (code) => resolve(code));
  });
  await Promise.all(closed);
  const elapsedMs = Date.now() - begun;
  return { code, elapsedMs, finished, output: () => ({ stdout: stdout.trim(), stderr }) };
}

function devin(apc: ReturnType<typeof fakeApc>, { devin }: Fixture) {
  if (!devin) return;
  const path = join(apc.dir, "devin");
  writeFileSync(path, `#!/bin/sh\n[ "$*" = "list --format json" ] && printf '%s' '${JSON.stringify(devin)}'\n`);
  chmodSync(path, 0o755);
}

const cases = (fixtures as Fixture[]).flatMap((fixture, index, all) =>
  runners(fixture).map((runner) => ({ fixture, runner, first: all.findIndex(({ target }) => target === fixture.target) === index })));

function expectQuiet({ fixture, runner }: (typeof cases)[number], result: Awaited<ReturnType<typeof run>>) {
  const { stdout, stderr } = result.output();
  expect(result.code).toBe(0);
  expect(stderr).toBe("");
  const kind = runner.name === "powershell" ? "powershell" : "sh";
  if (fixture.target !== "hermes") expect(stdout).toBe(fixture.stdout?.[kind] ?? "");
}

const agentOf = ({ target }: Fixture) => LABELS[target] ?? target;

/** What was told, without the process that nobody knows before. */
const withoutPid = (told: Told[]) => told.map(({ pid, ...rest }) => rest);

async function expectNotHeldUp(testCase: (typeof cases)[number], limitMs: number) {
  const apc = newApc();
  apc.set("hang");
  const { fixture, runner } = testCase;
  const result = await run(runner.command(), fixture, apc.env);
  expect(fixture.target === "hermes" ? Number(result.output().stdout) : result.elapsedMs).toBeLessThan(limitMs);
  expectQuiet(testCase, result);
}

async function expectNothing(testCase: (typeof cases)[number], env: Record<string, string | undefined> = {}) {
  const apc = newApc();
  devin(apc, testCase.fixture);
  const result = await run(testCase.runner.command(), testCase.fixture, { ...apc.env, ...env });
  await result.finished;
  expectQuiet(testCase, result);
  expect(apc.told()).toEqual([]);
}

for (const testCase of cases) {
  const { fixture, runner, first } = testCase;
  const { action, told } = fixture;
  const name = [fixture.target, action, fixture.case && `(${fixture.case})`, runner.name].filter(Boolean).join(" ");

  if (told.length === 0) {
    if (runner.name !== "powershell") test(`${name} tells nothing`, () => expectNothing(testCase), 60_000);
    continue;
  }

  test(`${name} tells core`, async () => {
    for (const where of first ? ["env", "installedEnv"] as const : ["env"] as const) {
      const apc = newApc();
      devin(apc, fixture);
      const env = { ...apc[where], Path: undefined };
      const result = await run(runner.command(runner.plugin ? apc.calls : undefined), fixture, env);
      await result.finished;
      expectQuiet(testCase, result);
      expect(withoutPid(apc.told())).toEqual(told.map((what) => ({ agent: agentOf(fixture), ...what })));
      // The nearest process above the script that is no shell: the one that runs this test.
      if (!runner.plugin) {
        for (const what of apc.told()) expect(what.pid).toBe(what.conversation && String(process.pid));
      }
    }
  }, 60_000);

  if (first) {
    test(`${name} does not fail when apc is missing`, async () => {
      const apc = newApc();
      const result = await run(runner.command(), fixture, { ...apc.installedEnv, HOME: "/nowhere", LOCALAPPDATA: "" });
      await result.finished;
      expectQuiet(testCase, result);
    }, 60_000);
  }

  if (runner.name !== "powershell") {
    test(`${name} does not wait for an apc that hangs`, () => expectNotHeldUp(testCase, 3_000), 60_000);
    if (first) {
      test(`${name} is silent outside of core`, () => expectNothing(testCase, { APC_TERMINAL_ID: undefined }), 60_000);
    }
  }
}

// PowerShell starts slowly, and these cases do not depend on time, so they run side by side.
test.skipIf(!powershell)("powershell hooks tell nothing outside of core and for other events", async () => {
  const hooks = cases.filter(({ runner }) => runner.name === "powershell");
  await Promise.all([
    ...hooks.filter(({ fixture }) => fixture.told.length === 0).map((testCase) => expectNothing(testCase)),
    ...hooks.filter(({ first }) => first).map((testCase) => expectNothing(testCase, { APC_TERMINAL_ID: undefined })),
  ]);
}, 120_000);

test.skipIf(!powershell)("powershell hooks stop an apc that hangs", async () => {
  const hooks = cases.filter(({ runner, first }) => first && runner.name === "powershell");
  expect(hooks).toHaveLength(13);
  await Promise.all(hooks.map((testCase) => expectNotHeldUp(testCase, 25_000)));
}, 60_000);

test.skipIf(windows)("a shell hook ends an apc that hangs", async () => {
  const { fixture, runner } = cases.find(({ fixture, runner }) => fixture.target === "droid" && runner.name === "bash")!;
  const apc = newApc();
  apc.set("hang");
  const begun = Date.now();
  const result = await run(runner.command(), fixture, apc.env);
  await result.finished;
  expect(apc.started()).toBeLessThanOrEqual(2);
  expect(Date.now() - begun).toBeLessThan(15_000);
}, 30_000);

const claude = cases.filter(({ fixture, runner, first }) => first && fixture.target === "claude" && !runner.plugin);
const hermes = cases.filter(({ fixture, first }) => first && fixture.target === "hermes");
const pi = cases.filter(({ fixture, first }) => first && fixture.target === "pi");

/** What a client wrote about this agent. The stand-in puts in what only it knows. */
function command(agent: string, argv: string[], itself: { pid?: unknown; started_ms?: unknown } = {}) {
  return JSON.stringify({ agent, pid: "@PID@", started_ms: "@STARTED@", argv, ...itself })
    .replace(/"(@\w+@)"/g, "$1");
}

for (const [testCase, words] of [
  ...claude.map((one) => [one, ["--model", "o p\"u's\\", "--settings", "{}", "--resume", "{conversation}"]] as const),
  ...hermes.map((one) => [one, ["--resume", "{conversation}"]] as const),
  ...pi.map((one) => [one, ["--session", "{conversation}"]] as const),
]) {
  const { fixture, runner } = testCase;
  const agent = agentOf(fixture);
  const id = fixture.told.find(({ conversation }) => conversation)!.conversation!;
  const told = async (labels: Record<string, string>) => {
    const apc = newApc();
    apc.labels(labels);
    const result = await run(runner.command(runner.plugin ? apc.calls : undefined), fixture, apc.env);
    await result.finished;
    return apc.told().filter(({ conversation }) => conversation);
  };

  test(`${agent} ${runner.name} gives core the command of a client with its conversation`, async () => {
    const [first] = await told({ "apollo.resume": command(agent, [agent, ...words]) });
    expect(first).toMatchObject({ conversation: id, resume: [agent, ...words.map((word) => (word === "{conversation}" ? id : word))] });
  }, 60_000);

  test(`${agent} ${runner.name} makes core forget a command of another agent or process`, async () => {
    for (const [label, resume] of [
      // The one before it in this terminal ran with all rights.
      [command(agent, [agent, "--dangerously-skip-permissions", "{conversation}"], { pid: 4242 }), null],
      [command(agent, [agent, "--dangerously-skip-permissions", "{conversation}"], { started_ms: 1 }), null],
      [command("codex", ["codex", "resume", "{conversation}"]), null],
      [command(agent, []), null],
      ["", undefined],
      ["{", null],
    ] as const) {
      const all = await told({ "apollo.resume": label });
      expect(all[0]!.conversation).toBe(id);
      for (const told of all) expect(told.resume).toBe(resume);
    }
  }, 60_000);

  test(`${agent} ${runner.name} says nothing inside of another agent`, async () => {
    expect(await told({ "apollo.conversation": "codex/x", "apollo.conversation-pid": "@ABOVE@" })).toEqual([]);
    // Its own label, from before.
    expect(await told({ "apollo.conversation": `${agent}/x`, "apollo.conversation-pid": "@PID@" })).not.toEqual([]);
  }, 60_000);
}

// The same examples as in the crate: what the hook makes of a label is what the crate makes of it.
const EXAMPLES = join(import.meta.dir, "../../../examples/resume");
for (const file of readdirSync(EXAMPLES)) {
  const { agent, conversation, owner, result } = JSON.parse(readFileSync(join(EXAMPLES, file), "utf8"));
  const id = conversation.slice(agent.length + 1);
  for (const testCase of cases) {
    const { fixture, runner, first } = testCase;
    const path = agent === "pi" || agent === "omp";
    if (!first || agentOf(fixture) !== agent || (runner.plugin && !path)) continue;
    test(`${runner.name} makes the command of ${basename(file, ".json")}`, async () => {
      const apc = newApc();
      apc.labels({ "apollo.resume": result.label.replace(`"pid":${owner.pid},"started_ms":${owner.started_ms}`, '"pid":@PID@,"started_ms":@STARTED@') });
      const old = fixture.told[0]!.conversation!;
      const input = agent === "letta"
        ? { ...fixture.input, conversation_id: id.startsWith("default:") ? "default" : id }
        : JSON.parse(JSON.stringify(fixture.input ?? {}).replaceAll(JSON.stringify(old), JSON.stringify(id)));
      const env = { ...apc.env, FAKE_CONVERSATION: id };
      const outcome = await run(runner.command(runner.plugin ? apc.calls : undefined), { ...fixture, input }, env);
      await outcome.finished;
      const told = apc.told().find(({ conversation }) => conversation)!;
      expect(told.conversation).toBe(id);
      expect(told.resume).toEqual(result.resume);
      if (told.resume) expect(told.key ?? `${agent}/${id}`).toBe(result.key);
    }, 60_000);
  }
}
