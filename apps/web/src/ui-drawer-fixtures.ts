// What the ticket drawer preview (ui-drawer.ts) reads instead of a server:
// several requirements with a ticket in every stage, long titles, command
// output, a verifier's triage and a quota reserve hint.
import type { EndpointProfile, Session, Workspace } from "@tendly/protocol";
import type { Acceptance, Progress, RequirementView, SlotHolder, Ticket } from "./features/orchestrator";

const ago = (minutes: number) => new Date(Date.now() - minutes * 60_000).toISOString();
const WS = "ws-tendly";
export const workspaces: Workspace[] = [
  { id: WS, name: "agentdock", root_path: "/home/dev/agentdock", created_at: ago(90_000) },
];
const profile = (id: string, name: string, provider: EndpointProfile["provider"], model: string, effort?: string) =>
  ({
    id,
    name,
    provider,
    endpoint_url: "https://api.example.com",
    model,
    effort: effort ?? null,
    permission_mode: "trusted",
    secret_ref: "keyring",
    created_at: ago(50_000),
    usable: true,
  }) as EndpointProfile;
export const profiles: EndpointProfile[] = [
  profile("ep-max", "哈基米 Max", "claude_code", "claude-opus-4-6", "high"),
  profile("ep-pro", "哈基米 Pro", "claude_code", "claude-sonnet-4-6"),
  profile("ep-codex", "Codex 团队", "codex", "gpt-5.2-codex", "medium"),
  profile("ep-pi", "DeepSeek 直连", "pi", "deepseek-v3.2"),
];
const session = (id: string, title: string, extra: Partial<Session> = {}) =>
  ({
    id,
    workspace_id: WS,
    provider: "claude_code",
    title,
    status: "stopped",
    interaction_mode: "structured",
    created_at: ago(600),
    updated_at: ago(3),
    endpoint_profile_id: "ep-max",
    provider_session_id: null,
    error: null,
    ...extra,
  }) as Session;
export const brain = session(
  "brain-1",
  "超级 agent",
  new URLSearchParams(location.search).get("scene") === "composer" ? { status: "running" } : {},
);
const WORKTREE = "/home/dev/agentdock.worktrees/tendly-ticket-drawer-acceptance-from-row-and-details";
export const sessions: Session[] = [
  brain,
  session("s-2", "T-2 worker", { checkout_path: WORKTREE, checkout_branch: "tendly/ticketaccept" }),
  session("s-3", "T-3 worker", {
    checkout_path: "/home/dev/agentdock.worktrees/tendly-reserve-20",
    checkout_branch: "tendly/reserve-20",
  }),
  session("s-4", "T-4 worker", {
    provider: "codex",
    checkout_path: "/home/dev/agentdock.worktrees/tendly-drawer",
    checkout_branch: "tendly/drawer",
  }),
  session("s-5", "T-5 worker"),
  session("s-10", "T-10 worker", { provider: "pi" }),
  session("s-11", "T-11 worker", {
    checkout_path: "/home/dev/agentdock.worktrees/tendly-critical-path",
    checkout_branch: "tendly/critical-path",
  }),
  session("s-12", "T-12 worker", { endpoint_profile_id: "ep-pro" }),
  session("s-13", "T-13 worker"),
  session("s-r13", "T-13 · reviewer", { provider: "codex", endpoint_profile_id: "ep-codex" }),
  session("s-r14", "T-14 · reviewer", { provider: "codex", endpoint_profile_id: "ep-codex" }),
];

const cond = (label: string, extra: Partial<Acceptance> = {}): Acceptance => ({
  label,
  kind: "person",
  met: false,
  ...extra,
});
const CHECK = "cargo test --workspace && pnpm format:check && pnpm build:web && pnpm test";
const passed = (label: string, minutes: number): Acceptance =>
  cond(label, { kind: "command", run: CHECK, met: true, status: "passed", met_at: ago(minutes), judged_by: "tendly" });
const FAIL_OUTPUT = `running 412 tests
test api_tests::orchestrator_tests::quota_reserve_holds_dispatch_and_recovers_with_an_endpoint_override ... ok
test api_tests::orchestrator_tests::stale_reserve_is_refreshed_and_missing_figures_do_not_block_dispatch ... FAILED

failures:

---- api_tests::orchestrator_tests::stale_reserve_is_refreshed_and_missing_figures_do_not_block_dispatch stdout ----
thread 'api_tests::orchestrator_tests::stale_reserve_is_refreshed_and_missing_figures_do_not_block_dispatch' panicked at crates/server/src/api_tests/orchestrator_tests.rs:2611:5:
assertion \`left == right\` failed: {"error":"endpoint balance unavailable","endpoint_id":"0b0f6c0e-55d1-4a9e-9d0e-7b3a1f3f4f0e","retry_after_seconds":300}
  left: 503
 right: 200
note: run with \`RUST_BACKTRACE=1\` environment variable to display a backtrace

failures:
    api_tests::orchestrator_tests::stale_reserve_is_refreshed_and_missing_figures_do_not_block_dispatch

test result: FAILED. 411 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 48.12s
error: test failed, to rerun pass \`-p tendly-server --bin tendly-server\``;

