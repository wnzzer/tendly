import { reactive } from "vue";
import type { ObjectRef } from "./orchestrator";
import type { EndpointProfile, Session } from "@tendly/protocol";
import type { Attachment } from "./attachment-state";
import { keptChoice, keptPassedOver, keptRedirected, type ComposerChoice, type PassedOver } from "./brain-targets";
import { validMentions, type MessageMention } from "./brain-mentions";
import { dropKept, keep, readKept } from "./chat-storage";
import type { ComposerReference } from "./composer-references";
import type { QueuedMessage } from "./message-queue";

/** A model exactly as the native client described it. `efforts` lists the
 * thinking depths that model supports; a model that states none supports none,
 * and no default ladder is substituted. */
/** `isDefault` marks the model a configuration resolves to when none is named,
 * which is what a not-yet-started session shows instead of guessing. */
export interface NativeModel {
  id: string;
  name: string;
  description?: string;
  efforts?: string[];
  isDefault?: boolean;
  codex_fast?: boolean;
  /** The endpoint does not say whether it has Fast; it may still be asked for. */
  codex_fast_unstated?: boolean;
  /** Codex does not know the model, and would leave Fast out of its requests. */
  codex_fast_unknown?: boolean;
}
/** What a native request reaches for, as the bridge describes it. */
export interface ApprovalScope {
  access?: "read" | "write" | "execute" | "network";
  outside?: string[];
  command?: string;
}
export interface ApprovalQuestion {
  id: string;
  header?: string;
  question: string;
  options: Array<{ label: string; description?: string }>;
  isSecret?: boolean;
  isOther?: boolean;
  multiSelect?: boolean;
}
/** What a turn cost, as the client summed it: every token read (`cached` of
 * them from the prompt cache) and every token written. */
export interface TurnUsage {
  input?: number;
  output?: number;
  cached?: number;
}
/** What the client counted for a background task: tokens, tool calls, run time. */
export interface ToolStats {
  tokens?: number;
  tools?: number;
  ms?: number;
}
export type ChatEvent = { seq?: number } & (
  | { type: "ready"; native_session_id?: string; commands?: string[] }
  | {
      type: "settings";
      model?: string;
      effort?: string;
      /** The session runs at the default depth; `effort` is then what that is, where known. */
      effort_default?: boolean;
      models?: NativeModel[];
      permission_mode?: string;
      permission_modes?: string[];
    }
  | {
      type: "message";
      id: string;
      role: "user" | "assistant";
      text: string;
      delta?: boolean;
      steered?: boolean;
      provider?: string;
      /** The tickets and requirements a person's message to a super agent referenced. */
      mentions?: MessageMention[];
    }
  | {
      type: "tool";
      id: string;
      name: string;
      status: "running" | "completed" | "failed";
      text?: string;
      activity?: string;
      parent?: string;
      stats?: ToolStats;
      at?: number;
      background?: boolean;
      result_tokens?: number;
    }
  | {
      type: "approval";
      id: string;
      title: string;
      text: string;
      choices: string[];
      questions?: ApprovalQuestion[];
      scope?: ApprovalScope;
      /** Granted by Tendly for a fully trusted worker, never shown as pending. */
      automatic?: boolean;
    }
  | { type: "approval_resolved"; id: string }
  | { type: "turn"; id?: string; status: "running" | "completed" | "failed" | "interrupted" }
  | {
      type: "usage";
      input_tokens?: number;
      output_tokens?: number;
      context_tokens?: number;
      context_window?: number;
      turn?: TurnUsage;
      message_id?: string;
    }
  | { type: "configuration"; id: string; profile_name?: string; text: string }
  | SetupEvent
  | { type: "error"; message: string }
  | { type: "exit" }
  | { type: "cleared" }
  /** Tendly restarted the client on its endpoint's current configuration; the conversation goes on. */
  | { type: "restarted"; by?: RestartedBy; changes?: string[] }
);
export type RestartedBy = "person" | "agent" | "self";
/** `after` marks a resumed greeting: `events` holds only what follows that sequence and adds to the view. */
export interface ConversationSnapshot {
  mode?: "structured" | "pty";
  running: boolean;
  events: ChatEvent[];
  truncated?: boolean;
  after?: number;
  older?: number;
}
export type ChatItem =
  /** `provider`: the client that wrote a reply carried over from another session. */
  | {
      type: "message";
      id: string;
      role: "user" | "assistant";
      text: string;
      steered?: boolean;
      usage?: TurnUsage;
      provider?: string;
      mentions?: MessageMention[];
      /** In the super agent's pane: how a message the person sent there fared, and to whom. */
      sent?: {
        delivery: "delivered" | "steered" | "queued" | "parked" | "closed" | "uncertain" | "withdrawn" | "failed";
        target?: string;
        /** Sent to a ticket: it can be withdrawn while waiting, or sent to the super agent instead. */
        ticket?: boolean;
        /** Withdrawn for the super agent, which turned it down: it can be sent on once more. */
        resend?: boolean;
      };
      /** One just sent, shown before the conversation has it (message-delivery.ts). */
      outgoing?: Omit<SentMessage, "id" | "content" | "mentions">;
    }
  | ToolItem
  | {
      type: "approval";
      id: string;
      title: string;
      text: string;
      choices: string[];
      questions: ApprovalQuestion[];
      scope?: ApprovalScope;
      resolved: boolean;
      /** Granted by Tendly for a fully trusted worker, never shown as pending. */
      automatic?: boolean;
    }
  | { type: "configuration"; id: string; profile_name?: string; text: string }
  | SetupEvent
  | { type: "restarted"; id: string; by: RestartedBy; changes: string[] }
  | { type: "error"; id: string; text: string };

/** A new worktree being prepared (`worktree_setup.rs`): reported running, then again under the same id when it is done, with the end of what it printed. */
export interface SetupEvent {
  type: "setup";
  id: string;
  status: "running" | "completed" | "failed";
  copy?: string[];
  command?: string | null;
  log?: string;
}

