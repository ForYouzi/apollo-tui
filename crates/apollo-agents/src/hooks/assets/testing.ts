// What the tests of the hooks share. For tests only.
import { mock } from "bun:test";
import { spawnSync } from "node:child_process";
import {
  chmodSync, existsSync, linkSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, renameSync, rmSync, writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, dirname, join, relative } from "node:path";

const windows = process.platform === "win32";

const AGENTS: Record<string, { agent: string; folder?: string }> = {
  claude: { agent: "claude", folder: "CLAUDE_CONFIG_DIR" },
  codex: { agent: "codex", folder: "CODEX_HOME" },
  antigravity_cli: { agent: "agy" },
};

/** The files as they are installed: the crate fills them in the same way. */
function assemble(): string {
  const dir = mkdtempSync(join(tmpdir(), "apollo-hooks-"));
  process.on("exit", () => rmSync(dir, { recursive: true, force: true }));
  const apc = readFileSync(join(import.meta.dir, "apc.js"), "utf8");
  for (const name of readdirSync(import.meta.dir, { recursive: true }) as string[]) {
    if (!/\.(js|ts|py|yaml)$/.test(name) || /\.test\.ts$|^testing\.ts$|^plugin-driver\.ts$|^apc\.js$/.test(name)) continue;
    mkdirSync(join(dir, dirname(name)), { recursive: true });
    const text = readFileSync(join(import.meta.dir, name), "utf8");
    writeFileSync(join(dir, name), text.replace("//= apc.js\n", () => apc).replaceAll("@VERSION@", "1"));
  }
  return dir;
}

let assembled: string | undefined;

/** The installed file of an asset, `pi/apollo-agent-state.ts` for example. */
export function installed(name: string): string {
  assembled ??= assemble();
  return join(assembled, relative(".", name));
}

/** The hook of an agent that runs scripts. */
export function script(target: string, extension: "sh" | "ps1"): string {
  const path = installed(`${target}.${extension}`);
  const { agent, folder } = AGENTS[target] ?? { agent: target };
  const text = readFileSync(join(import.meta.dir, `hook.${extension}`), "utf8");
  writeFileSync(path, text.replaceAll("@AGENT@", agent).replaceAll("@FOLDER@", folder ?? "").replaceAll("@ID@", target)
    .replaceAll("@VERSION@", "1"));
  return path;
}

/** What core got to know. */
export type Told = {
  state?: string;
  message?: string;
  conversation?: string;
  folder?: string;
  /** The command that starts it again. Null: none, also not the one of the agent before. */
  resume?: string[] | null;
  /** Of the command, when it is another text than the conversation. */
  key?: string;
  /** The agent that told it. */
  agent: string;
  pid?: string;
};

type Request = { id: number; method: string; params: Record<string, any> };

/** Reads one call of apc. Undefined when it only asked. */
export function told(args: string[], input: string): Told | undefined {
  if (args[0] === "report") {
    const [, state, app, agent, source, from, message, ...rest] = args;
    if (app !== "--app" || source !== "--source" || from !== `apollo.${agent}` || rest.length) throw new Error(`unexpected call: ${args.join(" ")}`);
    return { agent: agent!, state, ...(message ? { message: message.replace(/^--message=/, "") } : {}) };
  }
  if (args.join(" ") !== "connect") throw new Error(`unexpected call: ${args.join(" ")}`);
  const requests: Request[] = input.split("\n").filter(Boolean).map((line) => JSON.parse(line));
  const label = requests.find(({ method }) => method === "terminal.label");
  if (!label) return undefined;
  const labels = label.params.labels;
  // Empty says the default folder, and has to be said.
  if (typeof labels["apollo.conversation-folder"] !== "string") throw new Error("the folder is missing");
  const [agent, ...id] = labels["apollo.conversation"].split("/");
  const resume = requests.find(({ method }) => method === "terminal.resume");
  const key = resume?.params.key;
  return {
    agent, conversation: id.join("/"), pid: labels["apollo.conversation-pid"],
    ...(labels["apollo.conversation-folder"] ? { folder: labels["apollo.conversation-folder"] } : {}),
    ...(resume ? { resume: resume.params.argv } : {}),
    ...(resume?.params.argv && key !== labels["apollo.conversation"] ? { key } : {}),
  };
}

