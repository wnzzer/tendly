// A throwaway entry to look at, film and measure the shared motion
// (docs/ui-design.md, "动效"). Fixtures only: the first import replaces fetch
// and WebSocket, and this file slows the answers down, lets them fail and
// carries actions out on the fixtures, so no request ever leaves the page.
// Started by tests/e2e/motion-preview.mjs. It only names components that were
// there before the motion work outright, so an older tree can be filmed too.
import { profiles, requirements, sessions, view, workspaces, brain, ticket } from "./ui-drawer-fixtures";
import { createApp, defineComponent, h, ref, shallowRef, type Component } from "vue";
import { createMemoryHistory, createRouter } from "vue-router";
import "@fontsource-variable/instrument-sans";
import "@fontsource-variable/jetbrains-mono";
import "./features/theme";
import "./features/appearance";
import BottomSheet from "./features/BottomSheet.vue";
import ChatSessionPane from "./features/ChatSessionPane.vue";
import ContextRing from "./features/ContextRing.vue";
import HostUsage from "./features/HostUsage.vue";
import ImageLightbox from "./features/ImageLightbox.vue";
import { openLightbox } from "./features/image-lightbox";
import OrchestratorPane from "./features/OrchestratorPane.vue";
import QuotaMeter from "./features/QuotaMeter.vue";
import UsagePage from "./features/UsagePage.vue";
import { backendCapabilities } from "./features/backend-capabilities";
import type { ConversationSnapshot } from "./features/chat-model";
import type { RequirementView } from "./features/orchestrator";
import "./styles.css";

type Scene = "tickets" | "usage" | "meters" | "chat" | "covers";
const query = new URLSearchParams(location.search);
const scene = (query.get("scene") ?? "tickets") as Scene;
/** What the panel (or a script) sets while the page runs. */
const knobs = { delay: Number(query.get("delay") ?? 0), fail: query.has("fail"), step: 0 };
const again = ref(0);

// `&many=N`: N active requirements more, for the many-ticket page.
for (let index = 0; index < Number(query.get("many") ?? 0); index++) {
  const stages = ["delivered", "review", "running", "queued", "queued"] as const;
  requirements.push(
    view(
      `r-many-${index}`,
      `批量需求 ${index + 1}：界面整理与回归`,
      "active",
      stages.map((stage, at) => ticket(`N${index}-${at}`, `第 ${index + 1} 组第 ${at + 1} 项改动`, stage)),
      [],
    ),
  );
}

const figures = (total: number) => ({
  input: total * 0.2,
  cache_read: total * 0.6,
  cache_write_5m: total * 0.1,
  cache_write_1h: 0,
  output: total * 0.1,
  reasoning: 0,
  total,
  cost: total / 400_000,
  unpriced: 0,
  calls: Math.round(total / 9000),
  user_messages: 40,
  active_minutes: 90,
});
function usageReport() {
  const lean = 1 + (knobs.step % 3) * 0.6;
  const models = ["claude-opus-4-6", "claude-sonnet-4-6", "claude-haiku-4-5"].map((model, index) => ({
    ...figures(8_000_000 / (1 + index * lean)),
    model,
    provider: "claude_code",
    price: null,
    custom_price: false,
  }));
  const grid = (scale: number) =>
    Array.from({ length: 7 }, (_, day) => Array.from({ length: 24 }, (_, hour) => ((day * 7 + hour * 5) % 11) * scale));
  return {
    from: 0,
    to: Date.now() / 1000,
    totals: figures(15_000_000),
    previous: figures(12_000_000),
    days: [],
    models,
    providers: [{ ...figures(15_000_000), model: "", provider: "claude_code", price: null, custom_price: false }],
    heatmap: grid(1000),
    heatmap_cost: grid(0.1),
    heatmap_active: grid(1),
    duration_seconds: 40_000,
    previous_duration_seconds: 30_000,
    options: { providers: ["claude_code"], models: models.map(item => item.model), projects: ["/home/dev/tendly"] },
    conversations: [],
    conversation_count: 0,
    directories: [
      ["/home/dev/tendly", 9_000_000],
      ["/home/dev/docs", 9_000_000 / (1 + lean)],
      ["/home/dev/site", 1_400_000 * lean],
    ],
  };
}
function recount(item: RequirementView) {
  const { requirement, tickets, progress } = item;
  item.progress = view(requirement.id, requirement.title, requirement.status, tickets, progress.critical_path).progress;
  return item;
}
const ofTicket = (id: string) => requirements.find(item => item.tickets.some(entry => entry.id === id));

