// installed by apollo
// managed by apollo; reinstalling or updating the integration overwrites this file.
// add custom hooks/plugins beside this file instead of editing it.
// APOLLO_INTEGRATION_ID=pi
// APOLLO_INTEGRATION_VERSION=10
// @ts-nocheck

import { spawn } from "node:child_process";
import path from "node:path";

const APOLLO_ENV = process.env.APOLLO_ENV;
const paneId = process.env.APOLLO_PANE_ID;
const source = "apollo:pi";

function enabled() {
  return APOLLO_ENV === "1" && !!paneId;
}

// Runs apollo silently and on its own, so the agent never waits for it. False
// when it did not start, failed, or did not finish in time.
function runApollo(args: string[], timeoutMs: number): Promise<boolean> {
  return new Promise((resolve) => {
    let timer: ReturnType<typeof setTimeout> | undefined;
    const finish = (delivered: boolean) => {
      clearTimeout(timer);
      resolve(delivered);
    };
    try {
      const child = spawn(process.env.APOLLO_BIN_PATH || "apollo", args, {
        detached: process.platform !== "win32",
        stdio: "ignore",
        windowsHide: true,
      });
      child.on("error", () => finish(false));
      child.on("exit", (code) => finish(code === 0));
      timer = setTimeout(() => {
        child.kill("SIGKILL");
        finish(false);
      }, timeoutMs);
      timer.unref?.();
      child.unref();
    } catch {
      finish(false);
    }
  });
}

type AgentState = "working" | "blocked" | "idle";

type Report = {
  command: "report-agent" | "report-agent-session";
  args: string[];
};

let reportSeq = Date.now() * 1000;
let waitingReports: Report[] = [];
let sending = false;

// One report runs at a time, in order. A waiting state gives way to a newer one.
function report(command: Report["command"], args: string[]): void {
  if (command === "report-agent") {
    waitingReports = waitingReports.filter((waiting) => waiting.command !== command);
  }
  waitingReports.push({ command, args });
  if (!sending) {
    void sendReports();
  }
}

async function sendReports(): Promise<void> {
  sending = true;
  for (let next = waitingReports.shift(); next; next = waitingReports.shift()) {
    reportSeq += 1;
    const args = [
      "pane", next.command, paneId!,
      "--source", source, "--agent", "pi", "--seq", String(reportSeq),
      ...next.args,
    ];
    if (!(await runApollo(args, 2_000))) {
      await runApollo(args, 5_000);
    }
  }
  sending = false;
}

let currentAgentSessionId: string | undefined;
let currentAgentSessionPath: string | undefined;

function updateSessionRef(ctx: any): void {
  try {
    const file = ctx?.sessionManager?.getSessionFile?.();
    currentAgentSessionPath =
      typeof file === "string" &&
      (path.posix.isAbsolute(file) || path.win32.isAbsolute(file))
        ? file
        : undefined;
  } catch {
    currentAgentSessionPath = undefined;
  }

  try {
    const id = ctx?.sessionManager?.getSessionId?.();
    currentAgentSessionId = typeof id === "string" && id.length > 0 ? id : undefined;
  } catch {
    currentAgentSessionId = undefined;
  }
}

function sessionArgs(): string[] {
  if (currentAgentSessionPath) {
    return ["--agent-session-path", currentAgentSessionPath];
  }
  if (currentAgentSessionId) {
    return ["--agent-session-id", currentAgentSessionId];
  }
  return [];
}

function reportSession(sessionStartSource?: string): void {
  const session = sessionArgs();
  if (session.length === 0) {
    return;
  }
  report("report-agent-session", [
    ...(sessionStartSource ? ["--session-start-source", sessionStartSource] : []),
    ...session,
  ]);
}

function reportState(state: AgentState, message?: string): void {
  const text = typeof message === "string" ? ["--message", message] : [];
  report("report-agent", ["--state", state, ...text, ...sessionArgs()]);
}

export default function (pi) {
  if (!enabled()) {
    return;
  }

  let agentActive = false;
  let blockedCount = 0;
  let blockedMessage: string | undefined;
  let lastState: AgentState | undefined;
  let lastMessage: string | undefined;
  let rootSession = false;

  function desiredState() {
    if (blockedCount > 0) {
      return { state: "blocked" as const, message: blockedMessage };
    }
    if (agentActive) {
      return { state: "working" as const, message: undefined };
    }
    return { state: "idle" as const, message: undefined };
  }

  function publishState(force = false) {
    const next = desiredState();
    if (!force && next.state === lastState && next.message === lastMessage) {
      return;
    }
    lastState = next.state;
    lastMessage = next.message;
    reportState(next.state, next.message);
  }

  pi.events.on("apollo:blocked", (data) => {
    if (!rootSession) {
      return;
    }
    if (!data?.active) {
      blockedCount = Math.max(0, blockedCount - 1);
      if (blockedCount === 0) {
        blockedMessage = undefined;
      }
      publishState();
      return;
    }

    blockedCount += 1;
    blockedMessage = data.label;
    publishState();
  });

  pi.on("session_start", (event, ctx) => {
    // TUI only: RPC/JSON/print modes are headless (no PTY apollo can display),
    // and RPC still reports hasUI=true, so mode is the reliable gate.
    if (ctx?.mode !== "tui") {
      return;
    }
    rootSession = true;
    updateSessionRef(ctx);
    reportSession(event?.reason);
    // A reload can replace this extension mid-run without emitting another agent_start.
    agentActive = ctx?.isIdle?.() === false;
    publishState(true);
  });

  pi.on("agent_start", (_event, ctx) => {
    if (!rootSession) {
      return;
    }
    updateSessionRef(ctx);
    reportSession();
    agentActive = true;
    publishState();
  });

  pi.on("agent_settled", (_event, ctx) => {
    if (!rootSession || ctx?.isIdle?.() !== true) {
      return;
    }

    agentActive = false;
    publishState();
  });
}
