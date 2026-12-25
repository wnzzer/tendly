# 超级 agent

一个常驻的调度会话（大脑）接需求、拆工单，把工单派给 Claude Code / Codex / Pi / Gemini 执行，并把需要人处理的事集中到一处。Tendly 不做 agent loop：调度只用各家已有的命令和事件，账本存在 SQLite，执行会话都是可以随时点进去接管的真实会话。返回 [README](../README.md)。

## 角色（已实现）

| 角色 | 能用的客户端 | Tendly 工具 | 原生工具 |
| --- | --- | --- | --- |
| 大脑 `brain` | 四家都可以 | `tendly_ticket`、`tendly_status`、`tendly_list`（含各端点余额与额度）、`tendly_session`、`tendly_note`、`tendly_usage`、`tendly_balance`、`tendly_endpoint` | 能用启动参数收窄的就收窄：Claude Code 只留 Read / Grep / Glob，Codex 关掉 shell、保留改代码。Antigravity 和 Pi 收不窄，保留自己的工具，照常询问；大脑说明要求它把活派出去 |
| 执行者 `worker` | 四家都可以 | `tendly_status`、`tendly_report`、`tendly_usage`、`tendly_show`（仅限自己 worktree 内的文件与自身会话/Git 变更） | 各家自带；在自己的 worktree 里以 `trusted` 运行（见下） |

