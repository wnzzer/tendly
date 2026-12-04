import type { AgentProviderKind, ProviderKind } from "@tendly/protocol";
// Type only: icon-palette.ts reads this registry, so a value import would be circular.
import type { ICON_PALETTE } from "./icon-palette";

/**
 * Everything the interface knows about one agent client, in one place, so a
 * new client is one entry here rather than an edit to every menu, label, icon
 * and branch that names one. The server decides what a client can do; these
 * only shape how the web app offers and explains it.
 */
export interface ClientInfo {
  /** The client's own name, never translated. */
  label: string;
  /** Where room is short, as on the preview's phone tabs. */
  shortLabel: string;
  /** Its mark on a 24×24 grid. Source: @lobehub/icons-static-svg 1.95.0, MIT; see docs/third-party-notices.md. */
  glyph: { path: string; evenOdd?: boolean };
  /**
   * Its mark in the client's own colours, on the same grid: a paint for the
   * glyph (a colour, or a gradient given in `defs`), or `layers` painted
   * inside the glyph's outline. `{id}` is made unique for each icon drawn.
   * Without it, or on a solid control, the glyph takes one colour.
   */
  colors?: { fill: string; defs?: string } | { layers: string; defs?: string };
  /** Its colour in icons and tabs, from the light palette, and the tint behind its tab. */
  iconTone: keyof typeof ICON_PALETTE;
  tabTint: string;
  /** The theme token in styles.css that retints its marks: `--{token}` and `--{token}-soft`. */
  colorToken: string;
  /**
   * How its mark moves while it works. A mark that is the same all round, as
   * Claude's asterisk is, turns; a lopsided one turning only tumbles, so it hops.
   */
  working: "spin" | "hop";
  /** The permission modes a session can switch between, in menu order. */
  permissionModes: readonly string[];
  /** Whether it asks before running tools at all; one that never does has no permission intent to choose. */
  approvals: boolean;
  /** Whether a message can reach a turn already running; one that cannot holds it for the next turn (server adapters `steers`). */
  steers: boolean;
  /** Whether it can be the super agent's brain (server adapters `can_coordinate`). */
  coordinates: boolean;
  /**
   * As the brain, whether its own tools stay and Tendly declines each when it
   * asks, rather than taking them away (server adapters `gates_brain_tools`):
   * the super agent then shows its risk notice (BrainNotice.vue).
   */
  brainGate: boolean;
  /** Whether a profile can ask for `plan` as its permission intent. */
  profilePlan: boolean;
  /** For a model that advertises no levels: every level (depth is a client option), or none (levels belong to the model). */
  effortLadder: boolean;
  /** Opus, Sonnet and Haiku slots, kept as environment variables (claude-slots.ts). */
  modelSlots: boolean;
  /** How a profile's context window reaches the client: through `variable`, listed with the environment, or as a launch option. */
  contextWindow: { variable?: string; help: string };
  /** Said under a profile's proxy, for a proxy the client cannot use. */
  proxyNote?: string;
  /** Said on an empty chat, where the headless client behaves unlike its terminal. */
  chatNote?: string;
  /** The APIs a profile's endpoint can speak to it, when there is a choice: the value the server takes, and how to name it. */
  apis?: readonly { value: string; label: string }[];
  /** How the client names an endpoint's model, when it puts the endpoint's provider in front of the ID. */
  endpointModelPrefix?: string;
  /** A model list the client publishes without a profile: the catalog source it reports, and what to say about it. */
  nativeCatalog?: { source: string; note: string };
  /** Hosts its sign-in links may point at, and its place in the account form (lowest first). */
  account: { loginDomains: readonly string[]; order: number };
  /** Variables that locate its home or mark a nested run; a session cannot override them. */
  reservedEnvironment: readonly string[];
  /** How it is installed, for a client Tendly cannot install from npm. */
  installNote?: string;
}

