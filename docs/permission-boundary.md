# 权限边界

## 不由 Tendly 实现的部分

- Claude Code 的工具授权和确认
- Codex 的 sandbox、命令确认和信任设置
- provider 对工具调用的具体语义
- provider 对危险命令的判断

这些能力由各自 CLI 原生实现。Tendly 只启动 CLI、显示原生提示、透传用户输入，并保留原始事件和输出。

## 统一抽象映射

Tendly 只提供一组最小公共语义，不试图覆盖两个 provider 的全部权限模型：

```text
PermissionMode
├── native       使用 provider 默认行为
├── interactive  尽量要求 provider 在危险操作前询问
├── trusted      使用 provider 支持的信任/自动执行模式
└── blocked      Tendly 不启动或停止当前 session
```

`interactive`、`trusted` 和 Claude Code 专用的 `plan` 不是跨 provider 的强保证，而是启动意图。adapter 必须返回实际映射结果；Codex 对不支持的 `plan` 直接拒绝：

```text
requested: interactive
provider:  codex
effective: native-interactive
supported: true
```

如果某个 provider 不支持目标模式，Tendly 应明确显示“已降级为 native”，不能静默伪造安全性。

切换大脑客户端（`PUT /api/orchestrator/brains/:id/client`）时，按目标客户端应用角色权限。Claude Code 只留只读工具，Codex 关 shell，Antigravity 固定使用结构化对话的[权限闸](super-agent.md#antigravity-当大脑)。Tendly MCP 工具仍按角色配置，待审批由人处理完后才能切换。

运行中的确认事件也使用最小公共模型：

```text
PermissionRequest {
  tool_kind,
  summary,
  target,
  risk_hint,
  provider_payload,
}
```

UI 只需要支持 `approve_once`、`approve_session`、`deny`、`cancel` 四类动作；具体动作由 adapter 转成 Claude Code/Codex 的原生输入或配置。

## Tendly 必须负责的部分

- workspace 根目录和路径 canonicalization
- 子进程/进程组生命周期与强制回收
- session 级环境变量和 credential 注入
- CPU、内存、磁盘和超时限制
- WebSocket 身份认证、断线恢复和审计
- 不把 secret 写入日志、事件流或前端状态

这不是第二套 Agent 权限系统，而是远程宿主机的基础运行边界。默认不自动传入 provider 的危险 bypass 选项；`trusted` 必须由用户明确选择，并显示 provider 和实际生效模式。

## 工单 worker 的 Git 边界

worker 的角色说明要求它留在分配的 checkout，禁止切换分支、新建 worktree 或改动用户主工作区。在自己的隔离 worktree 可以 cherry-pick、提交和本地 rebase。远程推送只可快进更新工单 `push_to` 指定的 `origin` 现有分支，或新建 `push_to` 中以 `refs/tags/<名称>` 明确授权的 tag（远端已有同名 tag 时拒绝，不可移动或删除）。角色说明禁止 `--force`、`--force-with-lease`、带 `+` 的 refspec、`--no-verify` 和删除远程分支。

Tendly 为新建工单 worktree 配置单独的 `pre-push` hook。它按远端报告的旧提交检查祖先关系，拒绝其他 remote、未列出的分支或 tag、删除、新建远端分支和非快进更新；已授权的 tag 只能新建，远端已存在同名 tag 一律拒绝。拦截信息会说明这是工单 worktree 的推送保护，并给出处理办法：到主仓库推送，或在工单 `push_to` 里授权。配置作用于工单 worktree，主工作区沿用原 hooks 路径。Windows 上由 Git for Windows 自带的 sh 执行无扩展名的 hook。共享 checkout 只使用角色说明，不改该 checkout 的 Git 设置。

Git 只向 hook 提供推送涉及的 ref 和提交，命令行上的 force 标志由角色说明约束。hook 依赖 Git 调用它，拥有宿主机权限的进程能绕过 hook 或直接使用远端 API。需要对这类调用强制保护时，在远端分支保护中限制推送者、强推和删除。

## 验收 agent 的边界

超级 agent 的验收 agent（`verifier` 角色，见 [超级 agent](super-agent.md#验收-agent)）只做判断，不做判定：`command` 条件是否通过只看 Tendly 自己执行得到的退出码，验收 agent 的工具不接受对 `command` 的 `pass`；它能做的是请求 Tendly 重跑（每轮最多 2 次）或提议只在原命令前加包装的等价命令（记录在条件上、界面可见）。它在 worker 的 worktree 里运行，Claude Code 下没有编辑工具；Tendly 在它给 `pass` 或请求重跑时比对 worktree 快照，代码变了就拒绝。人的勾选和「仍然验收」始终优先。

## 工单 worker 和验收 agent

批准启动后，Tendly 为工单 worker 和验收 agent 选择全信任模式。它们的会话里没有人值守：逐条审批只会让工单卡在一条只读的 `ps` 上，和卡在一次部署上没有区别。每次启动、接续或换端点重启都重新应用该模式，优先于端点和普通会话的权限偏好。有没有独立 worktree 都一样——共享目录里的 worker 也直接执行命令，`isolated: false` 的工单（交付物是文件、结论、机器外的事）不再退化成等待审批。「只读」「不要碰生产」这类限制写在任务说明和角色说明里，由模型遵守；Tendly 自己仍守住 worktree、分支和推送边界（见下）。端点上显式选了更严的模式才例外：`blocked` 仍然拒绝启动，Claude Code 的 `plan` 保持只读规划、不升级成全信任。

| 客户端 | 实际启动设置 |
| --- | --- |
| Claude Code | `--permission-mode bypassPermissions`，结构化模式同时传入 `--allow-dangerously-skip-permissions`。验收 agent 的工具限制仍适用。端点选 `plan` 时改为 `--permission-mode plan`。 |
| Codex | app-server 使用 `-c approval_policy="never"` 和 `-c sandbox_mode="danger-full-access"`，创建或接续 thread 与提交 turn 时也传入相应的策略。 |
| Gemini / Antigravity | 使用 ACP，创建或接续会话后在首次 prompt 前发送 `session/set_mode`，`modeId` 为 `auto`。 |
| Pi | 使用 `--mode rpc`，工具默认直接运行，无独立的权限模式参数。 |

客户端的全信任不等于它永不发问。所以 worker 和验收 agent 的会话里，客户端发来的普通权限请求由 Tendly 自己按「允许」回答，并把它写成一条已解决的记录（“已自动允许”），不弹给人、不计入待审批、不通知大脑。

**例外：客户端自己声明的硬停。**有些请求客户端明确标记为“不可自动允许”，这类不代答，照常变成「等你审批」交给人。Tendly 只看客户端给出的结构化字段，不靠命令文本或理由措辞猜（同一句话没有那个字段，就仍然是普通请求）：

| 客户端 | 硬停的结构化标记 |
| --- | --- |
| Claude Code | `classifier_approvable: false`（有安全检查需要人批，例如它读不出目标变量的 `rm`；`true` 表示涉及的检查都可自动批），或 `decision_reason_type: "classifier"`（auto 模式的安全检查把人叫来）。这两个字段的含义由 Claude Code 自己的协议定义，老版本不发就没有标记。 |
| Codex | `item/commandExecution/requestApproval` 的 `kind: "humanCommand"`：一项必须由人当面决定的 managed checkpoint（Codex 只发给在 `initialize` 里声明 `requiredHumanApproval` 能力的客户端；Tendly 目前不声明，所以这类请求通常发不出来，真发来时交给人）。文件修改与权限请求没有这类标记。 |
| Gemini / Antigravity、Pi | 目前没有声明硬停的结构化字段（agy 的 `session/request_permission` 只用 allow/reject 选项；pi 的扩展确认也没有），所以它们的权限请求都会被自动允许；需要人做决定的**提问**仍然找人。 |

客户端的**提问**在任何情况下都仍然找人：Claude Code 的 `AskUserQuestion`、Codex 的 `item/tool/requestUserInput`、agy 与 pi 的提问和表单。客户端要求必须在自己对话框里回答、卡片展示不了的请求（Claude Code 的 `requires_user_interaction` 与 `request_user_dialog`）仍按原样拒绝并让这次工具调用失败：Tendly 没有能展示它的界面。普通交互会话不变：那里的权限请求照旧由人决定，`approve_once` / `approve_session` / `deny` / `cancel` 由适配器转成客户端的原生决定。

工单详情里的「权限」一行写明这个 worker 实际跑在什么模式下：`Full trust` 表示上面的全信任，端点更严时显示端点自己的模式（如 `plan`）。

Antigravity 大脑不受全信任影响：固定 agy 的 `default` 模式，Tendly 只放行 `mcp_tendly_*`，其余权限请求一律拒绝，见 [超级 agent · Antigravity 当大脑](super-agent.md#antigravity-当大脑)。

worktree 只决定工作目录和 Git 隔离范围，不是信任的前提。客户端的全信任模式可能允许其访问该目录以外的文件，Tendly 不会为每条命令独立实施文件系统沙箱。大脑只收到待审批的报告，它的工具没有批准权限。