/** Stands in for apc without starting a program. Load the plugin after this. */
export function mockApc() {
  const all: Told[] = [];
  const held: Array<(failed?: boolean) => void> = [];
  const control = { all, held, hold: false, fail: false, started: 0, onTold: (_told: Told) => {} };
  let conversation: string | undefined;
  mock.module("node:child_process", () => ({
    spawn(_program: string, args: string[]) {
      control.started += 1;
      const on: Record<string, (value: unknown) => void> = {};
      let print = (_text: string) => {};
      const exit = (input: string, failed: boolean) => {
        const what = told(args, input);
        if (!what) {
          print(`${JSON.stringify({ id: 1, result: { processes: [{ pid: process.pid, parent: 1, started_ms: 1, argv: ["node"] }] } })}\n`);
          print(`${JSON.stringify({ id: 2, result: { labels: {} } })}\n`);
        }
        on.close?.(failed ? 1 : 0);
      };
      return {
        on: (name: string, handler: (value: unknown) => void) => (on[name] = handler),
        stdout: { setEncoding() {}, on: (_: string, handler: typeof print) => (print = handler) },
        stdin: {
          on() {},
          end(input: string) {
            const what = told(args, input);
            const failed = control.fail;
            if (what && !failed) {
              if (what.conversation) conversation = what.conversation;
              // A state is about the conversation that was told last.
              const known = what.state && conversation ? { conversation, ...what } : what;
              all.push(known);
              control.onTold(known);
            }
            if (control.hold && what) held.push((late = false) => exit(input, late));
            else queueMicrotask(() => exit(input, failed));
          },
        },
        kill() {},
        unref() {},
      };
    },
  }));
  return Object.assign(control, {
    reset() {
      all.length = held.length = control.started = 0;
      control.hold = control.fail = false;
      control.onTold = () => {};
      conversation = undefined;
      process.env.APC_TERMINAL_ID = "t7";
    },
  });
}

const SCRIPT = `#!/bin/sh
dir=$(dirname "$0")
input=
[ "$1" != connect ] || input=$(cat)
{ printf '%s\\037' "$@"; printf '\\035%s\\036' "$input"; } >> "$dir/calls"
if [ -e "$dir/hang" ]; then printf '%s ' "$$" >> "$dir/pids"; exec sleep 30; fi
if [ -e "$dir/fail-once" ]; then rm "$dir/fail-once"; exit 1; fi
[ ! -e "$dir/fail" ] || exit 1
[ "$1" = connect ] || exit 0
printf '{"id":1,"jsonrpc":"2.0","result":{"complete":true,"processes":['
# What is above this call, and above the test: a hook goes on when its script has ended.
ps -A -o pid= -o ppid= -o comm= | awk -v starts="$$ $FAKE_AGENT" '
  { parent[$1] = $2; name[$1] = $3 }
  END {
    count = split(starts, start, " ")
    for (i = 1; i <= count; i++) for (pid = start[i]; pid > 1 && !told[pid]; pid = parent[pid]) {
      printf "%s{\\"argv\\":[\\"%s\\",\\"{pid\\"],\\"name\\":\\"x\\",\\"parent\\":%d,\\"pid\\":%d,\\"started_ms\\":179861095%d}", comma, name[pid], parent[pid], pid, pid
      told[pid] = 1
      comma = ","
    }
  }'
chain=$(ps -A -o pid= -o ppid= -o comm= | awk -v pid=$$ -v test="$FAKE_AGENT" '
  { parent[$1] = $2; name[$1] = $3 }
  END { self = pid; while (pid > 1 && (pid == self || name[pid] ~ /(^|\\/)-?(ba|da|z)?sh$/)) pid = parent[pid]; if (pid <= 1) pid = test; print pid, parent[pid] }')
labels=$(sed "s/@PID@/\${chain% *}/g; s/@STARTED@/179861095\${chain% *}/g; s/@ABOVE@/\${chain#* }/g" "$dir/labels" 2>/dev/null || printf '{}')
printf ']}}\\n{"id":2,"jsonrpc":"2.0","result":{"foreground":{"argv":["x"],"pid":1},"labels":%s}}\\n' "$labels"
`;

