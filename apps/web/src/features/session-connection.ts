import { createSessionConnections } from "./session-connection-state";
import { json, request } from "./api";
import type { Session } from "@tendly/protocol";
export const sessionConnections = createSessionConnections((session, { automatic }) =>
  request<Session>(
    `/sessions/${encodeURIComponent(session.id)}/start${automatic ? "?automatic=true" : ""}`,
    json("POST"),
  ),
);