细节见 [Agent tools · Roles](agent-tools.md#roles)。角色只能在会话停止时设置（`PUT /api/sessions/:id/role`）。

## Antigravity 当大脑

新建超级 agent 时可选择 Antigravity。Tendly 沿用端点指向的 Gemini 账号目录。若端点显示未登录，先在设置的官方账号页刷新登录状态。

- **角色**：完整的大脑说明（含 MCP instructions，agy 不会把它读进提示词）和备忘快照，通过 ACP `session/new` 的 `_meta.antigravity.systemPrompt.append` 写入；`/clear` 新开会话时再写一次，`session/resume` 不带（再带会叠加、不会替换）。`initialize` 没有宣告 `systemPrompt.append` 时拒绝以大脑启动。
- **MCP 与收件箱**：新建、接续和 `/clear` 都通过 ACP 的 `mcpServers` 注册 Tendly 的会话级 MCP，使用与其他大脑相同的工具和工单账本。worker 汇报、待审批通知、忙时合并和持久汇报游标走下文的共用收件箱。
- **权限**：agy 的原生工具去不掉，Tendly 也不替它拦：它按端点和偏好的权限模式运行，要用工具时照常问人。
- **插话**：回合进行中再发 `session/prompt`，agy 会把它并入当前回合，并立即以不带 usage 的 `end_turn` 回答之前的 prompt；只有最新一个 prompt 的回答才结束回合。agy 拒绝并入时，这条消息改为下一轮发出。

## 已定的决策

| 问题 | 决定 |
| --- | --- |
| 执行会话权限 | 执行者在自己的 worktree 里用 `trusted`（已实现：启动时切到不询问模式），不隔离的执行者按你的默认设置；大脑保持各自的权限模式。Pi 本来就不问。 |
| 大脑默认客户端 | Claude Code；四家都可以选。 |
| 几个超级 agent | 任意多个，各有名字、一段对话和自己的需求与工单；槽位全局共用。默认名称为「超级 Agent」，不会跟随消息变长。可以在当前聊天切换客户端，也可以新建并交接。 |
| 选端点 | 没有默认端点。新建超级 agent 必须明确选一个可用端点（预选这个客户端上次用过且仍可用的；不可用的置灰写原因）。大脑给每张工单写 `endpoint_id`（缺了 `tendly_ticket` 拒绝），按 `tendly_list endpoints` 里的 `usable`、余额和额度选；读数过期先刷新。派发时可按额度、并发及近期故障改派备选端点。所有候选都不可用时，工单留在队列并显示原因。见 [端点配置](endpoint-profiles.md)。 |
| 没汇报 | 一轮正常结束却没 `tendly_report`：提醒一次，并把它的最后一条回复附在提醒里；提醒后的下一轮仍不汇报（或提醒送不出去、工具根本不可用，如 Gemini 缺 tendly 工具），工单标为受阻 `stall.kind = unreported`（「已空闲但未汇报」），写一条 `blocked` 汇报唤醒大脑，详情里是 worker 的最后回复。大脑用 `tendly_ticket adopt_report`、用户点行上的「采纳为交付汇报」，都会把这条回复记成 worker 的 `ready` 汇报，之后走复审和交付；也可以发消息让它补报，或重启工单。两个阶段之间，工单行显示灰字"空闲·未汇报"，不同于运行中（已实现）。 |
| 复审员没交结论 | 复审员一轮正常结束、本轮复审仍是“复审中”且没有 `tendly_verdict`：提醒一次（附它的最后回复）；提醒的那一轮仍无结论（或提醒送不出去），这次复审按失败记录，原因写“复审员未提交结论”，沿用复审的退避与换端点重试，再由新复审员复审，不会一直挂在“Under review by the verifier”（已实现）。 |
| worker 中断 | 额度用尽、被限流、认证失败、回合失败或进程自己退出：工单仍是 `running`，但标为受阻（`stall`，带原因和重置时间），在「等你处理」显示，受阻时释放槽位。额度、限流和鉴权故障优先自动换端点，无法继续时由调度器发出 `blocked` 汇报；额度、限流、认证这三类还会暂停该端点派新工单，到重置时间为止（没给时间就分别暂停 1 小时、5 分钟、30 分钟）（已实现，见下文「Worker 中断与换端点续做」）。 |
| 已开工的单换人 | 不取消重建，用 `restart` 换客户端或端点：同一个 worktree 和分支，起新的 worker 会话接着做，旧会话留着可查看（已实现）。 |
| 取消工单 | 取消一张单（或整个需求）时，Tendly 中断它的 worker 正在跑的回合、撤回它在等的权限确认、停掉会话，槽位随即空出给排队的单；worktree、分支和没提交的改动都保留，会话记录也留着可查看。取消结果（`tendly_ticket cancel` 返回的 `worker` / `workers`）和界面都注明「worker 已停止，工作目录保留在 <worktree 路径>」。停不下来（客户端还在关）时取消照常生效但报冲突，再取消一次会再停（已实现）。 |
| 某家做不到的 | 按 `/api/clients` 的 `capabilities` 明确降级并写明原因，不伪造（已实现）。 |
| P0 是否接飞书 / GitLab | 不接，P2 再做。 |
| 人发起的操作 | 一般不弹确认；只有两类会先问一句：取消工单或需求（停 worker、不可恢复），以及打断一个正在回合中的 worker（中断，或换端点续做）。大脑建的单默认是草案，人批准后才开工（"自动开工"开关默认关）。 |

## 大脑的唤醒与汇报合并

| 事件 | 投递给大脑 |
| --- | --- |
| worker 的 `progress` | 每条都写入账本并显示在界面，但**不单独唤醒大脑**。同一张工单的连续进度折叠成最新一条；大脑下一次有事要处理时，随批附上每张工单最新的一行待送进度。 |
| `ready`、`blocked`、worker 的 `failed`、stall | 进入决策批次。直接报 `failed` 表示 worker 无法继续。系统负责的端点切换只写入工单，达到自动切换上限或无备选时才投递受阻通知。 |
| worker 提问 | 用 `waiting` 和 `question` 提交，问题随批交给大脑，也对人可见。带问题的 `waiting` 是要人决定的，必须唤醒。可附 `options`（一键答复）、`command`（复制按钮）和只读 `check`（Tendly 定时检测，成立即自动答复并让 worker 继续），见 [agent-tools.md](agent-tools.md)。机械问题大脑可用 `tendly_session message` 代答，工单行显示“大脑已代答”。 |
| `waiting` 但没有问题 | worker 在等 Tendly 或外部工作（例如依赖的工单还没交付、别处还在跑），调度器会接手，不唤醒大脑，只留在账本和界面。`no_action` 同样留在账本和界面。 |
| 启动失败、额度低于保留线 | 启动失败随批通知，同一工单以相同错误重试时合并为一次。低于保留线时优先自动移走编码工单。仍需处理的额度提醒随批送达。 |
| 验收结果 | 自动修复期间，阻塞清单发回原 worker，修复汇报和复审结果留在工单。自动修复停止、强制交付后的复审发现阻塞、文件检查失败、命令失败时，进入决策批次。单项验收通过会更新工单。 |
| 需求全部交付 | 最后一张有效工单交付且需求本身的条件满足时，随批通知大脑。 |
| 原生权限审批 | 这是唯一按需唤醒的 `progress`：大脑空闲时立即投递审批通知，大脑忙时在回合结束后投递。人通过面板处理的审批始终即时呈现。 |

大脑忙时到达的事件积在收件箱，回合结束后合成一条消息。大脑空闲时，从首条决策事件开始计时，短窗口内的事件合成一条。窗口默认 **5 秒**，可以用 `GET /api/orchestrator/settings` 读取现有设置，再用 `PUT /api/orchestrator/settings` 写回并设置 `brain_window_ms`（0 到 60000，0 表示空闲时立即投递）。同一窗口里不同工单的决策事件合并成一次唤醒；没有决策事件时，progress 再新也不会叫醒大脑。原生审批通知可提前送出已积累的一批。停止或归档的大脑等人重新打开后再收到汇报。

换端点或客户端重启时，旧 worker 的会话和它已写入账本、但还没投递的汇报都保留。这些汇报仍会送到大脑，并注明“来自已被替换的 worker”，避免大脑把旧状态当成当前 worker 的话。投递游标也落在账本里，进程重启后从游标继续：已记下的汇报不会重发，游标之后的汇报不会丢。完整汇报仍可在工单详情中查看。

## 在当前聊天切换客户端

从输入框的端点菜单选择客户端和端点，确认「在当前聊天切换」。当前轮次结束后才切换，等待时可以取消。有审批或问答时先处理。会话 ID、名字、目录、消息署名、需求、工单和收件箱保持不变。新客户端按目标端点重新启动，收到近期对话和未完成工作摘要。已受理的消息按原顺序继续投递。若启动失败，先查看聊天内的错误，再手动启动或切回其他端点。系统不会自动重发摘要。

## 交接到其他客户端

在跨客户端的确认框中选「新建超级 Agent 并交接…」，再次确认后会执行以下操作。

- 在目标客户端和端点上新建一个 brain 会话（新的大脑目录），原会话的对话复制进来；最近的对话原文（最多 64 KiB，与换端点相同的 carried transcript）随第一条消息发出。第一条消息写明交接来源，并列出接手的需求和工单（最多 12 KiB）。
- 原 brain 名下所有**未完成**（不是 done/cancelled）的需求移到新 brain：`requirements.brain_session_id` 和 `orchestration_objects` 的父引用一起改，工单、worker、汇报都跟着需求走；原 brain 用 `tendly_spawn` 起的会话（`agent_children`）也移过去。汇报游标 `brain_deliveries` 复制给新 brain，已经告诉过原 brain 的汇报不会重发，之后的汇报和收件箱只发给新 brain。已结束的需求留在原 brain，作为历史。备忘是全局或工作区级的，不归某个 brain，不用迁移。
- 原 brain 停止，对话末尾记一条 `handed_off`，`orchestration_objects` 里标记 `superseded_by` 指向新 brain（新 brain 的 `replaces` 指回来）；不删除、不归档。界面上显示「这个超级 agent 已交接」，并可以打开新的超级 agent。
- 原 brain 正在跑一轮时不打断：交接排进 restart 的同一个队列，这一轮结束后执行；排队期间可以取消。排队时发给原 brain 的消息，交接后转给新 brain。
- 不能交接给同一个客户端（同一客户端换端点仍用端点菜单），也不能交接给 terminal；已经交接过的 brain 不能再交接。

大脑也可以自己发起：`tendly_session` `{action:"handoff", provider, endpoint_id, model?}`。Tendly 先在窗口里请人确认，确认后等这一轮结束再交接。

接口：`POST /api/orchestrator/brains/:id/handoff {provider,endpoint_profile_id,model?,title?}` 返回 `{handoff:"done",session}` 或 `{handoff:"queued",to,message}`；`GET` 同一路径返回 `{handed_off_to,taken_over_from,pending}`。`GET /api/sessions/:id/restart` 也带 `handoff_pending`。

## 跨工作区派工

大脑是全局会话，可以先建超级 agent，再添加工作区。新建时只选客户端和可用端点，可选填名称。新大脑在 Tendly 数据目录下的 `brains/<id>` 启动，这个目录供协调会话使用。侧栏从全局入口打开大脑，输入框省去分支选择。

大脑用 `tendly_list workspaces` 查工作区，在 `tendly_ticket plan`、`add` 或 `update.changes` 为每张工单填 `workspace`（名称或 ID）。只有一个工作区时可以省略，有多个时缺失或歧义会列出可选项。工单用解析得到的 `workspace_id` 在自己的仓库建 worktree 和分支，运行验收与验收 agent，解析汇报和 `tendly_show` 的路径。重启 worker 继续用原工单的 checkout。

`depends_on` 可用同一需求内的工单短名，也可用同一大脑下任意需求的工单 ID。不同仓库的工单可以互相依赖，依赖交付后下游才会开工。下游 worker 首次启动和换端点续做时，任务会附上同一大脑内每张直接依赖工单在交付时固定的 `ready` 汇报。汇报用首条消息的剩余字节，多个依赖共享预算。截断处标明省略的字节数，全文可从 `GET /api/orchestrator/requirements/{id}` 中对应工单的 `delivery_report` 查阅。没有固定汇报的历史交付会注明缺失。交接走现有账本，无需在仓库写中转文件。需求的每条 `command` / `file` 验收条件也可指定自己的 `workspace`，在该仓库根目录执行。

同一个超级 agent 涉及多个工作区时，等你处理和抽屉会显示工单的工作区标签。抽屉的工作区筛选同时作用于这两处。侧栏打开「显示超级 agent 的会话」后，执行会话在工单自己的工作区里显示。

升级保留已有大脑、运行目录和工单的 `workspace_id`。已有需求的命令和文件检查在迁移时记录原来使用的仓库。后续工单和需求验收按新参数选工作区。

[跨工作区工单截图](assets/ui-refresh/xws-orchestrator.png) · [新建超级 agent 截图](assets/ui-refresh/xws-new.png)

## 派工模型与思考深度

大脑用 `tendly_list endpoints` 查看可用端点、它们提供的模型、每个模型可选的思考深度和模型目录获取时间。派工时可在 `plan`、`add`、`update` 和 `restart` 指定 `model` 和 `effort`。模型必须是该端点提供的 ID，非法模型会被拒绝并列出可选项。思考深度沿用普通会话的 `low`、`medium`、`high`、`xhigh` 和 `max`。新建、换端点与续做时，省略模型或深度会沿用端点自身的配置。

工单行和详情显示客户端、端点、模型及思考深度。打开草案或排队工单的详情，即可选择可用端点、该端点旗下的模型和深度并保存。打开运行中工单的「换端点续做」，可以为接手的 worker 选择同样的配置。手机使用同一套控件。若目标模型没有思考深度控制，worker 启动时会忽略工单的深度设置，详情会注明。

## 风险档位

| 工单档位 | 适用 | 验收 | 自动修复上限 | 人工覆盖 |
| --- | --- | --- | --- | --- |
| R0 | 只读结论 | 自动条件通过后交付。计划指定的人工条件仍需确认 | 2 轮 | 工单可仍然验收 |
| R1 | 普通代码 | 自动条件通过后交付。计划指定的人工条件仍需确认 | 2 轮 | 工单可仍然验收 |
| R2 | 公共接口、迁移、权限、持久化格式、跨仓库等敏感改动 | 人工验收，至少 high 深度的异客户端复审 | 3 轮 | 必填理由，需求显示「部分验收（人工覆盖）」 |
| R3 | 对外发布或生产操作 | 同 R2 | 3 轮 | 「仍然验收」仅需求页紧急放行；工单行的「结算为已完成」必填理由并确认 |

大脑在计划中填写 `risk` 与 `risk_reason`。无推送目标的结论默认 R0，其余默认 R1。推送目标含 main、master 或 release 分支，或交付类型为 `release` 时升至 R3，对外交付至少 R2。工作区的「敏感路径」由人在工作区菜单的「记忆…」里维护，支持仓库相对文件、目录和通配模式。执行者汇报 ready 时，Tendly 检查从工单基线开始的改动路径，命中时至少升至 R2，工单行显示提示。

需求采用有效工单中最高的档位。计划审批和需求详情可修改工单档位，人工降档必须填写理由。设置中的「自动交付低风险工单」默认打开，关闭后低风险工单也需人工验收。R2/R3 的代码改动始终开启异客户端复审；`external`、`conclusion`、`release` 等非代码工单在相对基线无代码提交时不触发代码交叉复审（即使处于 R2/R3，如测试实例回归或 npm 发版单），由命令检查和人工确认保证验收。已有工单缺少档位记录时按交付类型和推送目标推断。

## 工单基线与推送目标

隔离工单的 `base` 和 `push_to` 可在 `tendly_ticket plan`、`add` 或开工前的 `update.changes` 中设置。工单卡片和详情会显示「基于 origin/test · 可推送 test」，更换端点重启时沿用原 worktree 和推送权限。

- `base` 可填本地分支、远程跟踪分支（如 `origin/test`）或 tag。指定后，Tendly 先在工单的仓库 fetch，再解析出起点提交。抓取失败或找不到 ref 时，工单留在队列并显示受阻原因。省略时从目标工作区当前的本地分支切出。更新时用空字符串清除。
- `push_to` 列出 `origin` 上已经存在的目标分支，使用短名称。空列表表示没有授权推送的目标。隔离工单的普通 Git 推送只允许快进更新授权分支。已开工的工单不能修改这些字段。
- `push_to` 里写完整的 `refs/tags/<名称>`（如 `refs/tags/v0.1.153`）表示授权新建这一个 tag：只能新建，远端已有同名 tag 时一律拒绝，禁止移动、覆盖和删除，不允许通配符，未列出的 tag 仍被拦下。推 tag 会触发发布，所以含 tag 的工单至少是 R3。卡片和详情会显示「可新建 tag v0.1.153」。需要更新已推过的 tag 或授权一批 tag 时，由人在主仓库处理。

团队流程「功能分支的修复挑到 test 再提测」可以写成 `base: origin/test`、`push_to: ["test"]`。worker 在工单 worktree 运行 `git cherry-pick <sha>`。有冲突就停下汇报，成功后运行 `git push origin HEAD:test`，再按工单要求提测。远端已前进导致推送无法快进时，汇报或在工单 worktree 内处理，始终保留远端历史。

## UI 划分（定稿）

### 入口：侧栏置顶

```
★ 超级 agent          ● 2 运行  ◐ 3 等你
   ├ vibe-writing 引导功能
   ├ IP 库对接
   └ 积分零头 9 折（草案）
─────────────────────────
▾ sky-production
   普通会话…
```

- 侧栏最上方固定一项，只显示两层：超级 agent → 需求。徽标只在有事时出现：`● n 运行`、`◐ n 等你`。
- 点"超级 agent"或某个需求，在画布里打开调度台 pane（已打开则聚焦并定位到该需求）。
- 侧栏不能删除或归档它，只能在设置里停用。

### 调度台 pane：聊天加常驻抽屉，数据走表格不走气泡

![超级 agent 原型：左边侧栏置顶入口，中间是等你处理栏、需求进度行和与大脑的对话，右边是需求概览卡片和工单抽屉](assets/super-agent-prototype.png)

原型是静态页面，数据是虚构的，源文件在 [assets/super-agent-prototype.html](assets/super-agent-prototype.html)。

新增 PaneKind `orchestrator`。聊天只承担"说话"；状态放在固定的地方，用紧凑的行显示，不靠翻对话去找。

```
┌ 超级 agent ─────────────────── [大脑: CC ▾] [⏸] ┬ 工单 ───────────────────────── [◂] ┐
│ 等你处理 (3)                                      │ ▾ 引导功能            2/4  ●2 ◐1   │
│ ◐ 后端接口  审批 rm -rf dist      [批准] [拒绝]   │ ☐ ◐ Codex 后端接口  等审批  3m     │
│ ? 签名校验  "测试 sign 用哪个？"  [回答]          │ ☐ ● CC    前端组件  第3轮 +120−8   │
│ ✓ 前端组件  就绪 +120 −8          [审 diff]       │ ☐ ○ Pi    文档整理  空闲    12m    │
│ 引导功能 ▓▓▓▓░░░░ 2/4 ●2 ◐1  IP库 ▓▓░░░░ 1/3 ●1   │ ☐ ✓ CC    接口契约  已结单         │
├──────────────────────────────── [含事件 ▾] ───────┤ ▸ IP 库对接           1/3  ●1     │
│ 你：做 vibe-writing 引导功能                      │ ▸ 积分零头（草案）    0/2 [开工]   │
│ 大脑：拆成 4 张单，A 先定接口契约。               │                                    │
│   A 接口契约  CC     —                            │                                    │
│   B 后端接口  Codex  依赖 A   ¥42 余额            │                                    │
│   C 前端组件  CC     依赖 A                       │                                    │
│   D 交叉审查  Pi     依赖 B C        [批准开工]   │                                    │
│ ▸ 14:02–14:09  5 条事件（3 汇报 · 2 派工）        │                                    │
│ ● 14:10 B 后端接口  就绪：见 docs/api.md  [打开]  │ 选中 0 · [发送] [插话] [中断]      │
├───────────────────────────────────────────────────┤                                    │
│ [对大脑说…]                              [发送]   │                                    │
└───────────────────────────────────────────────────┴────────────────────────────────────┘
```

1. **等你处理栏**（顶部，固定）：只列需要人决定或验收的事，按优先级排序：投递失败 > 等你回答 > 等你审批 > 等你审（就绪）> 受阻 · 失败。就绪的工单若又被超级 agent 派回去、worker 正在跑，就算运行中，不催验收；未汇报也不进这一栏。审批、回答都在栏里直接完成，不提供"全部批准"。桌面和手机都默认折叠成一行（收到原生审批请求时自动展开）（"等你处理 N · 第一条…"），点开后在对话上方占位展开、不浮在对话上；验收未通过只显示一行"验收未通过：条件名"，命令输出在工单详情里看。没有待处理时只剩一行灰字。
2. **不再单独列需求进度**：详细进度只在工单抽屉里出现一次（每个需求一行进度条和百分比，下面一行灰字"验收 a/b · 还差 …"，点开才看验收条件）。等你处理栏的标题行兼做面板顶栏：右边是"⋯"菜单（只看对话、重命名、键盘提示），桌面抽屉收起时多一个"工单 N"。手机上这一行默认折叠成"等你处理 N · 第一条标题"，点开每条一行；底部工单面板的把手显示工单数、运行数和总百分比。侧栏只留超级 agent 入口和"N 等你 / N 运行"。
3. **对话区**（主体）：和大脑会话的对话，复用聊天 pane 的渲染，但不用大卡片：
   - 大脑拆单渲染成对话里的小表，每张工单一行（标题、客户端、依赖、端点余额），表下一个 [批准开工]。
   - 派工、汇报等事件折成单行：状态点、工单、摘要、时间、[打开]。连续的事件合并成一组（"▸ 5 条事件"），点开展开。
   - "⋯"菜单里切换：**含事件**（默认）/ **只看对话**。每条回复的 token 统计平时隐藏，鼠标移上才显示（手机上不显示）。
   - 大脑的说明要求它回话简短：状态交给工单和汇报，不复述。
4. **工单抽屉**（右侧常驻栏，约 360px）：宽屏默认展开，窄屏收起（手机上是底部面板）。按需求分组，组内按"等谁"排序（见上面的优先级），每行一条：勾选框、状态点、客户端图标、标题、状态（圆点 + 彩色文字，不用胶囊）、距上次汇报多久；第二行灰字是依赖（"等 X"）和摘要（等验收的显示交付汇报，不是之后的进展）。交付类型、分支、任务全文在悬停提示里。抽屉顶部是一条状态行：工作中的 worker 数、槽位已用/总数和 token；点槽位弹出同时运行数、按端点限额和原生进程数，原生进程只在接近上限或启动被拒时才出现在状态行上（见 `docs/ui-design.md`）；暂停派发在"⋯"菜单里。勾选后可以对选中的工单发送、插话或中断；不支持插话的客户端自动改为排队，并在行上说明。

不做单独页面（会脱离画布，没法和执行会话并排），也不做纯聊天（状态会被对话冲走）。

### 完成度：按阶段算，按验收条件定

只看"几张单结了"看不出离完成还差多远，所以每个需求显示三样东西。在抽屉的需求行里显示简版，点需求下的"验收 a/b · 还差 …"时在抽屉顶部展开完整版：

1. **分段进度条和估算**：工单按阶段着色，阶段依次是排队 → 进行 → 待验收 → 已交付，旁边给一个按阶段估算的百分比（标明"按阶段估算"，不冒充精确值）。
2. **还差什么**：从依赖关系算出关键路径，直接写出离完成还剩的几步，例如"B 审批 → B 就绪 → D 交叉审查 → 交付"，并指出不在关键路径上的工单。
3. **验收条件清单**：需求的验收条件逐条打勾，全部满足才算完成，由账本判断，不由大脑自己宣布。卡片底部附上验收进度、用时、轮次和花费。

### 交付物：不只是代码

每张工单建单时声明交付物类型，最后一个阶段统一叫"已交付"，具体指什么由类型决定：

| 交付物 | 例子 | 怎样算交付 |
| --- | --- | --- |
| 代码 | 后端接口 | 审过的 diff 合并进目标分支（记录 diff 哈希和基准提交，变了就重审） |
| 文件 | 文档、章节稿、报表 | 指定路径的文件存在，且你验收；可以再加检查，比如字数、格式、命令退出码 |
| 结论 | 调研、排查原因、方案对比 | 汇报里的结论被你点"采纳" |
| 外部操作 | 存进草稿箱、发帖、提交表单 | 你确认已完成。Tendly 看不到外部状态，不假装能自动判断 |

验收条件也用通用格式：命令退出码（`command`）、文件存在（`file`）、你来确认（`person`）、审查确认（`review`）。

- **判定时机**：worker 报告 `ready`（工单进入 `review`）时，Tendly 自动判定一次；你点「验收」时，会对尚未满足的 `command`/`file` 再判定一次；点下后该工单立即显示「正在验收…」，服务器确认前不改阶段，也不影响其他工单的操作，被拒绝时恢复原状并显示原因；界面也提供「重新检查」随时重跑。需求级别的 `command`/`file` 条件在所有未取消工单都已交付后，按工作区目录自动判定，同样支持重新检查。
- **`command`**：在工单 worker 的 checkout（隔离工单为其 worktree；非隔离为工作区目录）里用 shell 后台执行，环境变量与工作目录和 worker 会话一致（去除 Tendly 自身密钥与宿主机 `GIT_*`），退出码为 0 即通过；Unix 上用你的 shell（`TENDLY_SHELL`，否则 `$SHELL`）以登录 + 交互方式运行（bash/zsh/fish 带 `-l -i`，和工作树初始化命令、你在终端里一样读取 profile 与 rc），所以 Tendly 以 systemd/launchd 服务启动、`PATH` 很精简时，nvm、pnpm、cargo 等写在 shell 配置里的工具也能找到；Windows 保持原样（PowerShell `-Command`，`cmd.exe` 用 `/C`）。不针对某个工具打补丁（原先给 pnpm/yarn 追加的 corepack 垫片已去掉）：仍缺的工具、依赖由验收 agent 分诊（见下）。命令以退出码 127 失败（找不到命令）时，失败说明会提示这多半是运行环境的问题；验收 agent 的条件 `run_as` 非空时运行的是它提议的等价命令；同一工单不并发跑两次；默认超时 15 分钟（`check_timeout_secs`，默认 `900`，可配置，超时会回收整个进程组）；保留输出末尾一段供界面查看，失败时连同哪条条件失败一起报给大脑。
- **`file`**：按该工单的 checkout 解析相对路径，拒绝绝对路径、`..` 遍历及指向 checkout 外的符号链接，存在即通过。
- **`review`**：新建代码工单默认附加一条「交叉审查」，已有 `review` 条件的工单沿用原条件。工单可设 `review: false` 关闭，也可在首选项关闭「代码工单交叉审查」来改变新单默认行为。`external`、`conclusion`、`release` 等无代码提交的工单不自动附加代码交叉复审；即使计划中带有 `review` 条件，worker 交单时若相对基线没有代码提交（或 `deliverable: "release"`），Tendly 会自动跳过代码复审并在条件上注明跳过原因（例如 `"Skipped code cross-review: non-code deliverable has no code commits relative to baseline."`），不派发复审会话。若集成工单（`integration: true`）通过 `depends_on` 依赖普通代码工单：R0/R1 组成单（且未显式指定 `review: true`）交单后跳过独立交叉复审，工单行显示「将在集成单 X 中复审」并在命令/文件条件通过后交付；R2/R3 组成单（含汇报时命中工作区「敏感路径」升档至 R2 的工单）仍保留独立交叉复审。集成单被取消时，未受其他有效集成单覆盖的 R0/R1 组成单恢复交叉复审。
- **工单验收**：桌面工单抽屉和手机工单面板里，待验收的行尾都有「去验收」：它只打开工单详情，让你先看清成果和哪些条件卡住了；真正执行的「验收」在详情里，条件全部满足时直接交付。详情逐条显示通过、失败、检查中或待确认等状态，可勾选需要人确认的条件。命令失败时可查看输出，以及复审结论和摘要。
- **人的最终决定权**：工单详情和顶部「等你处理」共用验收状态和操作。普通「验收」会确认 `person` 条件，并触发尚未满足的命令和文件检查。详情也可「重新检查」，或选择「仍然验收」手动覆盖未满足的条件（自动条件记录 `manual: true`）。工单交付后各入口同步移除验收按钮，并唤起下游依赖工单。
### 验收 agent

- **交叉审查**：worker 报 `ready` 后，Tendly 优先选择不同客户端，始终避开作者所用端点。同一优先级按过去 24 小时的成功率和最近失败时间排序。有近期失败的端点按退避时间重试，REVSKIP 仍按工单和端点限制重试次数并合并重复通知。派工共用同一份端点健康记录。未知余量可参与，已低于保留线的端点等待额度恢复。复审员和返工中的 worker 各占一个槽位，按自己的端点和账号计；空闲、等人或等验收时不占。worker 报 `ready` 即释放槽位，空出的槽位先给待复审和返工，再开新单，所以总槽位为 1 也能依次跑完实现、复审、返工和再复审。槽位满时复审排队等候，工单显示在等哪类槽位，不算失败、不消耗重试次数、不发通知，有空位自动开始；其他合格端点有空时改用它。暂无合格端点或原生进程槽位满时，条件保留为「待复审」，详情列出原因，调度器间隔至少 30 秒重试，也可以手动重查。已有阻塞结论时，仍须复审通过或由你覆盖。
- **审查内容与限定范围**：只读审查会话（`reviewer`）仅读取本单改动（增量轮次只看两次 HEAD 之间新增改动）与验收条件，不审核无关存量代码。worker 在 `ready` 汇报中已声明通过的测试与检查直接采信，不重跑全量测试套件；仅当怀疑 diff 中存在具体问题时才做小范围定向只读检查。小、中、大 diff 使用不同的审查深度。集成单的复审范围为其基线到集成 HEAD 的合并改动，提示词列出各组成单、风险档位及提交记录；发现阻塞问题时在问题描述中标注所属组成单（如 `[A]`），据此生成的跟进修复单也会保留归因提示。
- **复审预算与有限结论**：每轮复审默认限制为最多 `30` 次工具调用（`review_max_tool_calls`）和最长 `5 分钟 / 300 秒`（`review_max_duration_secs`），可在「首选项 → 超级 agent → 复审工具调用上限 / 复审时长上限」或 `PUT /api/orchestrator/settings` 配置。接近上限时 Tendly 向复审员发送提醒；达到工具调用上限时禁止继续读取 diff 并要求立即调用 `tendly_verdict`，复审员可标记 `limited: true` 并在 `uncovered` 中列出未覆盖范围。若达到耗时上限仍未提交结论，Tendly 触发未提交结论处理流程（停止本轮复审、将条件记为超时失败并通知大脑，避免拖住交付）。工单行、工单详情与预算详情折叠区可查看组成单的「将在集成单 X 中复审」标记、预算用量与有限结论详情。

![工单抽屉显示组成单复审延迟到集成单与集成单待验收状态](assets/review-light-drawer.png)

![集成工单详情显示有限结论、集成标识与可折叠的复审预算用量](assets/review-light-detail.png)

![首选项中的超级 agent 复审工具调用上限与复审时长上限配置](assets/review-light-preferences.png)
- **空闲自动休眠**：原生客户端回合结束后不退出，空闲也占原生进程名额。已交付或已取消工单的 worker，以及已出结论、没有下一轮的 reviewer，空闲超过「首选项 → 超级 agent → 空闲子会话自动休眠」（默认 15 分钟，可关）后，Tendly 普通停止它们。复审中的工单不停 worker（自动修复要把阻塞发回给它），自动修复轮次进行中也不停 reviewer（重查要复用它）；有待审批、回合进行中、有排队 / 待恢复消息或提问自动检测在跑时也不停。大脑和你自己开的会话从不自动停。新启动将因原生进程上限被拒时，按最久未用顺序停止达到休眠阈值的子会话，运行中工单的 worker 也可在空闲满 2 小时时让出名额，仍不够才拒绝。停止后历史保留，你打开或大脑用旧 `session_id` 发消息都会恢复它（之后若再有复审轮次，也可以恢复端点与工作目录仍可用的 reviewer）；会话和工单行显示「已自动休眠」并记录原因，不唤醒大脑。槽位弹层显示「空闲 n 个（将在 X 分钟后自动休眠）」。
- **自动修复**：代码工单的复审有阻塞时，Tendly 将阻塞清单发回原 worker。worker 只修这些问题，提交后再报 `ready`。Tendly 重跑命令和文件条件，并优先复用原 reviewer。自动修复始终开启，R0/R1 工单最多 2 轮，R2/R3 最多 3 轮。达到上限、worker 用 `waiting` 说明不同意或会话消失时，Tendly 停止自动修复，并把各轮摘要合并通知大脑一次。
- **增量复审**：每轮记录审查时的 HEAD、结论、阻塞和建议。从第 2 轮起，reviewer 根据上一轮阻塞清单和两次 HEAD 的增量来复审，完整 diff 供参考。仅上轮仍未修复的阻塞，以及增量引入的正确性、安全或数据丢失问题可以阻塞。其他发现记为非阻塞建议。工单详情可展开各轮结论。审查运行中代码发生变化时，结论需要重新检查。
- **提前认可和交付**：复审时点「复审通过后自动交付」，工单显示「已认可·等复审」，已确认的汇报在条件通过后交付。「仍然验收」立即交付，进行中或待派发的复审继续记录证据。事后有阻塞时，Tendly 通知大脑和人，并生成一张以交付 HEAD 为基线、链接到原单的跟进修复草稿。
- **命令失败**：`command` 条件只看 Tendly 跑出的退出码。失败（退出码非 0、超时）连同命令和输出末尾直接交给大脑，由大脑决定让 worker 返工、修环境还是交给你。
- **人的决定不变**：你勾选或「仍然验收」的条件记为人判定（`manual: true`），事后复审写回证据，交付仍记为人的决定。
- **手动结算**：做完却卡在验收的工单，可以直接结算为已完成，入口在工单行的「⋯」（紧跟「查看条件」）和工单详情的「···」，不在「紧急」里。等验收的工单：结算即交付，未满足的条件按人工覆盖留档（`forced.settled_by`），仍挂着的复审一并结束；R0/R1 一键完成，R2/R3 弹框填一句理由再确认，需求照常显示「部分验收（人工覆盖）」。已交付但交付后复审还在跑或重试的工单：行和详情的主动作是「结束复审」，停掉复审会话和重试，标记「复审已由你结束」，不再发失败通知；这类已交付工单在抽屉里可勾选，批量栏多出「结束复审」，一次结束多张。你结算了需求里最后一张未交付的工单时，需求自己未满足的条件也记为你的判定，需求按完成处理。大脑用 `tendly_ticket` 的 `settle` / `end_review` 做同样的事：R0/R1 直接做，R2/R3 由你在窗口确认后才生效。截图：`docs/assets/settle-row-menu.png`、`settle-confirm-r3.png`、`settle-batch-end-review.png`、`settle-batch-ended.png`、`settle-details-end-review.png`（假数据预览 `apps/web/ui-settle.html`）。

- **安全边界**（见 [权限边界](permission-boundary.md) 与 [Security](security.md)）：`command` 条件的命令来自大脑编写的计划，而计划必须先由你批准（需求离开 `draft` 进入 `active`）后才会执行；草案阶段绝不运行任何验收命令，执行时也与宿主机单用户边界、超时和进程组清理保持一致。

### 执行会话：同组 tab

- 点工单的 [打开]，它的执行会话作为 tab 进入调度台所在的同一个 Stack；要对比就自己拖出来并排。不自动改布局。
- 关闭调度台 pane 只收起 tab，不终止大脑或任何执行会话。

### 会话列表：默认隐藏

- 超级 agent 派出的执行会话不出现在各 workspace 的会话列表里：一个会话只出现在一处。
- workspace 列表提供"显示超级 agent 的会话"开关，打开后这些会话带工单标记显示。

### 快捷键

| 键 | 作用 |
| --- | --- |
| ⌘K / Ctrl+K | 聚焦对大脑的输入框 |
| ⌘↵ / ⌥↵ | 发送 / 插话（对选中的工单） |
| ⌘. | 中断选中的工单 |
| ⌥↑ / ⌥↓ | 在等你处理的条目之间移动 |

`Tab` 和数字键不占用：它们分别属于焦点导航和输入框。

### 工单行的操作

抽屉里的工单行、需求页里的工单行和「等你处理」栏用同一份规则（`orchestrator.ts` 的 `ticketRowActions`）：右侧是一个主按钮加一个「⋯」菜单（取消工单永远排在菜单最后）。抽屉和需求页的工单行是安静版（`TicketRowActions` 的 `quiet`）：只有「回答」「去验收」（以及行下没有审批卡片时的「去审批」，打开 worker 会话）以小胶囊留在行上，别的主按钮并到「⋯」菜单最前面，整行点击打开详情。状态词默认一直显示；右侧最左边是「运行活动 / 累计 token」角标（`TicketRowActions` 的 `badge` 插槽，排在主按钮左边），抽屉里的工单行在角标里放 `TicketRunChip`——角标本身在说「正在这一轮里」（`working` / `starting`）时，重复的状态词让位不显示，其它时候状态词照常显示。行下面有一行说明：卡住的原因、等回答的问题、还在等谁，不再只在悬停提示里。

| 状态 | 主按钮 | ⋯ 菜单 |
| --- | --- | --- |
| 排队 / 草案 | — | 改执行者、取消工单 |
| 启动失败 | 重试启动 | 换端点、取消工单 |
| 端点不可用 | 换端点 | 重试启动、取消工单 |
| 基线不可用 | 重试启动 | 取消工单 |
| 低于额度保留线 | 换端点（运行中的叫换端点续做） | （运行中：打开会话、发消息、）取消工单 |
| 运行中 | 打开会话 | 发消息、中断、换端点续做、取消工单 |
| 空闲·未汇报 / 进展告警 | 发消息（预填「请汇报进展」） | 打开会话、中断、取消工单 |
| 受阻（worker 已退出） | 重启 | 换端点续做、打开会话、发消息、取消工单 |
| 受阻 | 换端点续做 | 重启、打开会话、发消息、取消工单 |
| 等回答 | 回答 | 打开会话、取消工单 |
| 等审批 | 行内允许 / 拒绝 | 打开会话、取消工单 |
| 待验收·条件都满足 | 验收 | 打开会话、取消工单 |
| 待验收·有条件未满足 | 查看条件 | 结算为已完成、重新检查、仍然验收（R3 无）、发消息、取消工单 |
| 验收后仍在工作 | 打开会话 | 中断（有正在运行的回合时） |
| 已交付·复审仍在进行或重试 | 结束复审 | 打开会话 |
| 已交付 / 已取消 | — | 打开会话 |

工单交付后，如果 worker 又开始工作，工单行会显示「验收后仍在工作」。即使需求已完成，只要其中仍有这类 worker，需求也会在工单抽屉中展开可查。可以从工单行打开会话或中断正在运行的回合。待处理审批会出现在「等你处理」栏和抽屉的「等待」筛选中。工单仍保留交付状态与已有验收结果；后续改动需要单独验收时，另建工单。

回答、发消息和换端点都在行下原地展开一行，不跳到详情；如果工单当前 worker 会话已不在，回复「等回答」工单不会标记为已回答或显示成已送达，而是明确提示并提供「重启并送达」。换端点默认选中工单当前的端点（它被暂停或不可用时，退到这个客户端上次用过的，再退到第一个可用的）。需求组头的「⋯」和需求页的「⋯」里有「取消需求」。重试启动调用 `POST /api/orchestrator/tickets/:id/retry`。

### 窄屏和手机

调度台变成单栏：等你处理栏和需求进度行固定在顶，对话占满，工单抽屉改成底部面板（BottomSheet）。执行会话在手机上全屏打开，返回回到调度台。

### Worker 中断与换端点续做

worker 停下来却没有汇报的情况，Tendly 自己检测出来，而不是让工单一直停在 `running`：

- **检测**：在启动对账与运行中三个时机检查。服务启动完成会话对账后立即巡检一次，此后每轮结束时、客户端进程自己退出或出错时，以及调度器每次巡检时，都会检查 `running`（含 `waiting` 提问中）工单的现任 worker 是否已不在（`idle_stop` 主动休眠和看门狗可自动续做的悬空回合除外）。判断时先看结构化信号，也就是失败的回合和各家 bridge 发出的 `error` 事件（Claude Code 的 `is_error`、Codex 的回合错误、Antigravity 的 `session/prompt` 失败、Pi 的 `stopReason: error`），再按 `crates/server/src/stall.rs` 里的规则匹配文案，分成额度、限流和认证三类；若只是会话退出或丢失（如 Tendly 重启、进程被杀、客户端退出），则记为 `exited`（受阻·worker 已退出）。回复文案只是兜底：只用特征明确的规则，而且回复不超过 600 字、命中位置在开头 80 字以内才算，免得 worker 只是在讨论额度时被误判。重置时间从 `Resets in 3h51m26s`、`try again in 2 hours 5 minutes`、`limit reached|<unix 时间>` 这类文字里读出来。
- **标记、通知与自动检查**：工单记下 `stall`（种类、一句话原因，例如「哈基米 pro 额度用尽，3h51m 后重置」或「进程已退出」，客户端原话、重置时间），额度、限流和认证故障先尝试自动换端点。有备选但暂时无法派发时，工单等待并显示原因。没有备选、连续自动切换达到 3 次后的下一次故障，以及普通回合失败或进程退出，会以 `blocked` 通知大脑，并在工单行与详情提供一键「重启」（沿用原工作树、交接笔记与暂存消息）。如果工单原先在等带只读 `check` 的提问，Tendly 记下的受阻提示不会中止该自动检查；检查成功时若现任 worker 已不在，Tendly 会把自动答复入账并在原工作树自动重启一个 worker 接着做（若派发已暂停或无可用端点则通知大脑）。worker 再次汇报，或者之后某一轮正常结束，受阻标记就会清除。
- **端点暂停**：额度、限流、认证这三类出现时，Tendly 会暂停该端点，到重置时间为止，在此之前不再往这个端点派新工单。没用这个端点的工单照常派。端点健康样本保存在账本，服务重启后仍按近期记录退避。故障后起始的成功回合或人在 `DELETE /api/orchestrator/endpoint-holds/:id` 的操作可提前解除暂停。
- **换端点续做**：`POST /api/orchestrator/tickets/:id/restart` 或大脑调用 `tendly_ticket restart`，可以给 `running`（包括受阻）的工单换客户端、端点、模型或深度。旧 worker 如果还在跑会先停掉，但会话保留，对话可以随时查看。新 worker 在同一个 worktree 和分支里启动，首条消息是原始任务，再加一句说明：它在接续一个中断的 worker，先看 `git status`、`git log`、`git diff` 了解进度再继续。账本的 `restarts` 里记下每次换端点的来源、去向、操作者（`brain`、`person`、`automatic` 或 `watchdog`）和原因。自动接手成功留在工单行与详情，原端点恢复后继续用当前 worker。界面上的按钮可以调用 `orchestrator.ts` 里的 `restartTicket`。
- **进度笔记与接手**：只靠 worktree 里的改动，换人会丢掉前任已经读过的代码、定下的方案和还没写盘的思路。所以 worker 用 `tendly_report` 的 `notes` 字段（`done`、`current`、`next`、`findings`、`uncommitted`，各不超过 3000 字符，不得含密钥）在重要节点更新工单的进度笔记；它存在 Tendly 的数据库里（`ticket_progress_notes`，迁移 0045），不是 worktree 里的文件——文件会被提交、合并，或随 worktree 一起被清理。`restart`（包括人点的、大脑调用的，以及额度回落后调度器自动续做的）起新 worker 时，首条消息在“接续”那句话之后追加：最新的进度笔记，以及 worktree 现在的 `git status --short --branch`、`git diff --stat HEAD` 和最近 5 条提交，并明确要求先接手已有改动、核对笔记与实际是否一致（不一致以 worktree 为准并在首份汇报里说明）、不要重写。这一段连同笔记最多占 12 KiB，整条消息仍受 32 KiB 上限约束；笔记超出时每个字段按份额截断并标明截掉多少字节，依赖工单的交付汇报用剩下的空间。没有笔记时也会给出 git 摘要，并说明前任没留笔记。工单详情显示最新笔记（已完成、当前步骤、下一步在前，发现/决定与未提交改动折叠）。
- **中断恢复与改动保留**：看门狗恢复同一个 worker 的中断回合时，恢复消息也带上同样的进度笔记与工作树摘要。普通重启停止旧 worker，并把原 checkout 路径和分支绑定给新会话，未执行 reset、checkout、clean 或 stash。Claude 额度耗尽可能发生在编辑工具执行前，已想好但尚未写盘的工作要靠此前提交的进度笔记接续。旧版本在归档并删除当前 worker 会话后会丢失工单到 checkout 的关联。现在运行中或等待调度的工单保留当前会话记录，须先换 worker 或取消工单才能删除。对于关联已经丢失或目录已被移除的旧工单，重启会创建新工作树，提示新 worker 查找前任分支，并附上仍可读取的进度笔记。

### 执行会话：同组 tab

- 点工单的 [打开]，它的执行会话作为 tab 进入调度台所在的同一个 Stack；要对比就自己拖出来并排。不自动改布局。
- 关闭调度台 pane 只收起 tab，不终止大脑或任何执行会话。

### 会话列表：默认隐藏

- 超级 agent 派出的执行会话不出现在各 workspace 的会话列表里：一个会话只出现在一处。
- workspace 列表提供"显示超级 agent 的会话"开关，打开后这些会话带工单标记显示。

### 快捷键

| 键 | 作用 |
| --- | --- |
| ⌘K / Ctrl+K | 聚焦对大脑的输入框 |
| ⌘↵ / ⌥↵ | 发送 / 插话（对选中的工单） |
| ⌘. | 中断选中的工单 |
| ⌥↑ / ⌥↓ | 在等你处理的条目之间移动 |

`Tab` 和数字键不占用：它们分别属于焦点导航和输入框。

### 窄屏和手机

调度台变成单栏：等你处理栏和需求进度行固定在顶，对话占满，工单抽屉改成底部面板（BottomSheet）。执行会话在手机上全屏打开，返回回到调度台。

## 接下来（P0）

1. **账本**（需求、工单、验收条件、完成度和关键路径已实现，见 [API](api.md)；派工记录和待投递队列随调度器做）：需求（验收条件）、工单（交付物类型、阶段、依赖、验收条件、预计改动范围、倾向的客户端和端点）、派工、待投递队列（先落库再执行，失败按 2 秒起翻倍到 1 分钟重试）。完成度、关键路径和验收进度都从账本算，不靠大脑。
2. **`tendly_ticket`**（大脑，已实现）：plan / add / update / restart / cancel / list / get。大脑建的单默认是草案，你批准开工后排队；已开工的单不能再改，只能给执行者发消息、用 `restart` 换客户端或端点在同一 worktree 里续做，或取消（取消会停掉它的 worker，保留 worktree）。验收条件由 Tendly 自动判定（`command` / `file`）或由你手动确认/覆盖（`person` / `review` / 任意条件覆盖），满足全部条件即交付并唤起下游，需求全部交付且自身条件满足才算完成。
3. **调度器**：依赖完成且有空槽时，准备 worktree、选择符合并发和额度要求的端点、以 `worker` 角色和 `trusted` 权限启动会话并发送任务。worker 汇报和投递游标持久化，汇报按唤醒规则合并后投给大脑。槽位由正在干活的 worker 和复审员占用，上限分为全局、需求、端点与订阅账号，全局默认 4 个。另给人留 1 个槽，你自己开的会话不会被派出去的活挡住。执行者内部自己开的子 agent 不计入。
4. **UI**（已按原型实现：侧栏卡片和徽标、等你处理栏（批准开工、验收、回答 / 打开）、需求进度行、需求概览卡片（分段进度条、按阶段估算、还差的关键路径、验收条件勾选）、工单抽屉（按等谁排序、两行一条）、执行会话默认不进工作区列表、对话区里汇报按批折成一行（点开逐条，带 [打开]）、计划渲染成小表（草案带批准开工）、"只看对话"开关、抽屉里勾选工单后批量发送 / 引导 / 中断（发送只发给空闲的执行者，不支持引导的客户端下一轮收到，跳过的逐个说明原因）、等你处理栏的 ⌥↑ / ⌥↓ 切换和回车执行主操作、窄屏和手机上抽屉是底部面板、暂停派发（只是不再起新的执行者，在跑的照常进行和汇报，大脑查工单时会看到已暂停）；还没做：行内的轮次和改动量）：按上面的划分和原型实现，先做侧栏入口、等你处理栏、需求进度行、需求概览卡片和工单抽屉（只读），再做对话区的事件折叠、小表渲染和批量指令。

### Adjust worker slots

Open **Settings → Preferences → Super agent** to set the global number of workers and reviewers working at once (1–16 in the interface). Lowering the limit leaves active work running and delays new dispatch until a slot is free. Set **Maximum per subscription account** to cap each signed-in account across all its endpoint profiles. It defaults to **Unlimited**. Existing numeric `account_soft_limit` values in older settings files are respected. Expand **Maximum per endpoint** to cap a specific profile. With **Unlimited**, the other applicable scheduler limits still apply to that endpoint.

The slot count in the desktop ticket drawer and mobile ticket sheet expands the same total-slot control inline, above the ticket list. Changes save immediately. The drawer also provides **Pause dispatch**. While paused, Tendly starts no session on its own: no queued ticket, no worker resumed after a restart or by the watchdog, no stopped session to take a queued agent message, no reviewer or verifier, and no stopped super agent or worker just because its page was opened (the composer's implied start, `POST /api/sessions/:id/start?automatic=true`, is refused with 409). The brain cannot message a stopped worker into starting or restart a ticket either; it is told dispatch is paused. Sessions already running carry on and still receive messages. The person's explicit starts (the Start button, sending a message, restarting a ticket) work as before. Held work waits, with the reason in the server log and on the agent-queue view (`held`), and the first scheduler pass after resuming handles it as usual. The brain can inspect the configured overall, requirement, endpoint and account limits in the `scheduler` section of `tendly_status`. The API supports legacy limits up to 32 and rejects zero, values above 32, and caps for unknown endpoint profile IDs.
### 工单权限与原生审批

工单 worker 和验收 agent 启动时采用全信任，不论工单有没有给它们独立 worktree。换端点继续工单时，新的 worker 也同样采用全信任；端点上显式选了 `plan`/`blocked` 这类更严的模式时按端点执行。工单详情显示权限模式，各客户端的启动设置见 [权限边界](permission-boundary.md#工单-worker-和验收-agent)。客户端在这些会话里发出的普通权限请求由 Tendly 直接允许并记成「已自动允许」，不会变成「等你审批」；客户端自己标明不可自动允许的硬停（如 Claude Code `classifier_approvable: false` 的 dangerous-rm、Codex `kind: "humanCommand"` 的 managed checkpoint）照常转给人；客户端的提问也仍然找人。

普通会话（或端点更严的 worker）仍要求审批时，工单显示「等你审批」。顶部「等你处理」、桌面工单抽屉和手机底部工单面板会显示工单 key、操作、命令或路径，并可展开完整参数。可以直接选择「允许」「拒绝」，客户端提供会话级决定时也可以选择「本会话内允许」。大脑自身的原生请求也可在超级 agent 面板处理。工单的请求会作为报告发给大脑，决定由人提交。

工单审批通知用工单 key 和操作内容作标题，用需求短标题作第二行。页面 toast 支持直接审批，支持通知操作的浏览器可在系统通知里允许或拒绝。点击通知正文会打开超级 agent 面板。

### 额度保留

首选项的「超级 agent」卡片默认保留 20% 额度，可调到 0–50%。展开「每个端点最多」可以覆盖单个端点的百分比，也可以为金额余额设置以该端点货币计的保留金额。

派发时先检查首选端点的并发、额度保留线、可用性和最近故障，再按工单备选顺序查找。没有合格端点时，工单留在队列并列出原因。在「设置 → 首选项 → 超级 agent → 每个订阅账号最多」可设置 `account_soft_limit`，默认不限。相同客户端、相同原生登录来源的端点合计占用账号槽位。旧文件中有效的数字上限会保留，选「不限」即可清除。单端点的 `per_endpoint` 上限独立生效。槽位弹层分开显示端点和账号用量，排队原因也区分端点满员（`endpoint_slots`）和账号满员（`account_slots`）。计划与工单详情可查看备选端点。工具字段见 [派单端点设置](agent-tools.md#routing-tickets-to-backup-endpoints)。

任一额度窗口严格低于保留线时，调度器优先在回合间迁移仍在编码的运行中工单。worker 可用 `tendly_report phase` 标记验证或收尾阶段，这些工单可留在当前端点。待回复的原生审批会阻止自动迁移。普通会话仍可主动选用低于保留线的可用端点。

判定前会尝试刷新超过两倍查询间隔的额度读数。没有有效读数时，工单详情显示「额度未知」，调度继续按其他条件判断。

### 重命名、归档和删除

在侧栏的超级 agent 行或其面板打开「更多操作」。手机上可直接点行尾的「⋯」。重命名和普通会话使用同一个对话框。超级 agent 也可以调用 `tendly_session` 的 `rename`，打开的界面会同步标题。

归档会把超级 agent 从侧栏移到会话库的「已归档会话」，在那里可恢复。有运行中或排队中的工单时，可选「继续跑」或「全部取消后归档」。继续跑会让 worker 和队列正常推进。归档期间汇报仍会入账，自动投递会等到恢复。取消会停止对应的 worker。

「删除会话…」会显示删除影响和涉及的工作树路径数量。确认永久删除后，Tendly 会停止 worker，并删除超级 agent、需求及工单账本。工作树、分支、未提交的改动及 worker 会话会保留。删除无法恢复。

### 大脑按需读取详情

大脑用 `tendly_ticket list` 查看在办需求和工单摘要。已完成的需求默认只计数，用 `include_done: true` 展开，已取消工单只计数。`get` 可按需求或单张工单查看任务和验收输出的前 200 字及总长度，同时查看验收状态和复审结论。默认查询最多返回 12,000 字节的 JSON，收到 `next` 时可用它继续取下一页。

需要全文时，用 `tendly_ticket get` 传 `ticket_id` 和 `fields`，按需选择 `task`、`acceptance_output`、`report`、`acceptance` 或 `details`。需求级验收详情可传 `requirement_id` 并选择相应字段。

`tendly_session result`、`wait`、`message` 可以直接使用本地工单 ID 找到当前 worker。用明确的会话 ID 可查看重启前的 worker，结果会关联需求、工单及相邻的 worker 会话。长回复默认截取尾部，需要全文时使用返回的 `last_reply_full` 参数。

## Remembered notes

A note is one line Tendly remembers: a preference the person stated, a
decision, where things are, how a change is verified, a pitfall. Global notes
are shared by all brains on this Tendly host; a workspace note belongs to one
registered repository. A note that looks like it carries a secret is refused;
record where the credential lives instead.

Tell the super agent in chat what to remember, change or forget; it keeps the
notes with `tendly_note`. The person also sees, adds and removes a
workspace's notes from the workspace menu (记忆…), where the workspace's
sensitive paths are set too (see 风险档位).

At launch, the brain receives global notes and notes for workspaces already
associated with its ledger as part of its system instructions, up to 4 KiB,
with a pointer to `tendly_note list` for the rest. After a compaction, or when
it starts work in a new workspace, the brain calls `list`.

Every worker's first message carries its workspace's notes and the global
ones, newest first, in at most 900 bytes, with a `tendly_note action=list`
reference for the rest. Workers may list notes but never write them. A
workspace with no notes produces exactly the worker message Tendly sent
before memory existed.

### Worker 进展巡检

服务每 120 秒巡检运行中的工单，以工单进展记录、会话事件和 Git 变化计时。模型流式回复、工具输出、worker 汇报和工作树变化都会更新进展。工单详情显示距上次进展的分钟数。

20 分钟无进展时显示提醒，40 分钟时自动恢复。回合停在半路的会话先接续一次；工具或命令静默超时，Tendly 中断回合并请原 worker 分段执行、加 timeout 或降低并发后继续。还不行时，Tendly 把工单标为「无进展」受阻并停掉 worker，由调度器按端点故障同样的通路重启：第一次可以回到原端点，之后换到符合可用性、额度和保留线要求的备用端点，没有合格端点时工单等待。重启沿用工单工作树，新 worker 首条消息会带上该工单最新的进度备忘和工作树的 git 摘要。两次自动恢复后仍无进展，工单受阻并通知大脑。

每张工单最多两次自动动作，次数跨 worker 和服务重启保留。次数用完、无法恢复或没有合格端点时，工单进入受阻状态，释放 worker 槽位，并向大脑投递一次受阻汇报。工单行和详情显示恢复动作及原因。会话意外断开、账本仍有未结束的回合时，旧回合标为中断并尝试在原 worker 续做一次，也计入工单上限。等待审批、等待工单答复或自动检测、手动停止、暂停派工期间跳过卡住判定。

巡检每 2 分钟一次，阈值固定，不提供设置。同一命令连续失败 3 次，或独立工作树中至少 50% 的改动超出工单 scope，会在「等你处理」提示并通知大脑。scope 项按仓库相对路径匹配文件或目录。

## 对象引用与消息回执

调度对象使用 `{ "kind": "ticket", "id": "<uuid>" }` 作为稳定引用。HTTP 路径和 MCP 也接受 `ticket:<uuid>`。人可用标题和工单 key 查找对象，路由使用引用。工单的父引用指向需求，worker 会话的父引用指向工单。工单的依赖边可以连接同一大脑下不同需求的工单。旧 worker 保留原工单归属，会话详情提供 `replaces` 和 `superseded_by`。删除后的对象仍可解析为归档记录。

- `GET /api/orchestrator/brains/{brain}/recent-refs` 返回人从该大脑聊天框最近发过消息的需求或工单（最多 3 个，最新在前，每个对象一次），附当前名称和状态。发给大脑本身的消息和被拒收（`closed`）的消息不计入，只读，不调用模型。
- `GET /api/orchestrator/brains/{brain}/objects/{ref}` 默认返回名称、状态、父关系、工作区和引用。加 `?detail=true` 获取相关事件或消息当前投递状态，加 `?events=20` 获取以该对象为目标的事件摘要。用具体 `event:<uuid>` 读取事件载荷。
- 大脑使用 `tendly_ticket` 的 `action: "object"` 解析引用，工具限制为当前大脑拥有的对象。验收条件及其证据在条件更新时关联。worker 可用 `tendly_report` 的 `operation` 字段登记已执行的外部操作回执，每次操作使用自己的 UUID。该字段只在日志中登记回执。
- `tendly_session` 的 `action: "message"` 可用 `target_ref` 指向工单，并用 `message_id` 重试同一条消息。聊天框输入区内的目标 chip 显示当前目标（见下文「聊天框目标与候选」）。会话消息和插话 API 也接受可选的 `target_ref`。未指定时，worker 对话绑定其工单，大脑对话绑定当前面板所选需求或大脑会话。
- 大脑使用原有 `session_id` 参数发送时，回执的 `id` 是收件会话 ID，并附工单、需求与当前及前后会话的关联字段（如适用）。显式使用 `target_ref` 时，`id` 是消息 ID。两种方式都返回 `message_id`、引用信封和投递状态。
- 忙碌的 worker 收到 `queued` 或 `steered` 回执。大脑用旧 `session_id` 参数给停止的当前 worker 发消息时，发送会恢复会话，并返回启动错误（如有）。用 `target_ref` 发给停止的工单 worker 时，回执为 `parked`，消息等待恢复或更换 worker。显式绑定 `session` 的消息只投该会话，替换后该目标关闭，可以选择工单改投。队列保留消息 UUID 和顺序，原生审批仍由原审批入口处理。
- 在 worker 对话里收到 `parked` 时，可以用「恢复 worker」启动当前会话。通过工单更换 worker 后，消息的详情会显示实际收件会话及 `replaces_session`。幂等重试返回最初的回执。
- 工单交付或取消后，用户仍可在当前 worker 的会话内跟进，消息直接绑定该会话，工单保持原状态。
- 收件箱中的待投报告在生成持久消息时推进游标。旧 worker 的报告随批标明历史来源。消息备好且挂到新会话后，详情可查实际收件会话。客户端进程和 SQLite 之间的中断可能留下 `uncertain` 状态，消息会保留投递凭据供核对。

事件包含 `event_id`、`kind`、`at`、`object_ref`、`correlation_id`、`payload` 和引用信封。信封始终含 `target_ref`、`source_ref`、`caused_by`、`supersedes`，后两项允许显式 `null`。换人事件另外提供 `replaces`。迁移 0037 保留 SQLite 现有账本和会话记录，为旧报告派生信封并标记 `refs_derived`，为历史验收条件分配持久 ID。

聊天框的绑定以当前面板和显式选择为准。会话级持久焦点仍待实现。目前操作回执和验收证据通过对象事件及详情查询。`@` 补全和模型兜底的候选解析（R4）属于后续 Composer 工作。发给工单、还没送到 worker 的消息已经可以撤回或改投（见「投递提示规则」）。迁移前的聊天及原生审批仍通过原会话历史读取。

### 聊天框目标与候选

超级 Agent 的输入框里有一个目标 chip，显示当前目标的图标和名称：超级 Agent 本身、整个需求，或「key · 标题」形式的工单。**默认发给超级 Agent**：未显式选择时，目标是当前面板聚焦的需求（服务端把它交给大脑），否则是超级 Agent。只有人自己点了 chip 里的工单、点了候选或按 Tab 绑定候选，消息才会发给工单；文字内容本身从不自动改变目标。点击 chip 打开选择器，依次列出超级 Agent、最近发过的对象（最多 3 个，来自 `recent-refs`），以及按需求分组的进行中需求和工单。已交付、已取消、已完成的对象不列出，底部注明隐藏了几个。对象超过 6 个时显示搜索框。已有目标时，选择器内可以复制规范引用。若目标在发送前结束或找不到了，chip 变红，发送按钮禁用，输入框上方写明是哪一个、不能再收消息，并给「改发给超级 Agent」；不会自动改发。

输入时，聊天框按以下规则在输入框尾部给出最多 3 个候选（R3，不调用模型）：

1. 草稿里出现规范引用（如 `ticket:<uuid>`）或限定 key（`需求名/key`），候选为该对象。
2. 出现工单 key 或完整标题，候选为匹配对象。单字母 key 区分大小写，并且前后不能紧挨字母或数字，所以英文句子里的小写 `a` 不算。同一 key 在多个需求里都有时全部列出。只采用这两级中较高一级的命中。和标题只共用一个词（如「会话」「修复」「查询」）不算指代，不给候选。
3. 没有命中时看指代词。「这个需求 / 整个需求」只取需求，「这个任务 / 这张工单」只取工单。「继续」优先取聚焦需求里运行或待验收的工单。「这个 / 那个 / 它」取聚焦需求及其工单。「刚才那个 / 上一个」取最近发过的对象。
4. 以上都取不到时，取最近发过的对象，再取最近更新的活跃对象。
5. 大脑说了最后一句话时（对话里最后一条不是汇报的消息是大脑的），第 3、4 条不生效：这时的「这个 / 是不是…」是在追问大脑刚说的内容。显式写出 key 或引用仍会给出候选。

已交付、已取消、已完成的对象，以及还没有 worker 会话的工单（排队中、草稿），都不进候选：发给它们的消息只会被拒收或停放。已经是当前目标的对象也不重复列出。候选只是提示，任何置信度都不会自动绑定。点击候选，或按 Tab 绑定高亮项（Alt+↑/↓ 切换），只会改变目标 chip，不发送消息，也不授予任何操作权限。Esc 或 × 关闭当前这组候选；草稿变化产生不同的候选时会重新出现，清空草稿后也会重置。Enter 仍然发送给已绑定的目标。绑定后发送沿用现有 `target_ref` 路由。

绑定不是永久的。选择工单或需求时记下大脑当时的最后一条消息；之后大脑只要再说话（例如转述了这张工单的结论），这个选择就失效，目标回到超级 Agent。输入框上方会出现一行「超级 Agent 刚回复过，这条改为发给超级 Agent」，附「仍发给 {工单}」按钮，一键恢复。连续给同一张工单发消息、大脑没有插话时，选择保持不变。选择和草稿一起保存（`ChatDraft.recipient`），切换宽度、切换会话和整页刷新都不丢；对话还没读回来之前不判断是否失效。

![大脑转述完 T-5 的评估后，输入框上方提示「超级 Agent 刚回复过，这条改为发给超级 Agent」，chip 回到超级 Agent，可一键「仍发给 T-5」](assets/super-agent-composer-lapsed.png)

目标是工单时，输入框上方常驻一行目标条：「发给工单 需求 › key · 标题」、工单状态，以及「改发给超级 Agent」按钮。工单还没有 worker 会话时，目标条变成提醒色，写明「还没有 worker：消息会停放，等 worker 启动后才送到」。

![超级 Agent 输入框：目标是工单时，输入框上方显示目标条和「改发给超级 Agent」；已停放的消息旁有「撤回」和「改发给超级 Agent」](assets/super-agent-composer-target.png)

两个误投案例与对应规则：

- 「有个问题 就是坏掉的会话 好像不会修复」被投给了排队中的 CI-REUSE。原因是目标 chip 上一次绑定的工单一直保留，而单个标题词也能把工单列为候选；工单没有 worker，消息停放，worker 启动后才送达，事后看到的是「已送达」。现在：排队中、没有 worker 的工单不进候选；标题词不算指代；旧绑定在大脑说话后失效；即使显式选了它，目标条也会提醒消息会停放，停放中的消息可以撤回。
- 大脑转述完 TOPAZ-404 的评估后，追问「是不是提交成功但查询失败」被投给了 TOPAZ-404。原因同样是绑定一直保留，以及「提交」「查询」等标题词命中。现在大脑一开口，旧绑定就失效，追问默认发给大脑；大脑说完最后一句时，指代词也不再给工单候选。

### 投递提示规则

超级 Agent 聊天框不再在会话底部常驻「消息已送达。」横幅。原先的横幅在每次成功发送后由 `deliver()` 写入草稿的 `notice`，普通送达也会显示。只有下一次发送、重试或排队消息放行时才会清掉，不会因送达确认、时间或切换目标消失，所以一直悬浮在「正在工作」与输入框之间。现在的规则：

- 每条发出的消息在气泡下方显示目标名称和轻量状态：已送达、已排队、待恢复或投递未确认。发给工单或需求的消息不进入大脑的对话记录，所以在发送位置显示一行。发给大脑本身的消息在原生事件到达后，状态显示在那一行上。
- 普通送达（`delivered`、`steered`）只在消息旁显示状态，不弹提示。
- 非常规结果弹出一次性提示：排队（`queued`）、待恢复（`parked`）、投递未确认（`uncertain`）、被拒或已关闭（`closed`），以及请求失败。提示浮在输入框上方，可以手动关闭，6 秒后自动消失。消息状态变化时（如排队转为送达），提示立即消失。新的提示会替换旧的。
- 发给工单的消息在状态旁有补救按钮。服务端还持有的消息（已排队、待恢复）可以「撤回」：消息不再投递，文字放回输入框（输入框为空时）；也可以「改发给超级 Agent」：撤回后把同样的文字发给大脑。已经送到 worker 的消息不能撤回，只提供「也发给超级 Agent」，不假装撤回。撤回接口为 `POST /api/orchestrator/brains/{brain}/messages/{message}/withdraw`，只接受人发出的消息，在路由锁内执行，所以不会和停放消息的投递同时发生。返回 `withdrawn`（是否撤回）和 `delivery`（最终状态）。消息记录落库为 `closed`，原因是 `Withdrawn by the person`，不再计入 `recent-refs`。
- 被拒收和失败的消息不留在会话中，草稿放回输入框。投递未确认的请求连同原文留在会话里它自己的那条消息上，写明「可能已发出」，并提供刷新、按原请求重试、「放回输入框」和「不用管它了」，直到确认为止。重试时台账答复 `closed` 也不直接换新 ID，先按原 ID 核对。规则与普通会话相同，见 `docs/ui-design.md`「发出的消息」。
- 整页刷新后，未确认的消息先按消息 ID 核对（`GET /api/sessions/:id/conversation/message/:message_id`，同时看对话记录和台账）：查到就按它的投递状态显示；查不到才留给人决定。
- 排队、待恢复和投递未确认的消息每 4 秒通过对象详情（`message:<id>?detail=true`）查询一次，直到状态变化。
- 发送中的消息先画在会话里并标「发送中」，之后由上面的状态接替。普通会话的规则见 `docs/ui-design.md`「发出的消息」。
