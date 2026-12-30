// This part is the same in every plugin. It needs only `apc`, and does nothing outside of a terminal
// of apollo-core.
import { spawn } from "node:child_process";
import { homedir } from "node:os";
import { join } from "node:path";

const terminal = process.env.APC_TERMINAL_ID;
const programs = process.platform === "win32"
  ? ["apc", join(process.env.LOCALAPPDATA ?? "", "Programs", "apollo-core", "apollo-core.exe")]
  : ["apc", join(homedir(), ".local", "bin", "apc")];
const shells = ["sh", "bash", "dash", "zsh", "fish", "ksh", "mksh", "csh", "tcsh", "cmd", "powershell", "pwsh"];

// Runs apc silently and on its own, so the agent never waits for it. Answers what it printed, or
// undefined when it did not start, failed, or did not finish in time.
function runApc(args, input = "", timeoutMs = 5_000) {
  return new Promise((resolve) => {
    let timer;
    let printed = "";
    const finish = (answer) => {
      clearTimeout(timer);
      resolve(answer);
    };
    const missing = () => {
      if (programs.length === 1) return finish(undefined);
      programs.shift();
      clearTimeout(timer);
      resolve(runApc(args, input, timeoutMs));
    };
    try {
      const child = spawn(programs[0], args, {
        detached: process.platform !== "win32",
        stdio: ["pipe", "pipe", "ignore"],
        windowsHide: true,
      });
      child.on("error", (error) => (error?.code === "ENOENT" ? missing() : finish(undefined)));
      child.on("close", (code) => finish(code === 0 ? printed : undefined));
      child.stdout.setEncoding("utf8");
      child.stdout.on("data", (text) => (printed += text));
      child.stdin.on("error", () => {});
      child.stdin.end(input);
      timer = setTimeout(() => {
        child.kill("SIGKILL");
        finish(undefined);
      }, timeoutMs);
      for (const one of [timer, child, child.stdout, child.stdin]) one.unref?.();
    } catch (error) {
      if (error?.code === "ENOENT") missing();
      else finish(undefined);
    }
  });
}

function request(id, method, params = {}) {
  return `${JSON.stringify({ jsonrpc: "2.0", id, method: `terminal.${method}`, params: { terminal, ...params } })}\n`;
}

function isShell(process) {
  const name = String(process.argv?.[0] ?? "").split(/[\\/]/).at(-1).replace(/^-/, "").replace(/\.exe$/i, "");
  return shells.includes(name);
}

// An id, or for some agents the path of a file.
function isConversation(id) {
  return typeof id === "string" &&
    (/^[\w.:][\w.:-]{0,199}$/.test(id) || /^(\/|[A-Za-z]:[\\/])[^\u0000-\u001f\u007f-\u009f]{0,4090}$/.test(id));
}

// Core takes 256 bytes, and the end of a path tells it from others.
function keyOf(agent, id) {
  const bytes = Buffer.from(id);
  let start = Math.max(0, bytes.length - (256 - agent.length - 1));
  while ((bytes[start] & 0xc0) === 0x80) start += 1;
  return `${agent}/${bytes.subarray(start)}`;
}

let toldConversation;

// Writes the conversation on the terminal, and gives core the command that opens it again. False
// when core did not hear it.
async function tellConversation(agent, id) {
  if (!isConversation(id) || id === toldConversation) return true;
  const printed = await runApc(["connect"], request(1, "processes") + request(2, "get"));
  if (printed === undefined) return false;
  const answers = {};
  let resume;
  try {
    for (const line of printed.split("\n").filter(Boolean)) {
      const answer = JSON.parse(line);
      answers[answer.id] = answer.result;
    }
    resume = JSON.parse(answers[2]?.labels?.["apollo.resume"] || "null");
  } catch {}
  const processes = new Map((answers[1]?.processes ?? []).map((one) => [one.pid, one]));
  // This agent and what started it, the nearest first.
  const above = [];
  for (let one = processes.get(process.pid); one && above.length < 64; one = processes.get(one.parent)) above.push(one);
  // Inside of another agent that has a conversation here, this one says nothing.
  const other = answers[2]?.labels?.["apollo.conversation-pid"];
  if (above.length === 0 || above.slice(1).some((one) => String(one.pid) === other)) return true;
  let calls = request(1, "label", {
    labels: {
      "apollo.conversation": `${agent}/${id}`,
      "apollo.conversation-pid": String(process.pid),
      "apollo.conversation-folder": "",
    },
  });
  const nextProgram = above.findIndex((one, at) => at > 0 && !isShell(one));
  const itself = above.slice(0, nextProgram === -1 ? undefined : nextProgram)
    .some((one) => one.pid === resume?.pid && one.started_ms === resume.started_ms);
  if (itself && resume.agent === agent && resume.argv?.length) {
    // Only the first place: a later one is what the person wrote.
    const place = resume.argv.findIndex((word) => word.includes("{conversation}"));
    const argv = resume.argv.map((word, at) => (at === place ? word.replace("{conversation}", () => id) : word));
    calls += request(2, "resume", { argv, pid: resume.pid, key: keyOf(agent, id) });
  } else if (answers[2]?.labels?.["apollo.resume"]) {
    // What is there for the one before this must not start this one.
    calls += request(2, "resume", { argv: null });
  }
  if ((await runApc(["connect"], calls)) === undefined) return false;
  toldConversation = id;
  return true;
}

// Reports `working`, `blocked` or `idle`. False when core did not hear it.
async function tellState(agent, state, message) {
  const args = ["report", state, "--app", agent, "--source", `apollo.${agent}`];
  if (typeof message === "string" && message.trim()) {
    let line = message.replace(/[\u0000-\u001f\u007f-\u009f\u2028\u2029]+/g, " ").slice(0, 2048);
    while (Buffer.byteLength(line) > 2048) line = line.slice(0, -1);
    args.push(`--message=${line}`);
  }
  return (await runApc(args)) !== undefined;
}

let waiting = [];
let telling = false;

// Tells one thing at a time, in order. A state that waits gives way to a newer one, and a
// conversation that waits already is not added again.
function tell(agent, { conversation, state, message }) {
  if (conversation) {
    if (waiting.filter((one) => one.conversation).at(-1)?.conversation === conversation) return;
    waiting.push({ conversation });
  } else {
    waiting = waiting.filter((one) => !one.state);
    waiting.push({ state, message });
  }
  if (!telling) void tellWaiting(agent);
}

async function tellWaiting(agent) {
  telling = true;
  for (let next = waiting.shift(); next; next = waiting.shift()) {
    const { conversation, state, message } = next;
    const once = () => (conversation ? tellConversation(agent, conversation) : tellState(agent, state, message));
    if (!(await once())) await once();
  }
  telling = false;
}
// The end of what is the same.