/** Actions are carried out on the fixtures, as the server would answer them. */
function carryOut(path: string): unknown {
  const [, kind, id, action] = path.match(/^\/orchestrator\/(tickets|requirements)\/([^/]+)\/(\w+)/) ?? [];
  const item =
    kind === "tickets" ? ofTicket(decodeURIComponent(id)) : requirements.find(entry => entry.requirement.id === id);
  if (!item) return {};
  if (action === "approve") {
    item.requirement.status = "active";
    for (const entry of item.tickets) if (entry.stage === "draft") entry.stage = "queued";
  }
  const target = item.tickets.find(entry => entry.id === decodeURIComponent(id));
  if (target && (action === "accept" || action === "settle")) {
    target.stage = "delivered";
    for (const condition of target.acceptance) Object.assign(condition, { met: true, status: "passed" });
  }
  return recount(item);
}
const fixtures = window.fetch;
const sleep = (ms: number) => new Promise(done => setTimeout(done, ms));
const reply = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });
window.fetch = async (input, init) => {
  const url = new URL(typeof input === "string" ? input : input instanceof URL ? input.href : input.url, location.href);
  const path = url.pathname.replace(/^\/api/, "");
  const acting = (init?.method ?? "GET") !== "GET";
  // An action always takes long enough to see what its button does meanwhile.
  await sleep(acting ? Math.max(knobs.delay, 900) : knobs.delay);
  if (acting && knobs.fail) return reply({ error: "预览：这次操作被设为失败" }, 500);
  if (acting) return reply(carryOut(path));
  if (path === "/host/resources") {
    const cpu = [18, 74, 41, 93][knobs.step % 4];
    return reply({
      cpu_percent: cpu,
      cpu_count: 10,
      memory_used_bytes: (6 + (knobs.step % 4) * 7) * 2 ** 30,
      memory_total_bytes: 32 * 2 ** 30,
    });
  }
  if (path === "/usage") return reply(usageReport());
  if (path === "/usage/allowance" || path === "/accounts") return reply([]);
  return fixtures(input, init);
};

function snapshot(turns: number): ConversationSnapshot {
  const events: unknown[] = [{ seq: 1, type: "ready" }];
  for (let turn = 0; turn < turns; turn++) {
    const at = turn * 4 + 2;
    const say = (seq: number, role: string, text: string) => ({ seq, type: "message", id: `m-${seq}`, role, text });
    events.push(
      say(at, "user", `第 ${turn + 1} 个问题：这段逻辑为什么要这样写？`),
      { seq: at + 1, type: "tool", id: `t-${at}`, name: "Read", status: "completed", text: "src/main.ts\n".repeat(6) },
      { seq: at + 2, type: "tool", id: `u-${at}`, name: "Bash", status: "completed", text: "ok\n".repeat(4) },
      say(
        at + 3,
        "assistant",
        `**结论 ${turn + 1}**：先读再写，避免覆盖。\n\n- 读取当前版本\n- 比较修订号\n\n\`\`\`ts\nconst next = await read(path);\nif (next.revision !== seen) throw new Error("stale");\n\`\`\`\n\n其余保持不变。`,
      ),
    );
  }
  return { mode: "structured", running: false, truncated: false, events } as unknown as ConversationSnapshot;
}

