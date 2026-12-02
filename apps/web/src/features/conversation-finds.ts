import { reactive } from "vue";
import { request } from "./api";

/**
 * Words to find in a conversation once it is open.
 *
 * The search across conversations finds the session; that session's own find
 * bar then steps through its matches. The two live in different places, so
 * the words wait here, keyed by session, until its chat pane takes them.
 */
const finds = reactive(new Map<string, string>());
export function requestFind(sessionId: string, query: string) {
  finds.set(sessionId, query);
}
export function pendingFind(sessionId: string): string | undefined {
  return finds.get(sessionId);
}
export function takeFind(sessionId: string): string | undefined {
  const query = finds.get(sessionId);
  finds.delete(sessionId);
  return query;
}

/** A conversation that holds the words, as /api/conversations/search reports it. */
export interface ConversationMatch {
  session_id: string;
  seq: number;
  role: string;
  snippet: string;
  matches: number;
}
/** Searches run only for this many characters or more: one matches nearly everything. */
export const MIN_QUERY = 2;
export async function searchConversations(query: string, limit = 20): Promise<ConversationMatch[]> {
  if (query.trim().length < MIN_QUERY) return [];
  const body = await request<{ matches: ConversationMatch[] }>(
    `/conversations/search?${new URLSearchParams({ q: query.trim(), limit: String(limit) })}`,
  );
  return body.matches;
}