const CLIENTS: Record<AgentProviderKind, ClientInfo> = {
  claude_code: {
    label: "Claude Code",
    shortLabel: "Claude",
    glyph: {
      path: "M4.709 15.955l4.72-2.647.08-.23-.08-.128H9.2l-.79-.048-2.698-.073-2.339-.097-2.266-.122-.571-.121L0 11.784l.055-.352.48-.321.686.06 1.52.103 2.278.158 1.652.097 2.449.255h.389l.055-.157-.134-.098-.103-.097-2.358-1.596-2.552-1.688-1.336-.972-.724-.491-.364-.462-.158-1.008.656-.722.881.06.225.061.893.686 1.908 1.476 2.491 1.833.365.304.145-.103.019-.073-.164-.274-1.355-2.446-1.446-2.49-.644-1.032-.17-.619a2.97 2.97 0 01-.104-.729L6.283.134 6.696 0l.996.134.42.364.62 1.414 1.002 2.229 1.555 3.03.456.898.243.832.091.255h.158V9.01l.128-1.706.237-2.095.23-2.695.08-.76.376-.91.747-.492.584.28.48.685-.067.444-.286 1.851-.559 2.903-.364 1.942h.212l.243-.242.985-1.306 1.652-2.064.73-.82.85-.904.547-.431h1.033l.76 1.129-.34 1.166-1.064 1.347-.881 1.142-1.264 1.7-.79 1.36.073.11.188-.02 2.856-.606 1.543-.28 1.841-.315.833.388.091.395-.328.807-1.969.486-2.309.462-3.439.813-.042.03.049.061 1.549.146.662.036h1.622l3.02.225.79.522.474.638-.079.485-1.215.62-1.64-.389-3.829-.91-1.312-.329h-.182v.11l1.093 1.068 2.006 1.81 2.509 2.33.127.578-.322.455-.34-.049-2.205-1.657-.851-.747-1.926-1.62h-.128v.17l.444.649 2.345 3.521.122 1.08-.17.353-.608.213-.668-.122-1.374-1.925-1.415-2.167-1.143-1.943-.14.08-.674 7.254-.316.37-.729.28-.607-.461-.322-.747.322-1.476.389-1.924.315-1.53.286-1.9.17-.632-.012-.042-.14.018-1.434 1.967-2.18 2.945-1.726 1.845-.414.164-.717-.37.067-.662.401-.589 2.388-3.036 1.44-1.882.93-1.086-.006-.158h-.055L4.132 18.56l-1.13.146-.487-.456.061-.746.231-.243 1.908-1.312-.006.006z",
    },
    colors: { fill: "#D97757" },
    iconTone: "orange",
    tabTint: "#FFF0E5",
    colorToken: "claude",
    working: "spin",
    permissionModes: ["ask", "plan", "accept_edits", "danger"],
    approvals: true,
    steers: true,
    coordinates: true,
    brainGate: false,
    profilePlan: true,
    effortLadder: true,
    modelSlots: true,
    contextWindow: {
      variable: "CLAUDE_CODE_MAX_CONTEXT_TOKENS",
      help: "Claude Code is told it through CLAUDE_CODE_MAX_CONTEXT_TOKENS, listed with the environment variables below. Empty lets Claude Code decide.",
    },
    proxyNote: "Claude Code does not support SOCKS.",
    chatNote:
      "Claude headless mode skips the interactive workspace-trust prompt. Send messages only for directories you trust; supported tool approvals still come from the native client.",
    account: { loginDomains: ["claude.ai", "anthropic.com"], order: 1 },
    reservedEnvironment: ["CLAUDE_CONFIG_DIR", "CLAUDECODE"],
  },
  codex: {
    label: "Codex",
    shortLabel: "Codex",
    // Codex's own mark, a cloud around a prompt, in its blue-violet gradient.
    // Source: @lobehub/icons-static-svg 1.107.0 (codex, codex-color), MIT.
    glyph: {
      path: "M8.086.457a6.105 6.105 0 013.046-.415c1.333.153 2.521.72 3.564 1.7a.117.117 0 00.107.029c1.408-.346 2.762-.224 4.061.366l.063.03.154.076c1.357.703 2.33 1.77 2.918 3.198.278.679.418 1.388.421 2.126a5.655 5.655 0 01-.18 1.631.167.167 0 00.04.155 5.982 5.982 0 011.578 2.891c.385 1.901-.01 3.615-1.183 5.14l-.182.22a6.063 6.063 0 01-2.934 1.851.162.162 0 00-.108.102c-.255.736-.511 1.364-.987 1.992-1.199 1.582-2.962 2.462-4.948 2.451-1.583-.008-2.986-.587-4.21-1.736a.145.145 0 00-.14-.032c-.518.167-1.04.191-1.604.185a5.924 5.924 0 01-2.595-.622 6.058 6.058 0 01-2.146-1.781c-.203-.269-.404-.522-.551-.821a7.74 7.74 0 01-.495-1.283 6.11 6.11 0 01-.017-3.064.166.166 0 00.008-.074.115.115 0 00-.037-.064 5.958 5.958 0 01-1.38-2.202 5.196 5.196 0 01-.333-1.589 6.915 6.915 0 01.188-2.132c.45-1.484 1.309-2.648 2.577-3.493.282-.188.55-.334.802-.438.286-.12.573-.22.861-.304a.129.129 0 00.087-.087A6.016 6.016 0 015.635 2.31C6.315 1.464 7.132.846 8.086.457zm-.804 7.85a.848.848 0 00-1.473.842l1.694 2.965-1.688 2.848a.849.849 0 001.46.864l1.94-3.272a.849.849 0 00.007-.854l-1.94-3.393zm5.446 6.24a.849.849 0 000 1.695h4.848a.849.849 0 000-1.696h-4.848z",
      evenOdd: true,
    },
    colors: {
      fill: "url(#{id}-codex)",
      defs: '<linearGradient id="{id}-codex" gradientUnits="userSpaceOnUse" x1="12" x2="12" y1="0" y2="24"><stop stop-color="#B1A7FF"/><stop offset=".5" stop-color="#7A9DFF"/><stop offset="1" stop-color="#3941FF"/></linearGradient>',
    },
    iconTone: "indigo",
    tabTint: "#ECEEFF",
    colorToken: "codex",
    working: "hop",
    permissionModes: ["ask", "danger"],
    approvals: true,
    steers: true,
    coordinates: true,
    brainGate: false,
    profilePlan: false,
    effortLadder: false,
    modelSlots: false,
    contextWindow: { help: "Codex is told it as model_context_window at launch. Empty lets Codex decide." },
    nativeCatalog: {
      source: "codex://model/list",
      note: "Loaded from the native Codex catalog. Account access may differ.",
    },
    // The account form has always opened on Codex.
    account: { loginDomains: ["openai.com", "chatgpt.com"], order: 0 },
    reservedEnvironment: ["CODEX_HOME"],
  },
  pi: {
    label: "Pi",
    shortLabel: "Pi",
    // Pi's own mark (https://pi.dev/logo-auto.svg), its three blocks scaled from
    // an 800 to a 24 grid and drawn in one colour like the other marks.
    glyph: {
      path: "M4.96 4.96H15.52V12H12V8.48H4.96ZM4.96 8.48H8.48V12H12V15.52H8.48V19.04H4.96ZM15.52 12H19.04V19.04H15.52Z",
    },
    iconTone: "blue",
    tabTint: "#E8F0FA",
    colorToken: "pi",
    working: "hop",
    // The provider Tendly writes for a profile's endpoint (server adapters/pi.rs).
    endpointModelPrefix: "tendly/",
    apis: [
      { value: "openai-completions", label: "OpenAI Chat Completions" },
      { value: "openai-responses", label: "OpenAI Responses" },
      { value: "anthropic-messages", label: "Anthropic Messages" },
      { value: "google-generative-ai", label: "Google Generative AI" },
    ],
    permissionModes: [],
    approvals: false,
    steers: true,
    coordinates: false,
    brainGate: false,
    profilePlan: false,
    effortLadder: false,
    modelSlots: false,
    contextWindow: {
      help: "Pi is told it per model, in the models.json Tendly writes for the endpoint. Empty lets Pi decide.",
    },
    chatNote:
      "Pi runs its tools without asking. Send messages only for work you are happy for it to carry out in this directory.",
    account: { loginDomains: [], order: 2 },
    reservedEnvironment: ["PI_CODING_AGENT_DIR"],
  },
  gemini: {
    label: "Antigravity",
    shortLabel: "Antigravity",
    // Antigravity's mark. Source: @lobehub/icons-static-svg 1.106.0, MIT; see docs/third-party-notices.md.
    glyph: {
      path: "M21.751 22.607c1.34 1.005 3.35.335 1.508-1.508C17.73 15.74 18.904 1 12.037 1 5.17 1 6.342 15.74.815 21.1c-2.01 2.009.167 2.511 1.507 1.506 5.192-3.517 4.857-9.714 9.715-9.714 4.857 0 4.522 6.197 9.714 9.715z",
      evenOdd: true,
    },
    // Its colours, after antigravity-color in the same package. That one blurs
    // eleven shapes with filters, too heavy for an icon drawn dozens of times;
    // a few radial gradients over Google blue read the same at icon size.
    colors: {
      defs: '<radialGradient id="{id}-g" gradientUnits="userSpaceOnUse" cx="2" cy="11.5" r="9"><stop stop-color="#00B95C" stop-opacity="0.8"/><stop offset="0.2" stop-color="#00B95C" stop-opacity="0.8"/><stop offset="1" stop-color="#00B95C" stop-opacity="0"/></radialGradient><radialGradient id="{id}-l" gradientUnits="userSpaceOnUse" cx="21" cy="15" r="5"><stop stop-color="#749BFF" stop-opacity="0.8"/><stop offset="0" stop-color="#749BFF" stop-opacity="0.8"/><stop offset="1" stop-color="#749BFF" stop-opacity="0"/></radialGradient><radialGradient id="{id}-o" gradientUnits="userSpaceOnUse" cx="11" cy="1" r="7"><stop stop-color="#FBBC04" stop-opacity="1"/><stop offset="0.25" stop-color="#FBBC04" stop-opacity="1"/><stop offset="1" stop-color="#FBBC04" stop-opacity="0"/></radialGradient><radialGradient id="{id}-r" gradientUnits="userSpaceOnUse" cx="18.5" cy="4" r="9"><stop stop-color="#FC413D" stop-opacity="1"/><stop offset="0.3" stop-color="#FC413D" stop-opacity="1"/><stop offset="1" stop-color="#FC413D" stop-opacity="0"/></radialGradient><radialGradient id="{id}-y" gradientUnits="userSpaceOnUse" cx="5.5" cy="6" r="6"><stop stop-color="#FFE432" stop-opacity="0.85"/><stop offset="0.15" stop-color="#FFE432" stop-opacity="0.85"/><stop offset="1" stop-color="#FFE432" stop-opacity="0"/></radialGradient>',
      layers:
        '<rect width="24" height="24" fill="#3B8BFF"/><rect width="24" height="24" fill="url(#{id}-g)"/><rect width="24" height="24" fill="url(#{id}-l)"/><rect width="24" height="24" fill="url(#{id}-o)"/><rect width="24" height="24" fill="url(#{id}-r)"/><rect width="24" height="24" fill="url(#{id}-y)"/>',
    },
    iconTone: "azure",
    tabTint: "#E8F0FE",
    colorToken: "gemini",
    working: "hop",
    // `danger` runs agy in its auto mode and Tendly approves what it still asks (server gemini_chat.rs).
    permissionModes: ["ask", "plan", "accept_edits", "danger"],
    approvals: true,
    // A prompt sent while it works joins the running turn (server gemini_chat.rs).
    steers: true,
    coordinates: true,
    brainGate: true,
    profilePlan: true,
    effortLadder: false,
    modelSlots: false,
    contextWindow: { help: "agy decides the context window itself; Tendly has no way to tell it one." },
    nativeCatalog: {
      source: "agy://models",
      note: "Loaded from agy for this Google account. Quota and access follow the account's plan.",
    },
    chatNote: "Antigravity runs here through Google's agy CLI (agy acp).",
    account: { loginDomains: ["accounts.google.com"], order: 3 },
    reservedEnvironment: ["TENDLY_GEMINI_DIR"],
    installNote:
      "Antigravity's CLI (agy) installs from Google rather than npm. Once it is on the PATH, agy update keeps it current.",
  },
};

