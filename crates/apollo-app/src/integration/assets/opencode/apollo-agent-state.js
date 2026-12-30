// installed by apollo
// managed by apollo; reinstalling or updating the integration overwrites this file.
// add custom hooks/plugins beside this file instead of editing it.
// APOLLO_INTEGRATION_ID=opencode
// APOLLO_INTEGRATION_VERSION=14

import { spawn } from "node:child_process";

const SOURCE = "apollo:opencode";
const AGENT = "opencode";
let reportSeq = Date.now() * 1000;
let waitingReports = [];
let sending = false;
let reportedRootSessionID;

// Track child sessions so their events cannot replace the pane's root session.
// User prompts carry the root id to preserve its identity and cross-talk guard.
const childSessions = new Map();
const CHILD_EVENT_STATES = new Map([
  ["permission.asked", "blocked"],
  ["question.asked", "blocked"],
  ["permission.replied", "working"],
  ["question.replied", "working"],
  ["question.rejected", "working"],
]);

function sessionIDFromProperties(properties) {
  return typeof properties?.sessionID === "string" && properties.sessionID
    ? properties.sessionID
    : undefined;
}

const SESSION_STATE_BY_STATUS = new Map([
  ["idle", "idle"],
  ["active", "working"],
  ["busy", "working"],
  ["pending", "working"],
  ["retry", "working"],
  ["running", "working"],
  ["streaming", "working"],
  ["working", "working"],
]);

function stateFromSessionStatus(status) {
  const kind = typeof status === "string" ? status : status?.type;
  return typeof kind === "string"
    ? SESSION_STATE_BY_STATUS.get(kind.toLowerCase())
    : undefined;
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
    report("report-agent-session", ["--agent-session-id", sessionID]);
  }
}

function reportState(state, sessionID) {
  const args = ["--state", state];
  if (sessionID) {
    reportedRootSessionID = sessionID;
    args.push("--agent-session-id", sessionID);
  }
  report("report-agent", args);
}

function ownsLocalLifecycle() {
  const args = process.argv.slice(2);
  const separator = args.indexOf("--");
  if (separator !== -1) args.splice(separator);
  if (args.some((arg) => arg === "--attach" || arg.startsWith("--attach="))) return false;
  while (args[0] === "--print-logs" || args[0] === "--log-level" || args[0]?.startsWith("--log-level=")) {
    args.splice(0, args[0] === "--log-level" ? 2 : 1);
  }
  // These local clients have no TUI plugin. Shared servers and the TUI worker
  // cannot identify their attached panes; their lifecycle belongs to each TUI.
  return args[0] === "run" ||
    (!["serve", "web", "attach"].includes(args[0]) && args.includes("--mini"));
}

export const ApolloAgentStatePlugin = async () => {
  if (
    !ownsLocalLifecycle() ||
    process.env.APOLLO_ENV !== "1" ||
    !process.env.APOLLO_PANE_ID
  ) {
    return {};
  }

  return {
    "chat.message": async ({ sessionID }) => {
      if (sessionID && childSessions.has(sessionID)) {
        return;
      }
      reportState("working", sessionID);
    },
    event: async ({ event }) => {
      const type = event?.type;
      const properties = event?.properties ?? {};
      const sessionID = sessionIDFromProperties(properties);

      const info = properties.info;
      if (info?.id && info.parentID) {
        childSessions.set(info.id, info.parentID);
      }
      if (sessionID && childSessions.has(sessionID)) {
        const state = CHILD_EVENT_STATES.get(type);
        if (state) {
          let rootSessionID = sessionID;
          while (childSessions.has(rootSessionID)) {
            rootSessionID = childSessions.get(rootSessionID);
          }
          reportState(state, rootSessionID);
        }
        return;
      }

      switch (type) {
        case "session.created":
          // Creation is server-global, so an attached client may own it. The
          // TUI plugin separately reports the root selected in this pane.
          reportedRootSessionID = sessionID;
          break;
        case "session.updated":
          if (sessionID && sessionID !== reportedRootSessionID) {
            reportSession(sessionID);
          }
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

// V1 local run/Mini retain their server hooks. V1/V2 full TUIs own both
// selection and lifecycle, including when attached to a shared remote server.
export default {
  id: "apollo.opencode",
  server: ApolloAgentStatePlugin,
  setup() {},
};