let n = 0;
export function ticket(key: string, title: string, stage: Ticket["stage"], extra: Partial<Ticket> = {}): Ticket {
  n++;
  return {
    id: `t-${key}`,
    requirement_id: "",
    workspace_id: WS,
    key,
    title,
    task: `仓库 /home/dev/agentdock（Tendly）。你在自己的 worktree 里工作。先 git fetch && git merge --no-edit origin/main。\n\n${title}。\n\n做法：\n1. 先读 apps/web/src/features/OrchestratorPane.vue 和 TicketDetails.vue，弄清楚现在的结构。\n2. 只改布局与展示，不改任何行为和 API。\n3. 跑 pnpm format:check、pnpm build:web、pnpm test；若动了 Rust 再跑 cargo 全套。\n4. 提交信息末尾加 Co-Authored-By 行注明你所用的模型。\n\n重要：截图和测试一律用单独端口起临时服务，绝不要停止或重启用户正在使用的 Tendly 服务。`,
    deliverable: "code",
    stage,
    provider: "claude_code",
    endpoint_id: "ep-max",
    model: null,
    effort: null,
    isolated: true,
    scope: ["apps/web/src"],
    depends_on: [],
    depends_on_keys: [],
    acceptance: [],
    session_id: null,
    created_by: "brain",
    created_at: ago(400 - n),
    updated_at: ago(30 - n),
    start_error: null,
    permission_mode: "full_trust",
    ...extra,
  };
}

