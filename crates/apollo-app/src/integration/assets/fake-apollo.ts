// A stand-in for the `apollo` command that records its arguments. For tests only.
import { spawnSync } from "node:child_process";
import { chmodSync, existsSync, linkSync, mkdtempSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, join } from "node:path";

const windows = process.platform === "win32";

export type Report = { command: string; pane: string; options: Record<string, string> };

const SCRIPT = `#!/bin/sh
dir=$(dirname "$0")
{ printf '%s\\037' "$@"; printf '\\036'; } >> "$dir/calls"
if [ -e "$dir/hang" ]; then printf '%s ' "$$" >> "$dir/pids"; exec sleep 30; fi
if [ -e "$dir/fail-once" ]; then rm "$dir/fail-once"; exit 1; fi
[ ! -e "$dir/fail" ]
`;

// Windows starts only real programs, so the same steps are compiled there.
const PROGRAM = `
import { appendFileSync, existsSync, rmSync } from "node:fs";
import { dirname, join } from "node:path";
const dir = dirname(process.execPath);
appendFileSync(join(dir, "calls"), process.argv.slice(2).map((arg) => arg + "\\x1f").join("") + "\\x1e");
if (existsSync(join(dir, "hang"))) {
  appendFileSync(join(dir, "pids"), process.pid + " ");
  await Bun.sleep(30_000);
}
if (existsSync(join(dir, "fail-once"))) {
  rmSync(join(dir, "fail-once"));
  process.exit(1);
}
process.exit(existsSync(join(dir, "fail")) ? 1 : 0);
`;

let compiled: string | undefined;

function compileProgram(): string {
  if (!compiled) {
    const dir = mkdtempSync(join(tmpdir(), "apollo-fake-program-"));
    writeFileSync(join(dir, "apollo.ts"), PROGRAM);
    compiled = join(dir, "apollo.exe");
    const built = spawnSync(process.execPath, ["build", "--compile", join(dir, "apollo.ts"), "--outfile", compiled]);
    if (built.status !== 0) throw new Error(String(built.stderr));
    process.on("exit", () => rmSync(dir, { recursive: true, force: true }));
  }
  return compiled;
}

export function fakeApollo() {
  const dir = mkdtempSync(join(tmpdir(), "apollo-fake-"));
  const path = join(dir, windows ? "apollo.exe" : "apollo");
  if (windows) {
    linkSync(compileProgram(), path);
  } else {
    // Written under another name first: a file open for writing cannot be run.
    writeFileSync(`${path}.new`, SCRIPT);
    chmodSync(`${path}.new`, 0o755);
    renameSync(`${path}.new`, path);
  }
  const read = (name: string) => (existsSync(join(dir, name)) ? readFileSync(join(dir, name), "utf8") : "");
  return {
    path,
    searchPath: `${dir}${delimiter}${process.env.PATH}`,
    /** Every call from now on: "hang", "fail", or only the first one: "fail-once". */
    set(mode: "hang" | "fail" | "fail-once") {
      writeFileSync(join(dir, mode), "");
    },
    clear(mode: "hang" | "fail" | "fail-once") {
      rmSync(join(dir, mode), { force: true });
    },
    calls(): string[][] {
      return read("calls").split("\x1e").slice(0, -1).map((call) => call.split("\x1f").slice(0, -1));
    },
    reports(): Report[] {
      return this.calls().map(parseReport);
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

/** Splits `pane <command> <pane> --name value ...`. */
export function parseReport(args: string[]): Report {
  const [group, command, pane, ...rest] = args;
  if (group !== "pane" || rest.length % 2 !== 0) throw new Error(`unexpected call: ${args.join(" ")}`);
  const options: Record<string, string> = {};
  for (let i = 0; i < rest.length; i += 2) {
    const name = rest[i]!;
    if (!name.startsWith("--") || name.slice(2) in options) throw new Error(`unexpected call: ${args.join(" ")}`);
    options[name.slice(2)] = rest[i + 1]!;
  }
  return { command: command!, pane: pane!, options };
}

export async function waitFor(ready: () => boolean, timeoutMs = 5_000): Promise<boolean> {
  const deadline = Date.now() + timeoutMs;
  while (!ready() && Date.now() < deadline) await Bun.sleep(5);
  return ready();
}