/** Every agent client in menu order; the first is the default wherever one has to be picked. */
export const AGENT_CLIENTS = Object.keys(CLIENTS) as AgentProviderKind[];
export const DEFAULT_CLIENT: AgentProviderKind = AGENT_CLIENTS[0];
/** What a session can run: every agent client, then the plain terminal. */
export const PROVIDER_KINDS: readonly ProviderKind[] = [...AGENT_CLIENTS, "terminal"];
/** The account form keeps an order of its own. */
export const ACCOUNT_CLIENTS = [...AGENT_CLIENTS].sort((a, b) => CLIENTS[a].account.order - CLIENTS[b].account.order);

export function isAgentClient(value: unknown): value is AgentProviderKind {
  return typeof value === "string" && Object.hasOwn(CLIENTS, value);
}
export function isProviderKind(value: unknown): value is ProviderKind {
  return value === "terminal" || isAgentClient(value);
}
export function clientInfo(id: AgentProviderKind): ClientInfo {
  return CLIENTS[id];
}
/** The entry behind a session's provider; nothing for the terminal or an unknown one. */
export function agentClient(provider: string): ClientInfo | undefined {
  return isAgentClient(provider) ? CLIENTS[provider] : undefined;
}
export function clientLabel(id: AgentProviderKind): string {
  return CLIENTS[id].label;
}
/** A provider's name as stored with a session; an unknown one reads as itself. */
export function providerLabel(provider: string): string {
  return agentClient(provider)?.label ?? (provider === "terminal" ? "Terminal" : provider);
}
/** Inline custom properties that tint a client's mark, read as `var(--client-ink)` and `var(--client-soft)`. */
export function clientTone(provider: string): Record<string, string> {
  const token = agentClient(provider)?.colorToken;
  return token ? { "--client-ink": `var(--${token})`, "--client-soft": `var(--${token}-soft)` } : {};
}
/** What to say about a catalog a client published itself, found by the source it reports. */
export function nativeCatalogNote(source?: string): string | undefined {
  return source
    ? AGENT_CLIENTS.map(id => CLIENTS[id].nativeCatalog).find(catalog => catalog?.source === source)?.note
    : undefined;
}