const usability: Ticket[] = [
  ticket("T-1", "工单分派时可选模型和思考深度", "delivered", {
    model: "claude-opus-4-6",
    effort: "high",
    effective_model: "claude-opus-4-6",
    effective_effort: "high",
    session_id: "s-1",
    base: "main",
    acceptance: [passed("全套检查", 190), cond("分派时能选模型", { met: true, met_at: ago(180), judged_by: "person" })],
    last_report: { id: 1, state: "ready", summary: "分派表单里可选模型与思考深度，已合并。", created_at: ago(200) },
  }),
  ticket("T-2", "工单抽屉与详情里直接验收：行内「验收」按钮、详情底部主动作，不必回到顶部「等你处理」", "review", {
    session_id: "s-2",
    activity: "idle",
    model: "claude-opus-4-6",
    effort: "high",
    effective_model: "claude-opus-4-6",
    effective_effort: "high",
    base: "main",
    push_to: ["tendly/ticketaccept"],
    checkout_path: WORKTREE,
    checkout_branch: "tendly/ticketaccept",
    acceptance: [passed("全套检查", 14), cond("抽屉里能直接验收", { met: true, met_at: ago(6), judged_by: "person" })],
    last_report: {
      id: 2,
      state: "ready",
      summary:
        "抽屉行和详情里都能验收：条件全满足时一键交付，否则打开详情给出「仍然验收」。改动在 apps/web/src/features/OrchestratorPane.vue、TicketAcceptanceButton.vue。",
      detail: "pnpm test 全过；cargo 未动。",
      created_at: ago(15),
    },
    delivery_report: {
      id: 2,
      state: "ready",
      summary:
        "抽屉行和详情里都能验收：条件全满足时一键交付，否则打开详情给出「仍然验收」。改动在 apps/web/src/features/OrchestratorPane.vue、TicketAcceptanceButton.vue。",
      created_at: ago(15),
    },
  }),
  ticket("T-3", "分派工单前预留端点额度（低于保留线不再派新工单）", "review", {
    session_id: "s-3",
    activity: "idle",
    provider: "claude_code",
    endpoint_id: "ep-pro",
    effective_model: "claude-sonnet-4-6",
    base: "tendly/pickmodel",
    push_to: ["tendly/reserve-20", "main"],
    checkout_path: "/home/dev/agentdock.worktrees/tendly-reserve-20",
    checkout_branch: "tendly/reserve-20",
    verifier_session_id: "s-v3",
    acceptance: [
      cond("全套检查", {
        kind: "command",
        run: CHECK,
        status: "failed",
        checked_at: ago(22),
        output: FAIL_OUTPUT,
        judged_by: "verifier",
        reruns: 2,
        verifier: {
          session_id: "s-v3",
          verdict: "real_failure",
          summary: "余额接口不可用时没有回退到「未知」，分派被错误拦下；不是环境问题。",
          issues: [
            "crates/server/src/orchestrator.rs:1627 把 503 当成了低于保留线",
            "缺少「数字缺失不拦分派」这条路径的处理",
          ],
          at: ago(20),
        },
      }),
      cond("docs/super-agent.md 写明保留线", {
        kind: "file",
        path: "docs/super-agent.md",
        met: true,
        status: "passed",
        met_at: ago(40),
        judged_by: "tendly",
      }),
      cond("低于保留线时有清楚的提示"),
    ],
    last_report: {
      id: 3,
      state: "ready",
      summary: "保留线按百分比或固定额度配置，低于时工单排队并在抽屉提示。",
      created_at: ago(41),
    },
  }),
  ticket(
    "T-4",
    "右侧工单抽屉/详情排版重理：统一工单行骨架、详情分区、长输出折叠、需求分组头进度，桌面与手机同样适配",
    "running",
    {
      session_id: "s-4",
      activity: "working",
      provider: "codex",
      endpoint_id: "ep-codex",
      model: "gpt-5.2-codex",
      effort: "high",
      effective_model: "gpt-5.2-codex",
      effective_effort: "high",
      base: "main",
      checkout_path: "/home/dev/agentdock.worktrees/tendly-drawer",
      checkout_branch: "tendly/drawer",
      last_progress_at: ago(4),
      acceptance: [cond("全套检查", { kind: "command", run: CHECK }), cond("工单抽屉排版清楚")],
      last_report: {
        id: 4,
        state: "progress",
        summary: "已合并三个分支并解决冲突，正在截 before 图。",
        created_at: ago(4),
      },
    },
  ),
  ticket("T-5", "超级 agent 可重命名、归档、删除", "running", {
    session_id: "s-5",
    activity: "stopped",
    endpoint_id: "ep-pro",
    effective_model: "claude-sonnet-4-6",
    stall: {
      kind: "quota",
      reason: "哈基米 Pro 额度用尽，3h51m 后重置",
      detail: "You've hit your usage limit · resets 18:00",
      session_id: "s-5",
      endpoint_id: "ep-pro",
      resets_at: new Date(Date.now() + 231 * 60_000).toISOString(),
      since: ago(9),
    },
    acceptance: [cond("全套检查", { kind: "command", run: CHECK }), cond("侧栏菜单里三项都可用")],
    last_report: { id: 5, state: "progress", summary: "重命名和归档已接好，删除还差确认弹窗。", created_at: ago(35) },
  }),
  ticket("T-10", "手机上的工单抽屉：底部抽屉手势与安全区", "running", {
    session_id: "s-10",
    activity: "idle",
    provider: "pi",
    endpoint_id: "ep-pi",
    effective_model: "deepseek-v3.2",
    last_report: {
      id: 10,
      state: "waiting",
      summary: "需要确认手势方向",
      question: "抽屉下拉关闭的阈值用 40px 还是跟随系统的 sheet 手势？",
      created_at: ago(12),
    },
    acceptance: [cond("手机上能单手操作")],
  }),
  ticket("T-11", "需求头显示关键路径与预计完成度", "review", {
    session_id: "s-11",
    activity: "idle",
    endpoint_id: "ep-max",
    model: "claude-opus-4-6",
    effort: "medium",
    effective_model: "claude-opus-4-6",
    effective_effort: "medium",
    base: "main",
    push_to: ["tendly/critical-path"],
    checkout_path: "/home/dev/agentdock.worktrees/tendly-critical-path",
    checkout_branch: "tendly/critical-path",
    reviewer: { session_id: "s-r11", provider: "codex", endpoint: "Codex 团队", model: "gpt-5.2-codex" },
    acceptance: [
      passed("全套检查", 18),
      cond("Cross-review", {
        kind: "review",
        status: "failed",
        checked_at: ago(9),
        judged_by: "verifier",
        verifier: {
          session_id: "s-r11",
          verdict: "blocking",
          summary: "关键路径在有取消工单时算错，预计完成度会超过 100%。",
          issues: ["apps/web/src/features/orchestrator.ts:512 没有跳过 cancelled 工单", "estimate 没有夹到 0–1 之间"],
          at: ago(9),
        },
      }),
    ],
    last_report: {
      id: 11,
      state: "ready",
      summary: "需求头加了关键路径和预计完成度，抽屉分组头同步显示。",
      detail: "pnpm test 全过（214 项）；截图在 docs/assets/ui-refresh/critical-*.png。",
      created_at: ago(19),
    },
  }),
  ticket("T-13", "复审进行中也能打开复审会话", "review", {
    session_id: "s-13",
    activity: "idle",
    endpoint_id: "ep-max",
    effective_model: "claude-opus-4-6",
    reviewer: { session_id: "s-r13", provider: "codex", endpoint: "Codex 团队", model: "gpt-5.2-codex" },
    acceptance: [
      passed("全套检查", 6),
      cond("Cross-review", {
        kind: "review",
        status: "running",
        checked_at: ago(7),
        output: "Under review by the verifier (s-r13).",
        review_retry: { round: { id: "round-13", reviewer: "s-r13" } },
      }),
    ],
  }),
  ticket("T-14", "复审失败时说清端点和原因，并能换端点重试", "review", {
    session_id: "s-14",
    activity: "idle",
    endpoint_id: "ep-max",
    effective_model: "claude-opus-4-6",
    reviewer: { session_id: "s-r14", provider: "codex", endpoint: "Codex 团队", model: "gpt-5.2-codex" },
    acceptance: [
      passed("全套检查", 12),
      cond("Cross-review", {
        kind: "review",
        status: "pending",
        checked_at: ago(2),
        output:
          "No verifier could review this: Reviewer turn failed on Codex 团队: request failed: HTTP 400 Bad Request",
        review_retry: {
          last_failure: {
            kind: "turn",
            endpoint: "ep-codex",
            endpoint_name: "Codex 团队",
            session: "s-r14",
            error: "request failed: HTTP 400 Bad Request",
            at: ago(2),
          },
        },
      }),
    ],
  }),
  ticket("T-12", "会话列表按最近活动排序", "running", {
    session_id: "s-12",
    activity: "working",
    endpoint_id: "ep-pro",
    effective_model: "claude-sonnet-4-6",
    last_progress_at: ago(27),
    watchdog_warning: "27 分钟无进展：一直在重跑 pnpm test，最后一次输出停在 orchestrator.test.mjs",
    acceptance: [cond("全套检查", { kind: "command", run: CHECK })],
    last_report: { id: 12, state: "progress", summary: "排序已改，正在补测试。", created_at: ago(31) },
  }),
  ticket("T-6", "验收失败时的分诊输出在详情里可读", "queued", {
    endpoint_id: "ep-pro",
    model: "claude-sonnet-4-6",
    effort: "medium",
    quota_reserve: {
      below_reserve: true,
      unknown: false,
      message: "哈基米 Pro 剩余 12%，低于 20% 保留线；可改派到其他端点或等额度恢复。",
    },
    waiting_for: {
      kind: "quota_reserve",
      endpoint: "哈基米 Pro",
      reason: "哈基米 Pro: below its quota reserve",
      position: 3,
    },
    acceptance: [cond("全套检查", { kind: "command", run: CHECK })],
  }),
  ticket("T-13", "并发满员：等 claude code max 空位", "queued", {
    endpoint_id: "ep-pro",
    waiting_for: {
      kind: "account_slots",
      endpoint: "claude code max",
      used: 3,
      limit: 3,
      reason: "claude code max: account concurrency is full (3/3)",
      position: 1,
    },
  }),
  ticket("T-14", "全局槽位满：等空闲 worker 槽位", "queued", {
    endpoint_id: "ep-pro",
    waiting_for: {
      kind: "global_slots",
      used: 4,
      limit: 4,
      reason: "all worker slots are busy (4/4)",
      position: 2,
    },
  }),
  ticket("T-15", "端点已停用（真正受阻，对照）", "queued", {
    endpoint_id: "ep-pro",
    blocked: "claude code max: cannot be used: the endpoint is disabled",
  }),
  ticket("T-7", "合并前回归：抽屉、详情、等你处理三处验收行为一致", "queued", {
    provider: "codex",
    endpoint_id: "ep-codex",
    depends_on: ["t-T-4", "t-T-5"],
    depends_on_keys: ["T-4", "T-5"],
    base: "tendly/drawer",
    acceptance: [cond("全套检查", { kind: "command", run: CHECK })],
  }),
  ticket("T-8", "发布 0.1.143", "queued", {
    endpoint_id: null,
    isolated: false,
    start_error: "无法创建 worktree：分支 tendly/release-0.1.143 已存在于 /home/dev/agentdock.worktrees/tendly-release",
  }),
  ticket("T-9", "把工单详情做成独立页面", "cancelled", {
    session_id: "s-9",
    activity: "stopped",
    checkout_path: "/home/dev/agentdock.worktrees/tendly-ticket-page",
    last_report: { id: 9, state: "progress", summary: "路由已加。", created_at: ago(300) },
  }),
];
const mobile: Ticket[] = [
  ticket("M-1", "浮动终端在手机上不遮挡输入框", "delivered", {
    session_id: "s-m1",
    acceptance: [passed("全套检查", 600)],
    last_report: { id: 21, state: "ready", summary: "终端浮层避开了键盘。", created_at: ago(620) },
  }),
  ticket("M-2", "会话切换器的滑动手势", "running", {
    session_id: "s-m2",
    activity: "working",
    endpoint_id: "ep-pro",
    effective_model: "claude-sonnet-4-6",
    last_report: { id: 22, state: "progress", summary: "左右滑动已能切换，正在调阻尼。", created_at: ago(2) },
  }),
  ticket("M-3", "代码块横向滚动", "queued", {
    depends_on: ["t-M-2", "t-T-4"],
    depends_on_keys: ["M-2", "T-4"],
    acceptance: [cond("全套检查", { kind: "command", run: CHECK })],
  }),
];
const plan: Ticket[] = [
  ticket("P-1", "用量数据：按端点、按天汇总请求数与 token，落到 usage_daily 表", "draft", {
    provider: "codex",
    endpoint_id: "ep-codex",
    model: "gpt-5.2-codex",
    effort: "high",
    base: "main",
    acceptance: [cond("全套检查", { kind: "command", run: CHECK })],
  }),
  ticket("P-2", "用量接口 GET /api/usage?from=&to=&endpoint=", "draft", {
    provider: "codex",
    endpoint_id: "ep-codex",
    depends_on: ["t-P-1"],
    depends_on_keys: ["P-1"],
    acceptance: [cond("全套检查", { kind: "command", run: CHECK })],
  }),
  ticket("P-3", "看板页面骨架与路由", "draft", { endpoint_id: "ep-pro", model: "claude-sonnet-4-6" }),
  ticket("P-4", "用量图表：按天柱状图、按端点堆叠，暗色与手机同样可读", "draft", {
    integration: true,
    depends_on: ["t-P-2", "t-P-3"],
    depends_on_keys: ["P-2", "P-3"],
    effort: "high",
    acceptance: [cond("图表在三套主题下都清楚")],
  }),
  ticket("P-5", "保留线提示接入看板：低于保留线的端点标出来", "draft", {
    provider: "pi",
    endpoint_id: "ep-pi",
    depends_on: ["t-P-2"],
    depends_on_keys: ["P-2"],
    isolated: false,
  }),
  ticket("P-6", "文档与发布说明", "draft", {
    endpoint_id: null,
    depends_on: ["t-P-4", "t-P-5"],
    depends_on_keys: ["P-4", "P-5"],
    isolated: false,
  }),
];
const search: Ticket[] = [
  ticket("Q-1", "会话内容全文索引", "delivered", {
    session_id: "s-q1",
    acceptance: [passed("全套检查", 900)],
    last_report: { id: 31, state: "ready", summary: "索引已建好。", created_at: ago(910) },
  }),
  ticket("Q-2", "搜索结果按工作区分组", "review", {
    session_id: "s-q2",
    activity: "idle",
    endpoint_id: "ep-codex",
    provider: "codex",
    effective_model: "gpt-5.2-codex",
    acceptance: [passed("全套检查", 30)],
    last_report: { id: 32, state: "ready", summary: "分组已做。", created_at: ago(31) },
  }),
  ticket("Q-3", "搜索框快捷键与最近搜索", "running", {
    session_id: "s-q3",
    activity: "working",
    endpoint_id: "ep-pro",
    effective_model: "claude-sonnet-4-6",
    last_report: { id: 33, state: "progress", summary: "快捷键已接。", created_at: ago(6) },
  }),
  ticket("Q-4", "搜索高亮在暗色下的对比度", "queued", {
    endpoint_id: "ep-pi",
    provider: "pi",
    depends_on: ["t-Q-3"],
    depends_on_keys: ["Q-3"],
  }),
  ticket("Q-5", "旧索引迁移", "cancelled", { last_report: null }),
];
const shipped: Ticket[] = [
  ticket("S-1", "模型检查面板", "delivered", { acceptance: [passed("全套检查", 3000)] }),
  ticket("S-2", "模型检查的并发与超时", "delivered", { acceptance: [passed("全套检查", 2900)] }),
];
const reviewLight: Ticket[] = [
  ticket("RL-1", "提取复审预算设置与数据结构", "delivered", {
    session_id: "s-rl1",
    provider: "codex",
    endpoint_id: "ep-codex",
    model: "gpt-5.2-codex",
    effective_model: "gpt-5.2-codex",
    risk: { tier: "R1", source: "default", history: [] },
    review_deferred_to: { id: "t-RL-3", key: "RL-3", title: "集成与端到端回归：统一交叉复审", stage: "review" },
    acceptance: [passed("cargo test -p tendly-domain", 45)],
    last_report: {
      id: 41,
      state: "ready",
      summary: "已新增 ReviewBudgetUsage 与设置校验，domain/persistence 单测通过。",
      created_at: ago(50),
    },
  }),
  ticket("RL-2", "实现复审工具调用次数与耗时上限", "delivered", {
    session_id: "s-rl2",
    provider: "codex",
    endpoint_id: "ep-codex",
    model: "gpt-5.2-codex",
    effective_model: "gpt-5.2-codex",
    risk: { tier: "R1", source: "default", history: [] },
    review_deferred_to: { id: "t-RL-3", key: "RL-3", title: "集成与端到端回归：统一交叉复审", stage: "review" },
    acceptance: [passed("cargo test -p tendly-server verifier_tests", 25)],
    last_report: {
      id: 42,
      state: "ready",
      summary: "已接入事件计数、超时钩子与限额提示，verifier_tests 通过。",
      created_at: ago(30),
    },
  }),
  ticket("RL-3", "集成与端到端回归：统一交叉复审", "review", {
    session_id: "s-rl3",
    activity: "idle",
    integration: true,
    provider: "codex",
    endpoint_id: "ep-codex",
    model: "gpt-5.2-codex",
    effective_model: "gpt-5.2-codex",
    depends_on: ["t-RL-1", "t-RL-2"],
    depends_on_keys: ["RL-1", "RL-2"],
    verifier_session_id: "s-v-rl3",
    acceptance: [
      cond("Cross-review", {
        kind: "review",
        met: true,
        status: "passed",
        checked_at: ago(5),
        met_at: ago(5),
        judged_by: "verifier",
        verifier: {
          session_id: "s-v-rl3",
          verdict: "pass",
          summary: "已合并检查 RL-1 与 RL-2 全部改动，集成逻辑与预算计数正确，在接近上限时提前提交了有限结论。",
          limited: true,
          uncovered: ["PreferencesPanel.vue 移动端窄屏折叠样式", "历史迁移 0046->0048 回滚演练"],
          budget: {
            tool_calls: 27,
            max_tool_calls: 30,
            duration_secs: 185,
            max_duration_secs: 300,
            warning_sent: true,
            limit_reached: false,
            timed_out: false,
          },
          at: ago(5),
        },
        review_retry: {
          requested: false,
          post_delivery: false,
          repair_attempts: 0,
          budget: {
            tool_calls: 27,
            max_tool_calls: 30,
            duration_secs: 185,
            max_duration_secs: 300,
            warning_sent: true,
            limit_reached: false,
            timed_out: false,
          },
        },
      }),
      cond("确认复审结果与交付范围"),
    ],
    last_report: {
      id: 43,
      state: "ready",
      summary: "已合入 RL-1 与 RL-2 并完成集成验证，进入统一交叉复审。",
      created_at: ago(18),
    },
  }),
];

