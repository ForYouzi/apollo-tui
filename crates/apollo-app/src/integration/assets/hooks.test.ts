// Runs every hook with its fixture input against a stand-in for `apollo`.
// hooks.fixture.json also feeds a Rust test: the real command accepts each report.
import { afterEach, expect, test } from "bun:test";
import { spawn } from "node:child_process";
import { existsSync } from "node:fs";
import { join } from "node:path";
import { fakeApollo, type Report } from "./fake-apollo";
import fixtures from "./hooks.fixture.json";

type Fixture = {
  target: string;
  case?: string;
  /** The script's name when it is not apollo-agent-state. */
  file?: string;
  /** The kind of script the case is for, when it is not for all. */
  only?: string;
  action?: string;
  env?: Record<string, string>;
  input?: object;
  /** What the agent reads, for each kind of script. */
  stdout?: Record<string, string>;
  reports: Array<{ command: string; options: Record<string, string> }>;
};

const PANE = "w1:p2";
const windows = process.platform === "win32";
const powershell = windows ? "powershell" : Bun.which("pwsh");
const python = windows ? "python" : "python3";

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

const apollos: Array<ReturnType<typeof fakeApollo>> = [];
afterEach(() => {
  for (const apollo of apollos.splice(0)) apollo.remove();
});

function newApollo() {
  const apollo = fakeApollo();
  apollos.push(apollo);
  return apollo;
}

type Runner = { name: string; plugin: boolean; command: (calls?: string) => string[] };

function runners(fixture: Fixture): Runner[] {
  const asset = (name: string) => join(import.meta.dir, fixture.target, name);
  if (fixture.target === "hermes") {
    return [{
      name: "python", plugin: true,
      command: (calls) => [python, "-c", HERMES, asset("__init__.py"), ...(calls ? ["in-turn"] : [])],
    }];
  }
  const script = asset(`${fixture.file ?? "apollo-agent-state"}`);
  if (!existsSync(`${script}.sh`)) {
    return [{
      name: "plugin", plugin: true,
      command: (calls) => [process.execPath, join(import.meta.dir, "plugin-driver.ts"), fixture.target, ...(calls ? [calls] : [])],
    }];
  }
  const action = fixture.action ? [fixture.action] : [];
  const found: Runner[] = [];
  if (!windows) found.push({ name: "sh", plugin: false, command: () => ["bash", `${script}.sh`, ...action] });
  if (powershell) {
    found.push({
      name: "powershell", plugin: false,
      command: () => [powershell, "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", `${script}.ps1`, ...action],
    });
  }
  return found.filter(({ name }) => !fixture.only || name === fixture.only);
}

