// installed by apollo
// managed by apollo; installing or updating it again overwrites this file.
// add your own plugins beside this file instead of editing it.
// APOLLO_INTEGRATION_ID=kilo
// APOLLO_INTEGRATION_VERSION=@VERSION@

//= apc.js

const AGENT = "kilo";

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

function reportSession(conversation) {
  if (conversation) tell(AGENT, { conversation });
}

function reportState(state, sessionID) {
  reportSession(sessionID);
  tell(AGENT, { state });
}

export const ApolloAgentStatePlugin = async () => {
  if (
    !terminal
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