export function view(
  id: string,
  title: string,
  status: RequirementView["requirement"]["status"],
  tickets: Ticket[],
  critical: string[],
  acceptance: Acceptance[] = [],
  goal = title,
): RequirementView {
  for (const item of tickets) item.requirement_id = id;
  const live = tickets.filter(item => item.stage !== "cancelled");
  const stages: Progress["stages"] = {};
  for (const item of live) stages[item.stage] = (stages[item.stage] ?? 0) + 1;
  const weight = { draft: 0, queued: 0, running: 0.4, review: 0.8, delivered: 1, cancelled: 0 };
  const conditions = [...acceptance, ...live.flatMap(item => item.acceptance)];
  return {
    requirement: {
      id,
      brain_session_id: brain.id,
      title,
      goal,
      priority: 0,
      status,
      acceptance,
      created_at: ago(420),
      updated_at: ago(3),
    },
    tickets,
    progress: {
      tickets: live.length,
      delivered: stages.delivered ?? 0,
      stages,
      estimate: live.length ? live.reduce((sum, item) => sum + weight[item.stage], 0) / live.length : 0,
      critical_path: critical,
      off_path: critical.length
        ? live.filter(item => item.stage !== "delivered" && !critical.includes(item.key)).map(item => item.key)
        : [],
      acceptance: { met: conditions.filter(item => item.met).length, total: conditions.length },
      requirement_acceptance: { met: acceptance.filter(item => item.met).length, total: acceptance.length },
    },
  };
}
export const requirements: RequirementView[] = [
  view(
    "r-review-light",
    "复审减重：集成统一复审与预算控制",
    "active",
    reviewLight,
    ["RL-3"],
    [cond("R0/R1 组成单跳过独立复审并由集成单统一复审")],
    "集成单统一复审 R0/R1 组成单，并为复审员限定改动范围、工具调用次数上限（30 次）与时长上限（300 秒）。",
  ),
  view(
    "r-usability",
    "超级 agent 易用性：工单处直接验收、超级 agent 可重命名/归档/删除",
    "active",
    usability,
    ["T-4", "T-7", "T-8"],
    [cond("人在工单抽屉/详情里就能验收"), cond("超级 agent 能重命名、归档、删除")],
  ),
  view(
    "r-mobile",
    "手机端体验打磨",
    "active",
    mobile,
    ["M-2", "M-3"],
    [
      cond("三个主题下手机截图都清楚", {
        kind: "command",
        run: "pnpm shots:mobile",
        status: "failed",
        checked_at: ago(50),
        output: "Error: page.goto: net::ERR_CONNECTION_REFUSED at http://127.0.0.1:5173/\n    at shots.mjs:12:14",
      }),
      cond("单手能完成切换会话和验收"),
    ],
    "手机上的终端、会话切换和代码块都要顺手：终端浮层不遮挡输入框，左右滑动切换会话，代码块能横向滚动而不撑破页面。",
  ),
  view(
    "r-usage",
    "端点用量看板",
    "draft",
    plan,
    [],
    [cond("能看到每个端点每天用了多少")],
    "在设置里加一个用量看板：按端点、按天看请求数和 token 用量，低于保留线的端点一眼能看出来；桌面和手机都能用，不引入新的图表库。",
  ),
  view("r-search", "会话全文搜索", "active", search, ["Q-3", "Q-4"], [cond("能按关键词找到半年前的会话")]),
  // Under way though every ticket is delivered: its own condition still waits for the person.
  view(
    "r-all-delivered",
    "插件目录与安装向导",
    "active",
    [
      ticket("G-1", "插件目录页", "delivered", { acceptance: [passed("全套检查", 300)] }),
      ticket("G-2", "安装向导三步流程", "delivered", { acceptance: [passed("全套检查", 200)] }),
      ticket("G-3", "安装失败的回滚", "delivered", { acceptance: [passed("全套检查", 120)] }),
    ],
    [],
    [cond("在一台新机器上从零装好一个插件")],
  ),
  // Finished, listed as the server does (priority, then the oldest first);
  // `updated_at` is when each turned done or cancelled.
  finishedAt(view("r-probe", "端点模型检查", "done", shipped, []), 2880, 1500),
  finishedAt(
    view("r-sidebar", "会话侧栏按工作区分组", "done", [ticket("W-1", "侧栏分组与折叠", "delivered")], []),
    2600,
    25,
  ),
  finishedAt(view("r-page", "工单独立页面（放弃）", "cancelled", [], []), 2400, 900),
  finishedAt(
    view("r-contrast", "深色主题对比度修正", "done", [ticket("K-1", "暗色下次要文字对比度", "delivered")], []),
    2200,
    240,
  ),
  finishedAt(
    view("r-export", "会话导出为 Markdown", "done", [ticket("X-1", "导出按钮与文件名", "delivered")], []),
    2000,
    1900,
  ),
  ...(
    [
      ["工作区固定与排序", 90, 3],
      ["终端字体跟随设置", 150, 1],
      ["审批弹窗键盘操作", 1500, 2],
      ["端点配额提醒文案", 1700, 4],
      ["会话标题自动生成", 3100, 2],
      ["Windows 路径兼容", 4400, 5],
      ["复制代码块按钮", 5800, 1],
      ["更新提示走官方源", 7300, 2],
      ["工单详情折叠长输出", 8600, 3],
      ["安装脚本校验签名", 10100, 2],
    ] as const
  ).map(([title, finished, count], index) =>
    finishedAt(
      view(
        `r-old-${index}`,
        title,
        "done",
        Array.from({ length: count }, (_, n) => ticket(`O${index}-${n + 1}`, `${title} ${n + 1}`, "delivered")),
        [],
      ),
      finished + 600,
      finished,
    ),
  ),
];