/** A tool call; `children` are the calls a subagent made inside it, nested as deep as they went. */
export interface ToolItem {
  type: "tool";
  id: string;
  name: string;
  status: "running" | "completed" | "failed";
  text: string;
  activity?: string;
  parent?: string;
  stats?: ToolStats;
  at?: number;
  ms_at?: number;
  since?: number;
  label?: string;
  ended?: boolean;
  background?: boolean;
  result_tokens?: number;
  children?: ToolItem[];
}

/** The tools that start a subagent. Claude Code renamed Task to Agent. */
export const SUBAGENT_TOOLS = new Set(["Agent", "Task"]);
/**
 * A few words on what a call does, from its input: what the agent said it was
 * for, else the command, file, pattern or query it names. A bare "Bash" said
 * nothing. Read only while the call runs, since its result replaces the input.
 */
export function toolLabel(input: string | undefined) {
  if (!input?.startsWith("{")) return;
  let value: Record<string, unknown>;
  try {
    value = JSON.parse(input) as Record<string, unknown>;
  } catch {
    return;
  }
  const text = (key: string) =>
    typeof value[key] === "string" && (value[key] as string).trim() ? (value[key] as string).trim() : undefined;
  const short = (line: string) => {
    const first = line.split("\n")[0]!;
    return first.length > 80 ? `${first.slice(0, 79)}…` : first;
  };
  // The last two segments say which file without spelling out the whole path.
  const file = (path: string) => path.split(/[\\/]/).filter(Boolean).slice(-2).join("/");
  const described = text("description"),
    command = text("command"),
    path = text("file_path") ?? text("notebook_path") ?? text("path");
  const pattern = text("pattern"),
    query = text("query"),
    url = text("url");
  if (described) return short(described);
  if (command) return short(command);
  if (pattern) return short(path ? `${pattern} · ${file(path)}` : pattern);
  if (path) return file(path);
  if (query) return short(query);
  if (url) return short(url.replace(/^https?:\/\//, ""));
}

/** Newest-first truncation: the latest subagent step matters more than its first. */
const MAX_ACTIVITY = 4000;
function clipTail(value: string, limit: number) {
  return value.length <= limit ? value : `…\n${value.slice(value.length - limit)}`;
}

/**
 * What the conversation shows, rebuilt from its event log.
 *
 * Events are folded in order, each sequence number once: messages and their
 * streamed deltas, tool calls (those a subagent made are hung under it at the
 * end), approvals and their resolution, the turn's state, usage, the
 * commands, models and permission modes the client announced, and its exit.
 * The result is everything the pane renders from: the items, the turn, usage
 * and the client's settings. `running: false` says the process is gone, so a
 * turn still running reads as interrupted and no approval is left waiting.
 */
export function conversationView(events: readonly ChatEvent[], running?: boolean) {
  const items: ChatItem[] = [],
    indexes = new Map<string, number>(),
    seen = new Set<number>();
  // A call still running when its client exits will never hear back: that
  // process, and any subagent it ran, is gone. It is marked ended rather than
  // left to read as running for ever after the client restarts.
  const endRunning = () => {
    for (let i = 0; i < items.length; i++) {
      const item = items[i];
      if (item.type === "tool" && item.status === "running") items[i] = { ...item, ended: true };
    }
    for (const [id, tool] of nested) if (tool.status === "running") nested.set(id, { ...tool, ended: true });
  };
  // Calls made inside a subagent live here rather than in `items`, and are hung
  // under their parent once every event has been read.
  const nested = new Map<string, ToolItem>(),
    childrenOf = new Map<string, string[]>();
  let turn: "idle" | "running" | "completed" | "failed" | "interrupted" = "idle";
  /** Where the current turn's items begin, so its cost finds its own reply. */
  let turnStart = 0;
  /**
   * The error the latest turn failed with, when that turn was one message's.
   * Errors said outside a turn are not it, nor is that of a turn the client
   * opened by itself or that answered several messages at once.
   */
  let turnError: string | undefined;
  /** The turn that took several unread steers together: only the first gives it its id. */
  let joinedTurn: string | undefined;
  let restartedAt: number | undefined;
  let ready = false,
    exited = false,
    commands: string[] = [],
    announced = false,
    models: NativeModel[] = [],
    model: string | undefined,
    effort: string | undefined,
    effortDefault = false,
    permissionMode: string | undefined,
    permissionModes: string[] = [],
    usage: { input_tokens?: number; output_tokens?: number; context_tokens?: number; context_window?: number } = {};
  for (const event of events) {
    if (event.seq !== undefined) {
      if (seen.has(event.seq)) continue;
      seen.add(event.seq);
    }
    if (event.type === "message") {
      const key = "message:" + event.id,
        index = indexes.get(key),
        previous = index === undefined ? undefined : items[index];
      const steered = event.steered === true || (previous?.type === "message" && previous.steered === true);
      const kept = previous?.type === "message" ? previous.usage : undefined;
      const carried = validMentions(event.mentions);
      const mentions = carried.length ? carried : previous?.type === "message" ? previous.mentions : undefined;
      const next: ChatItem = {
        type: "message",
        id: event.id,
        role: event.role,
        text: event.delta && previous?.type === "message" ? previous.text + event.text : event.text,
        ...(steered ? { steered: true } : {}),
        ...(kept ? { usage: kept } : {}),
        ...(event.provider ? { provider: event.provider } : {}),
        ...(mentions?.length ? { mentions } : {}),
      };
      if (index === undefined) {
        indexes.set(key, items.length);
        items.push(next);
      } else items[index] = next;
    } else if (event.type === "tool") {
      const key = "tool:" + event.id,
        index = indexes.get(key),
        previous = index === undefined ? nested.get(event.id) : items[index];
      // Subagent progress accumulates so the card reads as a log, while `text`
      // still carries only the tool's own input and result. Capped because a
      // long-running subagent would otherwise grow this without bound.
      const before = previous?.type === "tool" ? previous : undefined;
      const activity =
        event.activity === undefined
          ? before?.activity
          : clipTail(before?.activity ? `${before.activity}\n${event.activity}` : event.activity, MAX_ACTIVITY);
      const parent = event.parent ?? before?.parent,
        stats = event.stats ?? before?.stats,
        at = event.at ?? before?.at,
        background = event.background ?? before?.background,
        resultTokens = event.result_tokens ?? before?.result_tokens;
      // When the reported duration was measured, and when the client first said
      // anything timed: a running card counts on from these between reports.
      const msAt = event.stats?.ms !== undefined && event.at !== undefined ? event.at : before?.ms_at,
        since = before?.since ?? event.at;
      const label = before?.label ?? (event.status === "running" ? toolLabel(event.text) : undefined);
      const next: ToolItem = {
        ...event,
        text: event.text ?? before?.text ?? "",
        ...(activity === undefined ? {} : { activity }),
        ...(parent === undefined ? {} : { parent }),
        ...(stats === undefined ? {} : { stats }),
        ...(at === undefined ? {} : { at }),
        ...(msAt === undefined ? {} : { ms_at: msAt }),
        ...(since === undefined ? {} : { since }),
        ...(label === undefined ? {} : { label }),
        ...(background ? { background } : {}),
        ...(resultTokens === undefined ? {} : { result_tokens: resultTokens }),
      };
      // A parent trimmed out of history leaves its calls at the top rather than nowhere.
      if (
        parent !== undefined &&
        index === undefined &&
        parent !== event.id &&
        (indexes.has("tool:" + parent) || nested.has(parent))
      ) {
        if (!nested.has(event.id)) childrenOf.set(parent, [...(childrenOf.get(parent) ?? []), event.id]);
        nested.set(event.id, next);
      } else if (index === undefined) {
        indexes.set(key, items.length);
        items.push(next);
      } else items[index] = next;
    } else if (event.type === "approval") {
      const key = "approval:" + event.id,
        index = indexes.get(key);
      const next: ChatItem = {
        ...event,
        questions: event.questions ?? [],
        // Tendly granted this one itself for a fully trusted worker: it is
        // history, never a card waiting for someone.
        resolved: event.automatic === true,
      };
      if (index === undefined) {
        indexes.set(key, items.length);
        items.push(next);
      } else items[index] = next;
    } else if (event.type === "approval_resolved") {
      const index = indexes.get("approval:" + event.id),
        previous = index === undefined ? undefined : items[index];
      if (previous?.type === "approval") previous.resolved = true;
    } else if (event.type === "turn") {
      // A steer the last turn ended without reading runs as a turn of its own,
      // under its id: it moves to open that turn, no longer marked as steered.
      const key = "message:" + event.id,
        at = event.status === "running" && event.id ? indexes.get(key) : undefined,
        held = at === undefined ? undefined : items[at];
      if (at !== undefined && held?.type === "message" && held.steered) {
        items.splice(at, 1);
        for (const [other, index] of indexes) if (index > at) indexes.set(other, index - 1);
        // Steers left unread after it: Codex and Antigravity send them along.
        joinedTurn = items.slice(at).some(item => item.type === "message" && item.steered) ? event.id : undefined;
        const { steered: _steered, ...unsteered } = held;
        indexes.set(key, items.length);
        items.push(unsteered);
      }
      if (event.status === "running") turnStart = items.length;
      // A client says why a turn failed, then ends it; a dispatch that failed
      // never started one. So the reason is the last error under its message,
      // whose id every client gives the turn it opens.
      turnError = undefined;
      if (event.status === "failed" && event.id !== joinedTurn) {
        let reason: string | undefined;
        for (let i = items.length - 1; i >= 0; i--) {
          const item = items[i];
          if (item.type === "error") reason ??= item.id;
          if (item.type !== "message" || item.role !== "user") continue;
          if (item.id === event.id) turnError = reason;
          break;
        }
      }
      turn = event.status;
    } else if (event.type === "ready") {
      ready = true;
      exited = false;
      commands = event.commands ?? [];
      announced = true;
    } else if (event.type === "settings") {
      if (event.models?.length) models = event.models;
      if (event.model) model = event.model;
      if (event.effort || event.effort_default) {
        effort = event.effort;
        effortDefault = !!event.effort_default;
      }
      if (event.permission_mode) permissionMode = event.permission_mode;
      if (event.permission_modes?.length) permissionModes = event.permission_modes;
    }
    // A turn's cost sits under that turn's last reply; the rest is the live context.
    else if (event.type === "usage" && event.turn) {
      const index = event.message_id ? indexes.get("message:" + event.message_id) : undefined;
      if (event.message_id) {
        const item = index === undefined ? undefined : items[index];
        if (index !== undefined && item?.type === "message" && item.role === "assistant")
          items[index] = { ...item, usage: event.turn };
      } else
        for (let i = items.length - 1; i >= turnStart; i--) {
          const item = items[i];
          if (item.type === "message" && item.role === "assistant") {
            items[i] = { ...item, usage: event.turn };
            break;
          }
        }
    } else if (event.type === "usage") {
      const { seq: _seq, type: _type, turn: _turn, ...values } = event;
      // A context of zero tokens is not a reading of anything: every request
      // has prompt tokens. It is what a client stores before the endpoint has
      // counted (a gateway that reports usage only when the stream ends leaves
      // that placeholder there), and shown as-is it reads "0%".
      if (values.context_tokens === 0) delete values.context_tokens;
      usage = { ...usage, ...values };
    }
    // A new endpoint means a new native client: its command list is whatever it
    // announces next, never the previous client's.
    else if (event.type === "configuration") {
      endRunning();
      for (const item of items) if (item.type === "approval") item.resolved = true;
      indexes.clear();
      nested.clear();
      childrenOf.clear();
      items.push(event);
      ready = false;
      turn = "idle";
      usage = {};
      commands = [];
      announced = false;
      models = [];
      model = undefined;
      effort = undefined;
      effortDefault = false;
      permissionMode = undefined;
      permissionModes = [];
    }
    // The client cleared its own context. Keeping the transcript would show a
    // conversation the client can no longer refer to, which is what made
    // /clear look like it had done nothing.
    else if (event.type === "cleared") {
      items.length = 0;
      turnStart = 0;
      turnError = undefined;
      indexes.clear();
      nested.clear();
      childrenOf.clear();
      usage = {};
    } else if (event.type === "error")
      items.push({ type: "error", id: "error:" + (event.seq ?? items.length), text: event.message });
    else if (event.type === "restarted") {
      restartedAt = event.seq;
      // The old process may have had a different budget. Keep the turn
      // costs in history and wait for a reading from the restarted client.
      usage = {};
      items.push({
        type: "restarted",
        id: "restarted:" + (event.seq ?? items.length),
        by: event.by ?? "person",
        changes: event.changes ?? [],
      });
    }
    // Running, then done: the same card, in the place it first took.
    else if (event.type === "setup") {
      const key = "setup:" + event.id,
        index = indexes.get(key),
        { seq: _seq, ...setup } = event;
      if (index === undefined) {
        indexes.set(key, items.length);
        items.push(setup);
      } else items[index] = setup;
    } else if (event.type === "exit") {
      endRunning();
      exited = true;
      ready = false;
      if (turn === "running") turn = "interrupted";
      for (const item of items) if (item.type === "approval") item.resolved = true;
    }
  }
  // Runtime state outranks stale display history after server restart. Old
  // approvals refer to lost native RPCs and cannot be answered as live ones.
  const hang = (item: ToolItem, depth: number): ToolItem => {
    const ids = depth < 16 ? childrenOf.get(item.id) : undefined;
    return ids ? { ...item, children: ids.map(id => hang(nested.get(id)!, depth + 1)) } : item;
  };
  for (let i = 0; i < items.length; i++) {
    const item = items[i];
    if (item.type === "tool" && childrenOf.has(item.id)) items[i] = hang(item, 0);
  }
  if (running === false) {
    ready = false;
    if (turn === "running") turn = "interrupted";
    for (const item of items) if (item.type === "approval") item.resolved = true;
  }
  return {
    items,
    turn,
    /** Kept across a change of endpoint, which leaves the turn idle. */
    turnError,
    ready,
    exited,
    restartedAt,
    usage,
    commands,
    commandsAnnounced: announced,
    models,
    model,
    effort,
    /** No depth of the session's own: `effort`, if known, is what the default comes to. */
    effortDefault,
    permissionMode,
    permissionModes,
    awaitingApproval: items.some(item => item.type === "approval" && !item.resolved),
  };
}

/** WS events are already ordered. A replayed sequence must not append deltas twice. */
export function appendChatEvent(events: readonly ChatEvent[], event: ChatEvent): ChatEvent[] {
  return appendChatEvents(events, [event]);
}
/**
 * A frame's worth of events applied at once: the history is copied once and
 * searched for a duplicate only when a sequence number is not past the highest
 * one held, rather than copied and scanned once per streamed piece.
 */
export function appendChatEvents(events: readonly ChatEvent[], incoming: readonly ChatEvent[]): ChatEvent[] {
  let next = [...events];
  let highest = -1;
  for (const existing of events) if (existing.seq !== undefined && existing.seq > highest) highest = existing.seq;
  for (const event of incoming) {
    if (event.seq !== undefined) {
      if (event.seq <= highest && next.some(existing => existing.seq === event.seq)) continue;
      if (event.seq > highest) highest = event.seq;
    }
    // A finished message keeps its place but not its pieces, as the server
    // stores it: the first delta stays, emptied, where the message began among
    // the calls made while it streamed; the final message carries the text.
    if (event.type === "message" && !event.delta) {
      let first = -1;
      const kept = next.filter((existing, index) => {
        if (existing.type !== "message" || !existing.delta || existing.id !== event.id) return true;
        if (first === -1) {
          first = index;
          return true;
        }
        return false;
      });
      if (first !== -1) {
        const place = next[first]!;
        kept[kept.indexOf(place)] = { ...place, text: "" } as ChatEvent;
        next = kept;
      }
    }
    next.push(event);
  }
  return next;
}
/** Each event's size on the wire, measured once: events never change. */
const eventSizes = new WeakMap<ChatEvent, number>();
const encoder = new TextEncoder();
function eventBytes(event: ChatEvent): number {
  let bytes = eventSizes.get(event);
  if (bytes === undefined) {
    bytes = encoder.encode(JSON.stringify(event)).byteLength;
    eventSizes.set(event, bytes);
  }
  return bytes;
}
/** The events whose latest of a kind is kept however old it is. */
const CONTROL_TYPES = new Set(["ready", "turn", "exit", "configuration", "usage", "settings", "cleared", "restarted"]);
/**
 * What a view keeps in memory: history is kept in full on the server and read
 * in pages, so this bounds only how much one view holds (older pages read again
 * when scrolled back to), not what the session remembers.
 */
export function pruneChatEvents(
  events: readonly ChatEvent[],
  maxHistoryEvents = 20000,
  maxHistoryBytes = 32 * 1024 * 1024,
) {
  const controls = new Map<string, ChatEvent>(),
    approvals = new Map<string, ChatEvent>();
  const size = eventBytes;
  for (const event of events) {
    // The model list and the current selection can arrive in separate settings
    // events, so the last of each is kept rather than only the last overall.
    // A turn's cost is history like its reply; only the live context is a control.
    if (CONTROL_TYPES.has(event.type) && !(event.type === "usage" && event.turn)) {
      controls.set(event.type === "settings" && event.models?.length ? "settings:models" : event.type, event);
    }
    // A granted one is decided history, not an open request to keep forever.
    if (event.type === "approval" && event.automatic !== true) approvals.set(event.id, event);
    if (event.type === "approval_resolved") approvals.delete(event.id);
    if (event.type === "configuration" || event.type === "exit" || event.type === "cleared") approvals.clear();
  }
  if (approvals.size > 32) throw Error("Too many unresolved native approvals. Reconnect the view before continuing.");
  const anchors = new Set([...controls.values(), ...approvals.values()]);
  let anchorBytes = 0;
  for (const event of anchors) {
    const bytes = size(event);
    if (bytes > 192 * 1024) throw Error("A native control event exceeds the supported display limit.");
    anchorBytes += bytes;
  }
  const keep = new Set(anchors);
  let historyBytes = 0,
    historyCount = 0;
  for (let i = events.length - 1; i >= 0; i--) {
    const event = events[i];
    if (anchors.has(event)) continue;
    const bytes = size(event);
    if (historyCount >= maxHistoryEvents || historyBytes + bytes > maxHistoryBytes) break;
    keep.add(event);
    historyBytes += bytes;
    historyCount++;
  }
  // Filtering the original ordered stream preserves ready/exit/configuration
  // boundaries; protected old approvals must never be appended out of order.
  // The last event let go: a view resumes reading older history after it.
  let dropped: number | undefined;
  for (const event of events)
    if (!keep.has(event) && event.seq !== undefined && (dropped === undefined || event.seq > dropped))
      dropped = event.seq;
  return {
    events: events.filter(event => keep.has(event)),
    truncated: keep.size < events.length,
    historyBytes,
    anchorBytes,
    ...(dropped === undefined ? {} : { dropped }),
  };
}
export function isChatEvent(value: unknown): value is ChatEvent {
  if (!value || typeof value !== "object") return false;
  const v = value as Record<string, unknown>,
    text = (key: string) => typeof v[key] === "string";
  if (v.seq !== undefined && (typeof v.seq !== "number" || !Number.isSafeInteger(v.seq) || v.seq < 0)) return false;
  switch (v.type) {
    case "ready":
      return (
        (v.native_session_id === undefined || text("native_session_id")) &&
        (v.commands === undefined ||
          (Array.isArray(v.commands) &&
            v.commands.length <= 400 &&
            v.commands.every(name => typeof name === "string" && /^[A-Za-z0-9][\w:-]{0,63}$/.test(name))))
      );
    case "settings":
      return (
        (v.model === undefined || text("model")) &&
        (v.effort === undefined || text("effort")) &&
        (v.effort_default === undefined || typeof v.effort_default === "boolean") &&
        (v.permission_mode === undefined || text("permission_mode")) &&
        (v.permission_modes === undefined ||
          (Array.isArray(v.permission_modes) &&
            v.permission_modes.length <= 8 &&
            v.permission_modes.every(mode => typeof mode === "string" && /^[a-z_]{1,24}$/.test(mode)))) &&
        (v.models === undefined ||
          (Array.isArray(v.models) &&
            v.models.length <= 64 &&
            v.models.every(entry => {
              if (!entry || typeof entry !== "object") return false;
              const m = entry as Record<string, unknown>;
              return (
                typeof m.id === "string" &&
                !!m.id &&
                typeof m.name === "string" &&
                (m.description === undefined || typeof m.description === "string") &&
                (m.efforts === undefined ||
                  (Array.isArray(m.efforts) && m.efforts.every(level => typeof level === "string")))
              );
            })))
      );
    case "exit":
    case "cleared":
      return true;
    case "message":
      return (
        text("id") &&
        text("text") &&
        ["user", "assistant"].includes(String(v.role)) &&
        (v.delta === undefined || typeof v.delta === "boolean") &&
        (v.provider === undefined || text("provider"))
      );
    case "tool":
      return (
        text("id") &&
        text("name") &&
        ["running", "completed", "failed"].includes(String(v.status)) &&
        (v.text === undefined || text("text")) &&
        (v.activity === undefined || text("activity")) &&
        (v.parent === undefined || (text("parent") && !!v.parent)) &&
        (v.background === undefined || typeof v.background === "boolean") &&
        (v.result_tokens === undefined || (typeof v.result_tokens === "number" && v.result_tokens >= 0)) &&
        (v.at === undefined || (typeof v.at === "number" && Number.isFinite(v.at))) &&
        (v.stats === undefined ||
          (!!v.stats &&
            typeof v.stats === "object" &&
            Object.entries(v.stats).every(
              ([key, value]) => ["tokens", "tools", "ms"].includes(key) && typeof value === "number" && value >= 0,
            )))
      );
    case "approval":
      return (
        text("id") &&
        text("title") &&
        text("text") &&
        Array.isArray(v.choices) &&
        v.choices.every(choice => typeof choice === "string") &&
        (v.questions === undefined ||
          (Array.isArray(v.questions) &&
            v.questions.every(question => {
              if (!question || typeof question !== "object") return false;
              const q = question as Record<string, unknown>;
              return (
                typeof q.id === "string" &&
                typeof q.question === "string" &&
                ["isSecret", "isOther", "multiSelect"].every(
                  key => q[key] === undefined || typeof q[key] === "boolean",
                ) &&
                Array.isArray(q.options) &&
                q.options.every(
                  option =>
                    !!option &&
                    typeof option === "object" &&
                    typeof (option as Record<string, unknown>).label === "string",
                )
              );
            })))
      );
    case "approval_resolved":
      return text("id");
    case "turn":
      return ["running", "completed", "failed", "interrupted"].includes(String(v.status));
    case "usage":
      return (
        ["input_tokens", "output_tokens", "context_tokens", "context_window"].every(
          key => v[key] === undefined || (typeof v[key] === "number" && Number.isFinite(v[key]) && Number(v[key]) >= 0),
        ) &&
        (v.message_id === undefined || (typeof v.message_id === "string" && !!v.message_id)) &&
        (v.turn === undefined ||
          (!!v.turn &&
            typeof v.turn === "object" &&
            Object.entries(v.turn).every(
              ([key, value]) => ["input", "output", "cached"].includes(key) && typeof value === "number" && value >= 0,
            )))
      );
    case "error":
      return text("message");
    case "restarted":
      return (
        (v.by === undefined || ["person", "agent", "self"].includes(String(v.by))) &&
        (v.changes === undefined ||
          (Array.isArray(v.changes) && v.changes.length <= 16 && v.changes.every(change => typeof change === "string")))
      );
    // Earlier cross-client handoffs stored their boundary without a name; those are still read.
    case "configuration":
      return text("id") && (v.profile_name === undefined || text("profile_name")) && text("text");
    case "setup":
      return (
        text("id") &&
        ["running", "completed", "failed"].includes(String(v.status)) &&
        (v.copy === undefined || (Array.isArray(v.copy) && v.copy.every(path => typeof path === "string"))) &&
        (v.command === undefined || v.command === null || typeof v.command === "string") &&
        (v.log === undefined || typeof v.log === "string")
      );
    default:
      return false;
  }
}
export function parseConversationSnapshot(value: unknown): ConversationSnapshot {
  if (!value || typeof value !== "object") throw Error("Invalid conversation response.");
  const v = value as Record<string, unknown>;
  if (
    typeof v.running !== "boolean" ||
    !Array.isArray(v.events) ||
    !v.events.every(isChatEvent) ||
    (v.mode !== undefined && v.mode !== "structured" && v.mode !== "pty")
  )
    throw Error("Invalid conversation response.");
  if (v.after !== undefined && !(typeof v.after === "number" && Number.isSafeInteger(v.after) && v.after >= 0))
    throw Error("Invalid conversation response.");
  if (
    v.older !== undefined &&
    v.older !== null &&
    !(typeof v.older === "number" && Number.isSafeInteger(v.older) && v.older > 0)
  )
    throw Error("Invalid conversation response.");
  return {
    mode: v.mode as ConversationSnapshot["mode"],
    running: v.running,
    events: v.events,
    truncated: v.truncated === true,
    ...(v.after !== undefined ? { after: v.after as number } : {}),
    ...(typeof v.older === "number" ? { older: v.older } : {}),
  };
}
/** An older page of a conversation: its events, and the cursor for the page before it. */
export function parseConversationPage(value: unknown): { events: ChatEvent[]; older?: number } {
  if (!value || typeof value !== "object") throw Error("Invalid conversation response.");
  const v = value as Record<string, unknown>;
  if (v.type !== "page" || !Array.isArray(v.events) || !v.events.every(isChatEvent))
    throw Error("Invalid conversation response.");
  if (
    v.older !== undefined &&
    v.older !== null &&
    !(typeof v.older === "number" && Number.isSafeInteger(v.older) && v.older > 0)
  )
    throw Error("Invalid conversation response.");
  return { events: v.events, ...(typeof v.older === "number" ? { older: v.older } : {}) };
}
/** Older events put in front of what a view holds, once each. */
export function prependChatEvents(older: readonly ChatEvent[], events: readonly ChatEvent[]): ChatEvent[] {
  const held = new Set(events.map(event => event.seq).filter(seq => seq !== undefined));
  return [...older.filter(event => event.seq === undefined || !held.has(event.seq)), ...events];
}
/** The last sequence a view holds, where a socket resumes; none for a view that holds nothing yet. */
export function lastChatSeq(events: readonly ChatEvent[]): number | undefined {
  let last: number | undefined;
  for (const event of events) if (event.seq !== undefined && (last === undefined || event.seq > last)) last = event.seq;
  return last;
}

export function approvalPayloadAnswers(
  questions: readonly ApprovalQuestion[],
  selections: Record<string, string[]> = {},
  others: Record<string, string> = {},
): Record<string, string[]> {
  return Object.fromEntries(
    questions.flatMap(question => {
      const raw = Object.hasOwn(selections, question.id) ? selections[question.id] : [];
      let values = raw.filter(
        value =>
          typeof value === "string" &&
          value.trim() &&
          (question.isSecret ||
            question.isOther ||
            !question.options.length ||
            question.options.some(option => option.label === value)),
      );
      const other = question.isOther && Object.hasOwn(others, question.id) ? others[question.id] : undefined;
      if (other?.trim()) values = question.multiSelect && !question.isSecret ? [...values, other] : [other];
      values = [...new Set(values)];
      if (!question.multiSelect || question.isSecret) values = values.slice(0, 1);
      return values.length ? [[question.id, values]] : [];
    }),
  );
}

/**
 * Whether the client's own /clear can be offered right now.
 *
 * This is a pure function because the condition is easy to get subtly wrong:
 * it once included "a message could be sent", which requires typed text, so
 * the action disappeared whenever the composer was empty — exactly when it is
 * wanted. Clearing needs a live, idle client that advertised the command, and
 * nothing about what is in the composer.
 */
export function canClearContext(state: {
  preview: boolean;
  running: boolean;
  ready: boolean;
  busy: boolean;
  connected: boolean;
  commands: readonly string[];
}): boolean {
  return (
    !state.preview && state.running && state.ready && !state.busy && state.connected && state.commands.includes("clear")
  );
}

/** A message the person sent, for as long as the conversation does not have it. */
export interface SentMessage {
  id: string;
  content: string;
  /**
   * `accepted`: the server has it, and its event is on its way here. `failed`: it was refused.
   * `aside`: it may have been sent, and the person has nothing wait for it any more.
   */
  state: "sending" | "accepted" | "unknown" | "aside" | "failed";
  /** What became of it, when there is something to say (English, to translate). */
  note?: string;
  /** Why it failed, or could not be confirmed, as the server or the network put it. */
  reason?: string;
  /** The server holds it for later, so no event is due yet. */
  waiting?: boolean;
  /** It waits for a stopped session, which can be resumed. */
  parked?: boolean;
  mentions?: ObjectRef[];
  /** Some try of it ended without an answer. Only the server's own record of the id settles that. */
  uncertain?: boolean;
  said?: LastWord;
  /** The conversation's last row when it was set aside, which it stays below; none at the very start. */
  place?: string;
  /** A message written into a running turn, or set aside: what it takes to send it again, or to have it back. */
  request?: SentRequest;
}
export interface SentRequest {
  item: QueuedMessage;
  /** The last event of the conversation then: the message, if it arrived, comes after. */
  after?: number;
}
/** What the last thing tried with a message that may have been sent came to, beside that: `{reason}` in `key`. */
export interface LastWord {
  key: string;
  reason?: string;
}
/** The endpoint a message was written for. */
export interface SentUnder {
  profileId?: string | null;
  configurationRevision?: number;
}
export interface ChatDraft {
  text: string;
  /** Inline references travel with this session's draft. Offsets are in the plain text. */
  references?: ComposerReference[];
  /** Files attached and not yet sent; kept here, with the text, past a tab switch. */
  attachments?: Attachment[];
  pending?: SentUnder & {
    id: string;
    /** What went on the wire: trimmed, and with any attachment header. */
    content: string;
    /** What the composer held when it was sent. The wire content is not the
     * same string — it is trimmed and may carry an attachment header — so
     * comparing against it left the composer holding a message already sent. */
    text: string;
    state: "sending" | "unknown";
    uncertain?: boolean;
    said?: LastWord;
    after?: number;
    targetRef?: ObjectRef;
    /** Tickets and requirements the message references; the recipient is still `targetRef`. */
    mentions?: ObjectRef[];
    /** A message released from the local queue does not consume the draft being edited. */
    fromQueue?: boolean;
    /** That message as it was queued: refused, it goes back there. */
    queued?: QueuedMessage;
    /** A failed turn's message sent again from the conversation, where it still stands: never in the composer. */
    again?: boolean;
    steer?: boolean;
    /** The message left the composer when it was sent, with these, so what is there now was typed since. */
    taken?: boolean;
    references?: ComposerReference[];
    attachments?: Attachment[];
    /** Why the last try could not be confirmed. */
    reason?: string;
  };
  notice?: string;
  /** Whom the person chose to write to, in the super agent's composer; none is the super agent. */
  recipient?: ComposerChoice;
  /** Whom it was written for, while it goes to someone else; said above the composer. */
  passedOver?: PassedOver;
  /** Messages sent on to the super agent from the conversation: whom the person chooses outlives its replies to them. */
  redirected?: string[];
  /** Messages `pending` is through with that the conversation still lacks, oldest first; only ever shown. */
  sent?: SentMessage[];
}
/** What a reload must not lose of a draft; nothing when there is nothing. */
function draftToKeep(draft: ChatDraft): ChatDraft | undefined {
  const { text, references, attachments, pending, notice, recipient, passedOver, redirected } = draft;
  // One the server took is in the conversation, and one it refused has its words back in the composer.
  const sent = draft.sent?.filter(({ request, state }) => request && ["sending", "unknown", "aside"].includes(state));
  // A ticket chosen before the first word is kept as well: the words come next.
  const empty = !text && !references?.length && !attachments?.length;
  if (empty && !pending && !sent?.length && !recipient?.value && !redirected?.length) return undefined;
  return {
    text,
    references,
    attachments,
    pending,
    sent,
    recipient,
    passedOver: empty ? undefined : passedOver,
    redirected,
    ...(pending ? { notice } : {}),
  };
}
/**
 * The draft a reload left. A message on its way then has no answer to wait for
 * any more: it may have been sent.
 */
function keptDraft(id: string): ChatDraft {
  const kept = readKept("draft", id) as ChatDraft | undefined;
  if (!kept || typeof kept !== "object" || typeof kept.text !== "string") return { text: "" };
  // A draft kept before these were has neither, and goes to the super agent as it did.
  kept.recipient = keptChoice(kept.recipient);
  kept.passedOver = keptPassedOver(kept.passedOver);
  kept.redirected = keptRedirected(kept.redirected);
  const { pending } = kept;
  if (pending?.state === "sending") {
    pending.state = "unknown";
    pending.uncertain = true;
    kept.notice = UNCERTAIN_NOTE;
  }
  kept.sent = kept.sent?.map(message =>
    message.state === "sending" ? { ...message, state: "unknown", uncertain: true, note: UNCERTAIN_NOTE } : message,
  );
  return kept;
}
/** Said of a message that may have been sent. Its words stay with it, and are not in the composer. */
export const UNCERTAIN_NOTE =
  "This may have been sent: no confirmation came back. It is not sent again on its own. Refresh the conversation before deciding what to do.";
/** Drafts by session. `kept` ones are still there after the page is reloaded (chat-storage.ts). */
export function createChatDraftStore(kept = false) {
  const drafts = new Map<string, ChatDraft>();
  return {
    get(id: string): ChatDraft {
      let draft = drafts.get(id);
      if (!draft) {
        const made: ChatDraft = kept ? reactive(keptDraft(id)) : { text: "" };
        draft = made;
        drafts.set(id, made);
        if (kept)
          keep(
            "draft",
            id,
            made,
            () => draftToKeep(made),
            () =>
              [
                made.recipient?.value,
                made.passedOver?.value,
                ...[made.pending, ...(made.sent ?? [])].map(message => message && message.id + message.state),
              ].join(),
          );
      }
      return draft;
    },
    /** The session is gone, and what was being written to it. */
    forget(id: string) {
      dropKept("draft", id);
      drafts.delete(id);
    },
  };
}
export const chatDrafts = createChatDraftStore(true);
export function clearSentDraft(draft: ChatDraft, text: string) {
  const pending = draft.pending;
  if (pending?.fromQueue || pending?.again || pending?.taken) return;
  if (pending?.attachments?.length) {
    const sent = new Set(pending.attachments.map(file => file.path));
    draft.attachments = draft.attachments?.filter(file => !sent.has(file.path));
  }
  if (draft.text === text) {
    draft.text = "";
    draft.references = undefined;
  } else if ((text || pending?.references?.length) && draft.text.startsWith(text + "\n")) {
    // Put back above what was typed meanwhile (restoreSent): only that goes.
    const start = text.length + 1;
    draft.text = draft.text.slice(start);
    draft.references = draft.references
      ?.filter(({ offset }) => offset >= start)
      .map(({ offset, ref }) => ({ offset: offset - start, ref }));
  }
}
/**
 * Sending empties the composer at once: it stays open while the message is on
 * its way, and what is typed then is the next message. The sent one waits in
 * the pending record, in case it has to come back.
 */
export function takeSent(draft: ChatDraft) {
  if (!draft.pending) return;
  draft.pending.taken = true;
  if (draft.references?.length) draft.pending.references = draft.references;
  if (draft.attachments?.length) draft.pending.attachments = draft.attachments;
  draft.text = "";
  draft.references = undefined;
  draft.attachments = [];
}
/** Puts a message that did not go through back, above anything typed since. */
export function restoreSent(draft: ChatDraft) {
  const pending = draft.pending;
  if (!pending?.taken) return;
  pending.taken = false;
  const { text, references: sent = [], attachments = [] } = pending;
  const typed = draft.references ?? [];
  const more = !!draft.text || typed.length > 0;
  const prefix = more && (text || sent.length) ? text + "\n" : text;
  // An object is referenced once in a message.
  const added = typed.filter(({ ref }) => !sent.some(item => item.ref.kind === ref.kind && item.ref.id === ref.id));
  const references = [...sent, ...added.map(({ offset, ref }) => ({ offset: prefix.length + offset, ref }))];
  draft.text = prefix + draft.text;
  draft.references = references.length ? references : undefined;
  if (attachments.length) draft.attachments = [...attachments, ...(draft.attachments ?? [])];
}
/**
 * The conversation has caught up: what it now holds is no longer shown as on
 * its way. `whole` says the events are a conversation read afresh, which has
 * every accepted message but those the server still holds.
 */
export function acknowledgeDraft(draft: ChatDraft, events: readonly ChatEvent[], whole = false): boolean {
  if (draft.sent?.length) {
    const arrived = new Set(
      events.flatMap(event => (event.type === "message" && event.role === "user" ? [event.id] : [])),
    );
    const left = draft.sent.filter(
      message => !arrived.has(message.id) && !(whole && message.state === "accepted" && !message.waiting),
    );
    if (left.length !== draft.sent.length) draft.sent = left;
  }
  const pending = draft.pending;
  if (!pending || !events.some(event => event.type === "message" && event.role === "user" && event.id === pending.id))
    return false;
  // Only the message that was sent is cleared; anything typed since stays.
  clearSentDraft(draft, pending.text);
  draft.pending = undefined;
  draft.notice = undefined;
  return true;
}
export function acknowledgeReceipt(draft: ChatDraft, receipt: unknown): boolean {
  const pending = draft.pending;
  if (
    !pending ||
    !receipt ||
    typeof receipt !== "object" ||
    (receipt as { accepted?: unknown }).accepted !== true ||
    (receipt as { id?: unknown }).id !== pending.id
  )
    return false;
  clearSentDraft(draft, pending.text);
  draft.pending = undefined;
  draft.notice = undefined;
  return true;
}
export function pendingMessageRetry(
  draft: ChatDraft,
  session: Pick<Session, "endpoint_profile_id" | "configuration_revision">,
) {
  const pending = draft.pending;
  if (!pending || pending.state !== "unknown") throw Error("There is no uncertain message to retry.");
  sameEndpoint(pending, session);
  return { id: pending.id, content: pending.content };
}
type Running = Pick<Session, "endpoint_profile_id" | "configuration_revision">;
/** What a message written now is written for. */
export const sentUnder = (session: Running) => ({
  profileId: session.endpoint_profile_id ?? null,
  configurationRevision: session.configuration_revision ?? 0,
});
/** The session no longer runs as it did when the message was written. */
export function movedSince(sent: SentUnder, session: Running): boolean {
  const now = sentUnder(session);
  return (sent.profileId ?? null) !== now.profileId || (sent.configurationRevision ?? 0) !== now.configurationRevision;
}
/** Throws when the session no longer runs as it did when the message went out. */
export function sameEndpoint(sent: SentUnder, session: Running) {
  if (movedSince(sent, session))
    throw Error(
      "The endpoint changed while delivery was uncertain. This request will not be retried with another account.",
    );
}
export function sessionConfigurationPayload(
  session: Session,
  profiles: EndpointProfile[],
  profileId: string | null,
  confirmed: boolean,
  context?: { mode?: string; ready: boolean; busy: boolean; awaitingApproval: boolean },
  /** Session-only overrides; omitted fields keep whatever the profile provides. */
  overrides?: { model?: string; effort?: string },
) {
  if (!confirmed) throw Error("Confirm the endpoint change first.");
  if (
    !["stopped", "failed"].includes(session.status) &&
    !(context?.mode === "structured" && context.ready && !context.busy && !context.awaitingApproval)
  )
    throw Error("Wait for the current turn and approvals before changing endpoints.");
  if (
    profileId !== null &&
    !profiles.some(profile => profile.id === profileId && profile.provider === session.provider)
  )
    throw Error("Choose an endpoint for the same client.");
  const model = overrides?.model?.trim();
  const effort = overrides?.effort?.trim();
  return {
    endpoint_profile_id: profileId,
    ...(model ? { model } : {}),
    ...(effort ? { effort } : {}),
    confirmed: true,
  };
}