/** Ends when the hook has exited and nothing it started still runs. */
async function run(command: string[], fixture: Fixture, env: Record<string, string | undefined>) {
  const base = { ...process.env, APOLLO_ENV: "1", APOLLO_PANE_ID: PANE };
  for (const name of ["APOLLO_SOCKET_PATH", "CODEX_THREAD_ID", "CURSOR_VERSION", "GROK_SESSION_ID", "OMPCODE"]) {
    delete (base as NodeJS.ProcessEnv)[name];
  }
  const started = Date.now();
  // Everything a shell hook starts keeps the fourth stream open. On Windows a hook ends last.
  const child = spawn(command[0]!, command.slice(1), {
    env: { ...base, ...fixture.env, ...env },
    stdio: windows ? ["pipe", "pipe", "pipe"] : ["pipe", "pipe", "pipe", "pipe"],
  });
  let stdout = "";
  let stderr = "";
  child.stdout!.on("data", (chunk) => (stdout += chunk));
  child.stderr!.on("data", (chunk) => (stderr += chunk));
  const finished = new Promise<void>((resolve) => {
    if (windows) resolve();
    else child.stdio[3]!.on("close", () => resolve()).resume();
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
  const elapsedMs = Date.now() - started;
  return { code, elapsedMs, finished, output: () => ({ stdout: stdout.trim(), stderr }) };
}

function expectReports(actual: Report[], fixture: Fixture) {
  const sequences: number[] = [];
  const reports = actual.map(({ command, pane, options }) => {
    expect(pane).toBe(PANE);
    const { seq, ...rest } = options;
    // Only the selection in the OpenCode window has no number: it always counts.
    if (rest["session-start-source"] === "select") expect(seq).toBeUndefined();
    else sequences.push(Number(seq));
    return { command, options: rest };
  });
  expect(reports).toEqual(fixture.reports);
  expect(sequences.every((seq) => Number.isInteger(seq) && seq > 0)).toBe(true);
  expect(sequences).toEqual([...new Set(sequences)].sort((a, b) => a - b));
}

/** The OpenCode window repeats its first selection; the repeats add nothing to compare. */
function withoutRepeats(reports: Report[]): Report[] {
  const key = ({ command, options: { seq, ...options } }: Report) => JSON.stringify([command, options]);
  const [selection, state] = reports;
  const first = reports.findIndex((report) => ![key(selection!), key(state!)].includes(key(report)));
  return [selection!, state!, ...reports.slice(first)];
}

const cases = (fixtures as unknown as Fixture[]).flatMap((fixture, index, all) =>
  runners(fixture).map((runner) => ({ fixture, runner, first: all.findIndex(({ target }) => target === fixture.target) === index })));

function expectQuiet({ fixture, runner }: (typeof cases)[number], result: Awaited<ReturnType<typeof run>>) {
  const { stdout, stderr } = result.output();
  expect(result.code).toBe(0);
  expect(stderr).toBe("");
  if (fixture.target !== "hermes") expect(stdout).toBe(fixture.stdout?.[runner.name] ?? "");
}

async function expectNotHeldUp(testCase: (typeof cases)[number], limitMs: number) {
  const apollo = newApollo();
  apollo.set("hang");
  const { fixture, runner } = testCase;
  const result = await run(runner.command(), fixture, { APOLLO_BIN_PATH: apollo.path });
  expect(fixture.target === "hermes" ? Number(result.output().stdout) : result.elapsedMs).toBeLessThan(limitMs);
  expectQuiet(testCase, result);
}

async function expectNothing(testCase: (typeof cases)[number], env: Record<string, string | undefined> = {}) {
  const apollo = newApollo();
  const result = await run(testCase.runner.command(), testCase.fixture, { APOLLO_BIN_PATH: apollo.path, ...env });
  await result.finished;
  expectQuiet(testCase, result);
  expect(apollo.calls()).toEqual([]);
}

const outside = [{ APOLLO_ENV: undefined }, { APOLLO_PANE_ID: undefined }];

for (const testCase of cases) {
  const { fixture, runner, first } = testCase;
  const { target, action, reports: expected } = fixture;
  const name = [target, action, fixture.case && `(${fixture.case})`, runner.name].filter(Boolean).join(" ");

  if (expected.length === 0) {
    if (runner.name !== "powershell") test(`${name} reports nothing`, () => expectNothing(testCase), 60_000);
    continue;
  }

  test(`${name} reports through apollo`, async () => {
    for (const found of first ? ["APOLLO_BIN_PATH", "PATH"] : ["APOLLO_BIN_PATH"]) {
      const apollo = newApollo();
      const env = found === "PATH"
        ? { APOLLO_BIN_PATH: undefined, PATH: apollo.searchPath, Path: undefined }
        : { APOLLO_BIN_PATH: apollo.path };
      const calls = join(apollo.path, "..", "calls");
      const result = await run(runner.command(runner.plugin ? calls : undefined), fixture, env);
      await result.finished;
      expectQuiet(testCase, result);
      const reports = apollo.reports();
      expectReports(target === "opencode-tui" ? withoutRepeats(reports) : reports, fixture);
    }
  }, 60_000);

  if (first) {
    test(`${name} does not fail when apollo is missing`, async () => {
      const result = await run(runner.command(), fixture, { APOLLO_BIN_PATH: join(import.meta.dir, "no-such-apollo") });
      await result.finished;
      expectQuiet(testCase, result);
    }, 60_000);
  }

  if (runner.name !== "powershell") {
    test(`${name} does not wait for an apollo that hangs`, () => expectNotHeldUp(testCase, 3_000), 60_000);
    if (first) {
      test(`${name} is silent outside Apollo`, async () => {
        for (const env of outside) await expectNothing(testCase, env);
      }, 60_000);
    }
  }
}

// PowerShell starts slowly, and these cases do not depend on time, so they run side by side.
test.skipIf(!powershell)("powershell hooks report nothing outside Apollo and for other events", async () => {
  const hooks = cases.filter(({ runner }) => runner.name === "powershell");
  await Promise.all([
    ...hooks.filter(({ fixture }) => fixture.reports.length === 0).map((testCase) => expectNothing(testCase)),
    ...hooks.filter(({ first }) => first).flatMap((testCase) => outside.map((env) => expectNothing(testCase, env))),
  ]);
}, 120_000);

test.skipIf(!powershell)("powershell hooks stop an apollo that hangs", async () => {
  const hooks = cases.filter(({ runner, first }) => first && runner.name === "powershell");
  expect(hooks).toHaveLength(13);
  await Promise.all(hooks.map((testCase) => expectNotHeldUp(testCase, 25_000)));
}, 60_000);

test.skipIf(windows)("a shell hook stops an apollo that hangs", async () => {
  const { fixture, runner } = cases.find(({ fixture, runner }) => fixture.target === "droid" && runner.name === "sh")!;
  const apollo = newApollo();
  apollo.set("hang");
  const started = Date.now();
  const result = await run(runner.command(), fixture, { APOLLO_BIN_PATH: apollo.path });
  await result.finished;
  expect(apollo.calls()).toHaveLength(1);
  expect(Date.now() - started).toBeLessThan(15_000);
}, 30_000);