/** A finished requirement created and finished the given minutes ago. */
function finishedAt(item: RequirementView, created: number, finished: number): RequirementView {
  item.requirement.created_at = ago(created);
  item.requirement.updated_at = ago(finished);
  return item;
}

// `?scene=slots`: T-4 runs and holds a slot, and T-3's worker is in a turn after
// its ticket was delivered and holds none. Every other running ticket waits in
// the queue. `&slots=mixed` adds a review, a repair and two tickets of another
// super agent; `full` and `paused` are that with no slot left and with dispatch
// paused; `unknown` is a server that does not count the slots.
const slotsQuery = new URLSearchParams(location.search);
const slotsScene = slotsQuery.get("scene") === "slots";
const slotsLook = slotsQuery.get("slots") ?? "";
if (slotsScene) {
  requirements.splice(0, requirements.length, ...requirements.filter(item => item.requirement.id === "r-usability"));
  for (const item of requirements[0].tickets) {
    if (item.key === "T-3") Object.assign(item, { stage: "delivered", activity: "working", run: { tool: "Edit" } });
    else if (item.stage === "running" && item.key !== "T-4")
      Object.assign(item, { stage: "queued", session_id: null, activity: undefined, stall: null });
  }
}
const slotHolders: SlotHolder[] = requirements
  .flatMap(item => item.tickets)
  .filter(item => item.stage === "running" && !item.stall)
  .map(item => ({
    id: item.id,
    key: item.key,
    title: item.title,
    requirement_id: item.requirement_id,
    endpoint_id: item.endpoint_id ?? null,
    work: "worker",
  }));
