// installed by apollo
// managed by apollo; reinstalling or updating the integration overwrites this file.
// add custom hooks/plugins beside this file instead of editing it.
// APOLLO_INTEGRATION_ID=kilo
// APOLLO_INTEGRATION_VERSION=5

import { spawn } from "node:child_process";

const SOURCE = "apollo:kilo";
const AGENT = "kilo";
let reportSeq = Date.now() * 1000;
let waitingReports = [];
let sending = false;

function sessionIDFromProperties(properties) {
  return typeof properties?.sessionID === "string" && properties.sessionID
    ? properties.sessionID
    : undefined;
}

function stateFromSessionStatus(status) {
  if (typeof status !== "string") {
    return undefined;
  }
  switch (status.toLowerCase()) {
    case "idle":
      return "idle";
    case "active":
    case "busy":
    case "pending":
    case "running":
    case "streaming":
    case "working":
      return "working";
    default:
      return undefined;
  }
}

// Runs apollo silently and on its own, so the agent never waits for it. False
// when it did not start, failed, or did not finish in time.
function runApollo(args, timeoutMs) {
  return new Promise((resolve) => {
    let timer;
    const finish = (delivered) => {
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

// One report runs at a time, in order. A waiting state gives way to a newer one,
// and a session that already waits is not added again.
function report(command, args) {
  if (command === "report-agent") {
    waitingReports = waitingReports.filter((waiting) => waiting.command !== command);
  } else {
    const waiting = waitingReports.filter((waiting) => waiting.command === command).at(-1);
    if (waiting?.args.join("\n") === args.join("\n")) return;
  }
  waitingReports.push({ command, args });
  if (!sending) void sendReports();
}

async function sendReports() {
  sending = true;
  for (let next = waitingReports.shift(); next; next = waitingReports.shift()) {
    reportSeq += 1;
    await runApollo([
      "pane", next.command, process.env.APOLLO_PANE_ID,
      "--source", SOURCE, "--agent", AGENT, "--seq", String(reportSeq),
      ...next.args,
    ], 5_000);
  }
  sending = false;
}

function reportSession(sessionID) {
  if (sessionID) {
    report("report-agent-session", ["--agent-session-id", sessionID, "--session-start-source", "startup"]);
  }
}

function reportState(state, sessionID) {
  const args = ["--state", state];
  if (sessionID) {
    args.push("--agent-session-id", sessionID);
  }
  report("report-agent", args);
}

export const ApolloAgentStatePlugin = async () => {
  if (
    process.env.APOLLO_ENV !== "1" ||
    !process.env.APOLLO_PANE_ID
  ) {
    return {};
  }

  return {
    "chat.message": async ({ sessionID }) => {
      reportState("working", sessionID);
    },
    event: async ({ event }) => {
      const type = event?.type;
      const properties = event?.properties ?? {};
      const sessionID = sessionIDFromProperties(properties);

      switch (type) {
        case "session.created":
        case "session.updated":
          reportSession(sessionID);
          break;
        case "session.status": {
          const state = stateFromSessionStatus(properties.status);
          if (state) {
            reportState(state, sessionID);
          } else {
            reportSession(sessionID);
          }
          break;
        }
        case "tool.execute.before":
        case "tool.execute.after":
        case "permission.replied":
        case "question.replied":
        case "question.rejected":
        case "session.compacted":
          reportState("working", sessionID);
          break;
        case "permission.asked":
        case "question.asked":
        case "session.error":
          reportState("blocked", sessionID);
          break;
        case "session.idle":
          reportState("idle", sessionID);
          break;
        case "session.deleted":
          break;
        default:
          break;
      }
    },
  };
};