// Windows starts only real programs, so the same steps are compiled there.
const PROGRAM = `
import { appendFileSync, existsSync, readFileSync, rmSync } from "node:fs";
import { dirname, join } from "node:path";
const dir = dirname(process.execPath);
const args = process.argv.slice(2);
const input = args[0] === "connect" ? await Bun.stdin.text() : "";
appendFileSync(join(dir, "calls"), args.map((arg) => arg + "\\x1f").join("") + "\\x1d" + input + "\\x1e");
if (existsSync(join(dir, "hang"))) {
  appendFileSync(join(dir, "pids"), process.pid + " ");
  await Bun.sleep(30_000);
}
if (existsSync(join(dir, "fail-once"))) {
  rmSync(join(dir, "fail-once"));
  process.exit(1);
}
if (existsSync(join(dir, "fail"))) process.exit(1);
if (args[0] === "connect") {
  const processes = [{ pid: process.ppid, parent: Number(process.env.FAKE_AGENT ?? 0), started_ms: 1, argv: ["powershell.exe"] },
    { pid: Number(process.env.FAKE_AGENT ?? 0), parent: 1, started_ms: 1, argv: ["agent.exe"] }];
  const labels = existsSync(join(dir, "labels")) ? JSON.parse(readFileSync(join(dir, "labels"), "utf8")) : {};
  console.log(JSON.stringify({ id: 1, result: { processes } }) + "\\n" + JSON.stringify({ id: 2, result: { labels } }));
}
`;

let compiled: string | undefined;

function compileProgram(): string {
  if (!compiled) {
    const dir = mkdtempSync(join(tmpdir(), "apollo-fake-program-"));
    writeFileSync(join(dir, "apc.ts"), PROGRAM);
    compiled = join(dir, "apc.exe");
    const built = spawnSync(process.execPath, ["build", "--compile", join(dir, "apc.ts"), "--outfile", compiled]);
    if (built.status !== 0) throw new Error(String(built.stderr));
    process.on("exit", () => rmSync(dir, { recursive: true, force: true }));
  }
  return compiled;
}

/** A program that stands in for apc and writes down each call. */
export function fakeApc() {
  const dir = mkdtempSync(join(tmpdir(), "apollo-fake-"));
  const home = join(dir, "home");
  // Where the installer of core puts it.
  const local = windows ? join(dir, "Programs", "apollo-core") : join(home, ".local", "bin");
  mkdirSync(local, { recursive: true });
  const path = join(dir, windows ? "apc.exe" : "apc");
  if (windows) {
    linkSync(compileProgram(), path);
  } else {
    // Written under another name first: a file open for writing cannot be run.
    writeFileSync(`${path}.new`, SCRIPT);
    chmodSync(`${path}.new`, 0o755);
    renameSync(`${path}.new`, path);
    writeFileSync(join(local, "apc"), `#!/bin/sh\nexec '${path}' "$@"\n`, { mode: 0o755 });
  }
  const read = (name: string) => (existsSync(join(dir, name)) ? readFileSync(join(dir, name), "utf8") : "");
  return {
    dir,
    calls: join(dir, "calls"),
    /** Found in the PATH, and without that where it was installed. */
    env: { PATH: `${dir}${delimiter}${process.env.PATH}`, HOME: join(dir, "empty"), APC_TERMINAL_ID: "t7", FAKE_AGENT: String(process.pid) },
    installedEnv: { PATH: withoutApc(), HOME: home, LOCALAPPDATA: dir, APC_TERMINAL_ID: "t7", FAKE_AGENT: String(process.pid) },
    /** Every call from now on: "hang", "fail", or only the first one: "fail-once". */
    set(mode: "hang" | "fail" | "fail-once") {
      writeFileSync(join(dir, mode), "");
    },
    labels(labels: Record<string, string>) {
      writeFileSync(join(dir, "labels"), JSON.stringify(labels));
    },
    started(): number {
      return read("calls").split("\x1e").length - 1;
    },
    told(): Told[] {
      return read("calls").split("\x1e").slice(0, -1).flatMap((call) => {
        const [args, input] = call.split("\x1d");
        const what = told(args!.split("\x1f").slice(0, -1), input!);
        return what ? [what] : [];
      });
    },
    remove() {
      for (const pid of read("pids").split(" ").filter(Boolean)) {
        try {
          process.kill(Number(pid), "SIGKILL");
        } catch {}
      }
      rmSync(dir, { recursive: true, force: true, maxRetries: 20, retryDelay: 100 });
    },
  };
}

function withoutApc(): string {
  const name = windows ? "apc.exe" : "apc";
  return (process.env.PATH ?? "").split(delimiter).filter((folder) => !existsSync(join(folder, name))).join(delimiter);
}

export async function waitFor(ready: () => boolean, timeoutMs = 5_000): Promise<boolean> {
  const deadline = Date.now() + timeoutMs;
  while (!ready() && Date.now() < deadline) await Bun.sleep(5);
  return ready();
}