if (slotsScene && ["mixed", "full", "paused"].includes(slotsLook)) {
  const held = (key: string, title: string, work: SlotHolder["work"], endpoint_id: string) => ({
    id: `t-${key}`,
    key,
    title,
    requirement_id: "r-usability",
    endpoint_id,
    work,
  });
  slotHolders.push(
    held("T-2", requirements[0].tickets.find(item => item.key === "T-2")!.title, "repair", "ep-max"),
    held("T-1", requirements[0].tickets.find(item => item.key === "T-1")!.title, "review", "ep-codex"),
    held("API-7", "导出接口补分页", "worker", "ep-pi"),
    held("API-9", "导出接口的限流", "review", "ep-codex"),
  );
}
const slotsInUse = {
  total: slotHolders.length,
  reviews: slotHolders.filter(item => item.work === "review").length,
  repairs: slotHolders.filter(item => item.work === "repair").length,
  by_endpoint: slotHolders.reduce<Record<string, number>>((all, item) => {
    if (item.endpoint_id) all[item.endpoint_id] = (all[item.endpoint_id] ?? 0) + 1;
    return all;
  }, {}),
  tickets: slotHolders,
};

// `?scene=composer`: the brain's conversation connects (offline), so the
// composer's target strip and a parked message's withdraw buttons can be shown.
const composerScene = new URLSearchParams(location.search).get("scene") === "composer";
const brainConversation = {
  mode: "structured",
  running: true,
  events: [
    { type: "ready", seq: 1 },
    { type: "message", seq: 2, id: "u-1", role: "user", text: "T-5 的评估结论出来了吗？" },
    {
      type: "message",
      seq: 3,
      id: "a-1",
      role: "assistant",
      text: "出来了：T-5 的重命名与归档已就绪，删除仍差确认弹窗。",
    },
  ],
};
const composerAnswers: [RegExp, unknown][] = composerScene
  ? [
      [/^\/sessions\/brain-1\/conversation$/, brainConversation],
      [
        /^\/sessions\/brain-1\/conversation\/(message|steer)$/,
        (body: { id?: string }) => ({
          accepted: true,
          id: body.id,
          message_id: body.id,
          delivery: "parked",
          reason: "Waiting for an active session",
        }),
      ],
      [/^\/orchestrator\/brains\/[^/]+\/recent-refs$/, { refs: [] }],
      [/^\/orchestrator\/brains\/[^/]+\/objects\//, { message: { delivery: "parked" } }],
      [/^\/orchestrator\/brains\/[^/]+\/messages\/[^/]+\/withdraw$/, { withdrawn: true, delivery: "withdrawn" }],
    ]
  : [];
const answers: [RegExp, unknown][] = [
  ...composerAnswers,
  [
    /^\/orchestrator\/requirements/,
    { requirements: new URLSearchParams(location.search).has("empty") ? [] : requirements },
  ],
  [/^\/orchestrator\/endpoint-holds/, { holds: [] }],
  [
    /^\/orchestrator\/settings/,
    {
      slots: slotsLook === "full" ? slotHolders.length : slotsScene ? 8 : 4,
      paused: slotsLook === "paused",
      ...(slotsScene ? { per_endpoint: { "ep-codex": 2, "ep-pi": 2 } } : {}),
      slots_in_use: slotsLook === "unknown" ? undefined : slotsInUse,
      check_timeout_secs: 900,
      brain_window_ms: 800,
      native_chat_limit: 32,
      idle_stop_minutes: 15,
      review_max_tool_calls: 30,
      review_max_duration_secs: 300,
      quota_reserve_percent: 20,
      // The read-only native-chat count the drawer shows beside the slots.
      native_chats: { running: 5, limit: 32, activity: { working: 3, idle: 2 }, released: 0 },
    },
  ],
  [
    /^\/preferences/,
    {
      auto_deliver_low_risk: true,
      cross_review: true,
      auto_repair: true,
      review_effort: "medium",
    },
  ],
  [
    /^\/orchestrator\/brains/,
    {
      brains: [
        {
          session: brain,
          running: 3,
          waiting: 5,
          requirements: [],
          worker_session_ids: [],
          ticket_sessions: [
            { session_id: "s-13", ticket_key: "T-13", role: "worker" },
            { session_id: "s-r13", ticket_key: "T-13", role: "reviewer" },
            { session_id: "s-r14", ticket_key: "T-14", role: "reviewer" },
          ],
        },
      ],
    },
  ],
  [
    /^\/endpoint-profiles\/[^/]+\/ticket-options/,
    {
      models: [
        { id: "claude-opus-4-6", name: "Claude Opus 4.6", efforts: ["low", "medium", "high"] },
        { id: "claude-sonnet-4-6", name: "Claude Sonnet 4.6", efforts: ["low", "medium", "high"] },
      ],
      default_model: "claude-sonnet-4-6",
      efforts: ["low", "medium", "high"],
    },
  ],
  [/^\/endpoint-profiles/, profiles],
  [/^\/workspaces/, workspaces],
  [/^\/sessions$/, sessions],
];
const reply = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });
window.fetch = async (input, init) => {
  const url = new URL(typeof input === "string" ? input : input instanceof URL ? input.href : input.url, location.href);
  if (!url.pathname.startsWith("/api/")) return reply({ error: "preview" }, 404);
  const path = url.pathname.slice(4);
  const answer = answers.find(([pattern]) => pattern.test(path));
  if (!answer) console.info("preview: unanswered", path);
  const sentBody = typeof init?.body === "string" ? JSON.parse(init.body) : {};
  const body = typeof answer?.[1] === "function" ? (answer[1] as (body: unknown) => unknown)(sentBody) : answer?.[1];
  return answer ? reply(body) : reply({ error: "Not in the preview" }, 404);
};
// The brain's conversation never connects, so the drawer beside it is what is
// shown -- except in the composer scene, where the socket opens at once and
// `window.shotSocket.say(text)` adds a reply from the brain.
window.WebSocket = class extends EventTarget {
  readyState = 0;
  onopen: (() => void) | null = null;
  onmessage: ((event: { data: string }) => void) | null = null;
  onerror = null;
  onclose = null;
  binaryType = "arraybuffer";
  constructor() {
    super();
    if (!composerScene) return;
    (window as unknown as { shotSocket: unknown }).shotSocket = this;
    setTimeout(() => {
      this.readyState = 1;
      this.onopen?.();
    });
  }
  say(text: string) {
    const seq = Date.now();
    this.onmessage?.({ data: JSON.stringify({ type: "message", seq, id: `a-${seq}`, role: "assistant", text }) });
  }
  send() {}
  close() {}
} as unknown as typeof WebSocket;