// The pieces themselves, where this tree has them.
const own = import.meta.glob<{ default: Component }>("./features/{ActionButton,ProgressBar,Skeleton,StageBar}.vue", {
  eager: true,
});
const piece = (name: string) => own[`./features/${name}.vue`]?.default;
const step = ref(0);
const Meters = defineComponent(() => {
  const busy = ref("");
  const failed = ref("");
  const ok = ref(false);
  const count = ref(0);
  async function act(id: string) {
    busy.value = id;
    failed.value = "";
    count.value++;
    await sleep(Math.max(knobs.delay, 900));
    ok.value = !knobs.fail;
    if (knobs.fail) failed.value = id;
    busy.value = "";
  }
  const block = (title: string, ...children: unknown[]) =>
    h("section", { class: "motion-block" }, [h("h3", title), h("div", { class: "motion-row" }, children as never)]);
  return () => {
    const share = [22, 68, 41, 91][step.value % 4];
    const Bar = piece("ProgressBar");
    const Button = piece("ActionButton");
    const Bones = piece("Skeleton");
    const Stages = piece("StageBar");
    return h("div", { class: "motion-meters", key: again.value }, [
      block(
        "进度：点「进度变化」",
        h(QuotaMeter, { position: "primary", limit: { used_percent: share, window_minutes: 300 } }),
        h(ContextRing, { size: 28, usage: { context_tokens: share * 2000, context_window: 200_000 } }),
        h(HostUsage, { sessions, key: step.value > 0 ? "polled" : "first" }),
        Bar && h("div", { class: "motion-wide" }, [h(Bar, { value: share, enter: true, label: "示例" })]),
        Stages &&
          h(Stages, {
            class: "motion-stages",
            segments: [
              { stage: "delivered", share: share / 200 },
              { stage: "review", share: 0.2 },
              { stage: "running", share: 0.15 },
            ],
          }),
      ),
      Bar && block("进度未知", h("div", { class: "motion-wide" }, [h(Bar, { label: "正在读取" })])),
      Button &&
        block(
          "点击：宽度不跳，连点只算一次",
          ...["验收", "保存设置", "刷新额度"].map((label, index) =>
            h(
              Button,
              {
                class: index ? "secondary-button" : "primary-button",
                busy: busy.value === label,
                busyLabel: `正在${label}…`,
                ok: ok.value,
                onClick: () => void act(label),
              },
              () => label,
            ),
          ),
          h("span", `已执行 ${count.value} 次${failed.value ? `，「${failed.value}」失败` : ""}`),
        ),
      Bones &&
        block(
          "首次载入的骨架（200ms 后才出现）",
          ...(["lines", "rows", "cards"] as const).map(kind =>
            h("div", { class: "motion-bones" }, [h(Bones, { kind })]),
          ),
        ),
    ]);
  };
});
/** What lies over the whole page, and a button under it. */
const Covers = defineComponent(() => {
  const sheet = ref(false);
  const count = ref(0);
  const picture = `data:image/svg+xml,${encodeURIComponent('<svg xmlns="http://www.w3.org/2000/svg" width="320" height="200"><rect width="320" height="200" fill="teal"/></svg>')}`;
  const press = (label: string, run: () => void) =>
    h("button", { type: "button", class: "secondary-button", onClick: run }, label);
  return () =>
    h("div", { class: "motion-meters" }, [
      h("div", { class: "motion-row" }, [
        press("打开图片", () => openLightbox(picture, "")),
        press("打开面板", () => (sheet.value = true)),
      ]),
      h("div", { class: "motion-row motion-under" }, [
        press("下面的按钮", () => count.value++),
        h("span", `点到 ${count.value} 次`),
      ]),
      h(ImageLightbox),
      sheet.value &&
        h(BottomSheet, { title: "面板", onClose: () => (sheet.value = false) }, () => h("p", "面板里的内容")),
    ]);
});
const long = scene === "chat" ? snapshot(Number(query.get("turns") ?? 150)) : undefined;
const chatSession = { ...brain, id: "motion-chat", interaction_mode: "structured", title: "长会话" } as typeof brain;
if (scene === "chat") Object.assign(backendCapabilities, { structuredChat: true });
const Scenes = defineComponent(
  () => () =>
    h("div", { class: "shot-pane" }, [
      scene === "chat"
        ? h(ChatSessionPane, { session: chatSession, profiles, previewSnapshot: long })
        : scene === "usage"
          ? h(UsagePage, { key: again.value, sessions, workspaces })
          : scene === "meters"
            ? h(Meters)
            : scene === "covers"
              ? h(Covers)
              : h(OrchestratorPane, {
                  key: again.value,
                  paneId: "shot",
                  brainSessionId: brain.id,
                  workspaces,
                  sessions,
                  profiles,
                }),
    ]),
);
/** Something moved on: the bars slide to where they now are. */
function advance() {
  knobs.step++;
  step.value++;
  const item = requirements.find(entry => entry.tickets.some(one => one.stage === "running" || one.stage === "queued"));
  const next = item?.tickets.find(one => one.stage === "running") ?? item?.tickets.find(one => one.stage === "queued");
  if (item && next) {
    next.stage = next.stage === "running" ? "delivered" : "running";
    recount(item);
  }
}
function add() {
  const item = requirements.find(entry => entry.requirement.status === "active");
  if (!item) return;
  const key = `NEW-${++knobs.step}`;
  item.tickets.push({ ...ticket(key, "刚加进来的工单", "queued"), requirement_id: item.requirement.id });
  recount(item);
}
const Panel = defineComponent(() => {
  const shown = shallowRef({ ...knobs });
  const set = (change: Partial<typeof knobs>) => {
    Object.assign(knobs, change);
    shown.value = { ...knobs };
  };
  const press = (label: string, run: () => void, on = false) =>
    h("button", { type: "button", class: "small-button", "aria-pressed": on, onClick: run }, label);
  const go = (to: Scene, label: string) =>
    h("a", { href: `?scene=${to}`, "aria-current": scene === to ? "page" : undefined }, label);
  return () =>
    h("aside", { class: "motion-panel" }, [
      h("nav", [
        go("tickets", "多工单页"),
        go("usage", "用量页"),
        go("meters", "进度与按钮"),
        go("chat", "长会话"),
        go("covers", "遮罩"),
      ]),
      h("div", [
        press("慢速载入", () => set({ delay: shown.value.delay ? 0 : 1500 }), shown.value.delay > 0),
        press("操作失败", () => set({ fail: !shown.value.fail }), shown.value.fail),
        press("重新载入", () => again.value++),
        press("进度变化", advance),
        press("新增工单", add),
      ]),
    ]);
});
const css = document.createElement("style");
css.textContent = `
.motion-panel{position:fixed;right:12px;bottom:12px;z-index:99;display:grid;gap:8px;padding:10px;border:1px solid var(--line);border-radius:10px;background:var(--surface);color:var(--ink)}
.motion-panel>*{display:flex;gap:8px}.motion-panel [aria-current],.motion-panel [aria-pressed=true]{font-weight:700;text-decoration:underline}
.motion-meters{padding:24px;overflow:auto;display:grid;gap:24px;align-content:start}
.motion-under{position:fixed;left:24px;bottom:24px}
.motion-block h3{margin:0 0 12px}.motion-row{display:flex;flex-wrap:wrap;align-items:center;gap:24px}
.motion-wide,.motion-bones{width:260px}.motion-stages{display:block;width:260px;height:6px;border-radius:9px;background:var(--fill);--stage-delivered:var(--green);--stage-review:var(--amber);--stage-running:var(--accent)}`;
document.head.append(css);
const router = createRouter({
  history: createMemoryHistory(),
  routes: [{ path: "/:rest(.*)*", component: { render: () => null } }],
});
if (import.meta.env.DEV) {
  createApp(Scenes).use(router).mount("#root");
  if (!query.has("bare")) {
    const host = document.body.appendChild(document.createElement("div"));
    createApp(Panel).mount(host);
  }
  Object.assign(window, { motion: { knobs, advance, add, again: () => again.value++ } });
}
