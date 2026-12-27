# Tendly 架构

```text
Browser (Vue 3)
   │ HTTPS + WebSocket
   ▼
Rust API/Session Gateway (crates/server)
   ├── Structured conversations ── Claude Code stream-json / Codex app-server JSON-RPC / Pi RPC
   ├── Terminal sessions ────────── PTY (crates/agent-runtime) ── official CLIs or a shell
   ├── Workspace IO ─────────────── file tree, preview/edit, attachments
   ├── Git ──────────────────────── status/diff/stage/commit/branch/worktree
   └── Persistence ──────────────── SQLite (crates/persistence)
```

## 关键边界

- API 层只负责协议、鉴权和请求编排，不直接执行任意命令。
- 结构化会话通过 `chat_adapter::ClientAdapter` 接入：命令进（`init`、`message`、`steer`、`approval`、`interrupt`、`model`、`permission`、`shutdown`），事件出（`ready`、`message`、`tool`、`approval`、`turn`、`usage`、`exit` 等）。结构化会话统一在 Rust 进程内直连客户端（`codex_chat`、`claude_chat`、`pi_chat`，共用 `native_chat`），不再提供 Node 聊天桥或回退开关。
- **任务正文总是第一条。** 工单的会话建好、绑定到工单之后，要等工作树准备好才发任务正文。这期间（`agent_sessions::starting`）发给工单或会话的消息一律排队，回执是 `queued`，任务发出后按顺序送达；不经过队列的旧接口明确拒绝，说明 worker 正在启动。启动半途失败时会话会停掉并记为失败，工作树照常由清理规则处理；这个会话不会再启动，发给它的消息转给工单的下一个 worker。停不下来时工单不退回队列，所以同一张工单不会有两个 worker。
- 每个客户端的安装、配置目录、历史来源与环境变量清理由 `adapters::ClientAdapter`（`crates/server/src/adapters/mod.rs`）描述，Claude Code、Codex、Pi 各一个实现。
- 终端会话和旧 PTY 会话走 `crates/agent-runtime`：独立进程组、有界回放缓冲，重连时按帧序号续传（见 `pty_routes.rs` 的 `resume_point`）。
- 默认直接使用宿主机真实开发环境，不提供容器或 microVM 运行时。
- 文件与 Git 操作的路径都 canonicalize 并限制在 workspace 根目录（或会话自己的 worktree）内，见 `workspace_io`。
- 前端只依赖 `packages/protocol` 定义的 DTO 和布局模型，不耦合 Rust 内部模型。
- SQLite 只存元数据、对话事件和可恢复状态；workspace 文件、附件和大日志放在宿主机目录，密钥放在 secret store（数据库只存 `secret_ref`）。

Tendly 是编排壳，不复制官方 CLI 的 Agent loop、权限系统或工具实现。保持单个 Rust server + 宿主机 workspace。

## SQLite storage policy

使用单个 SQLite 数据库文件，开启 WAL、foreign keys 和 busy timeout。写入通过 `crates/persistence` 的 `Store` 集中处理。迁移 SQL 在仓库根目录 `migrations/`。

主要表：

```text
workspaces
endpoint_profiles
sessions
session_agent_tools / agent_children     会话的工具开关与子会话关系
layouts / shared_canvas                  每个 workspace 的画布与共享画布
conversation_meta / conversation_events / conversation_submissions
remote_runs / remote_run_messages / remote_run_reports   替另一台机器执行的工单
preferences
```

资源采样（`host_samples`、`session_samples`）在单独的指标库里，见 `crates/persistence/src/metrics.rs`。

不把 API key 写进数据库明文。文件内容和大附件不进入 SQLite，只保存路径等元数据。对话事件带可恢复的序号。

## Workspace layout model

Workspace Layout Engine 是 Tendly 的核心产品层。Agent provider、Terminal、Git 和 Preview 都只是被布局引擎承载的 pane，不应反过来决定工作区结构。

可编排工作区使用持久化布局树：

```text
Split(horizontal)
├── Pane(AgentChat, session_id=...)
└── Split(vertical)
    ├── Pane(Editor, file=...)
    └── Pane(Terminal, shell=...)
```

每个 `Pane` 都可以再次 split、替换类型、最大化或关闭。布局引擎负责最小尺寸约束和比例调整：拖拽分隔线时支持像素调整，并吸附到 `1:1`、`1:2`、`2:1` 等规则比例。每个 split 节点保存方向、比例、最小尺寸和折叠状态。

当某个 pane 被挤压到最小可读尺寸以下时，不继续缩小内容，而是将它转换成父级的 `Stack`/tab；恢复空间或点击展开后，恢复原来的比例和 pane 状态。终端、Agent Chat、Editor、Preview、Git Diff 都只是 pane 类型，不应在核心模型中拥有特殊的固定位置。

```text
Split(horizontal, ratio=1:2)
├── Pane(AgentChat, min=280x180)
└── Stack(min=280x180)
    ├── Pane(Editor)
    └── Pane(Terminal, collapsed=true)
```

布局树需要版本化持久化，并支持迁移；前端操作统一抽象为 `split`、`resize`、`move`、`replace`、`collapse`、`restore`、`maximize` 和 `close`。新增功能优先注册新的 pane kind，而不是修改核心布局模型。

```text
PaneKind (packages/protocol/src/layout.ts)
├── agent_chat
├── editor
├── terminal
├── git_diff
├── file_preview
└── stack
```

Git Changes 是工作区的一等入口，不应只作为某个编辑器 tab 的附属功能。Git service 需要返回文件级和 hunk 级 diff，并支持 stage、unstage、discard、commit 前检查；UI 可以把 Changes 固定为导航项，也可以把它编排成 pane。

## 替另一台机器执行工单

一张工单可以交给另一台已配对的机器执行。**派单方**保管工单、验收和复审；**执行方**只负责跑。派单方的代码在 `crates/server/src/remote_dispatch.rs`，执行方的在 `crates/server/src/remote_runs.rs`，接口见 [API](api.md#tickets-run-for-another-machine)。执行方从不主动联系派单方，全部由派单方来问，所以只要求派单方能访问执行方。

```text
派单方                                   执行方
prepare ───────────────────────────────▶ 找到有共同历史的工作区，检查 endpoint 和名额
PUT bundle（缺提交时）─────────────────▶ 检查（含共同历史）后导入为 refs/tendly/run/<run>
start ─────────────────────────────────▶ 新会话 + 隔离工作树，分支 tendly/run-<run>，禁止推送
GET 状态 / reports ────────────────────▶ 按游标交回 tendly_report
messages ──────────────────────────────▶ 回答提问，或在中断后继续
GET bundle ────────────────────────────▶ base..HEAD 的提交包
acknowledge ───────────────────────────▶ 核对后删除工作树、分支和 ref
```

- **幂等。** `run_id` 和 `message_id` 都由派单方生成并先写进数据库，应答丢失后照原样重发即可：同一次启动只有一份会话，同一条消息只送达一次。编号相同但内容不同会报冲突。任务本身也以 `run_id` 作为消息编号，所以不会发两遍。
- **状态是算出来的。** 数据库只记“收到、启动中、已启动、启动失败、已取消”；运行中、等待、结束还是被中断，根据会话当时的情况推出，两边不会各记一份而对不上。最后一轮没有正常结束就是 `interrupted`，不会拿上一轮的回复当结果。正常关停前会记下哪些 run 正在干活（`cut_off_at`），重启后才分得清是重启打断的，还是客户端自己退出的。
- **被中断后不自动继续。** 重启前已排队的消息也不会让它继续，要等一条带 `resume: true` 的消息，由派单方的用户决定。`resume` 只对那一次请求有效，不会存下来；再次中断要再说一次。
- **只有提交会被带走。** 工作树里有未提交的改动时，`ready` 会被退回给 worker。被忽略的文件和被隐藏的改动（`assume-unchanged`、`skip-worktree`）不会让 `ready` 被退回，但会计入状态里的 `uncommitted`。
- **没送到的消息看得见。** 排队的消息后来投递失败时，状态是 `delivery_failed`，不会显示成 `finished` 加旧的 `ready` 报告。失败的那次没有到客户端，重发时换一个会话内的编号（`sent_as`），不会被当成已送达。交给客户端的途中进程退出、没来得及记下结果的，重启时按会话记录判断，都不会自动重发：明确被退回的记为失败，可以原样重发；没有任何结果的记为 `uncertain`，客户端可能已经收到，所以保留原编号，再发会被拒绝并说明原因，由派单方的用户看过情况后换新的 `message_id` 继续。
- **返工沿用同一个 `run_id`。** 用 `messages` 让它接着做，再取一次代码；每次取到的都是从最初的 `base` 到当时 `HEAD` 的全部提交。派单方把结果记在 `refs/tendly/in/<run>`，新结果包含上一次的提交才会快进，否则拒绝，所以 worker 不能改写已交出的提交。确认之后就不能再继续，验收通过前不要确认。
- **没有确认就不删。** 派单方要说出它拿到的最后一条报告和最终提交，两样都对得上才清理，而且只清理这个 run 自己登记过的东西：工作树的 Git 目录里有写着 `run_id` 的 `tendly-run` 文件，路径或分支相同但没有这个标记的不动。自动清理（`worktree_cleanup.rs`）会跳过还没确认的工作树。用户在执行方手动合并、关闭任务，或删除工作树、改名或删除分支、删除会话时，也会被拒绝（`remote_runs::refuse_kept_worktree`、`refuse_kept_branch`、`keeps_session`），提示里写明是哪台机器派来的，以及怎么解除：在那边取消工单，或解除与它的配对。
- **确认了也不丢东西。** 清理前用 `worktree_cleanup.rs` 的同一套判断看工作树：有未提交的改动、不可重建的忽略文件（如 `.env.local`）、被隐藏的改动，或者别的会话在用，就保留并说明原因。`target`、`node_modules` 这类可重建目录照旧删除。
- **执行方的用户始终能停掉会话。** 停掉后，之前排队的消息和调度器都不会再启动它。要让对方不能再继续，把授权降到“查看”或解除配对。
- **解除配对后**，对方留下的 run 会被取消，会话停止，待审批撤回，名额释放；工作树、分支和 ref 一律不自动删，确认过的也一样。同一地址重新配对，或启动时找不到对应机器，处理相同。之后不再有“未确认不能删”的保护：执行方的用户可以合并、关闭任务，删会话、工作树和分支，也能在工作树清理列表里看到这些工作树，自己清理。每个 run 只停一次，用户之后自己接着用那个会话不受影响。
- **配对文件读不出不等于没有配对。** `peers.json` 损坏或无法读取时，run 和保护都保持原状，只记日志。文件修好后重启即可恢复；这时如果新加一台机器，会先再读一次，仍读不出就把旧文件改名为 `peers.json.unreadable-<时间>` 留着，再写新的，此后没有配对的 run 按解除配对处理。
- **名额**的算法见 API 文档的 *Places*。计数和占位在同一把锁里完成，`tendly_spawn` 也走这把锁。本机工单的调度同样会算上正在干活的 run，所以总名额和 endpoint 限额两边共用。

派单方这一侧：

- **旧机器一直离线时。** 结果要放进的本地工作树和分支，在派单记录没到 `closed` 之前受保护。自动清理一律等到 `closed`。用户手动合并、关闭、删除或改名时，工单已取消、或已由别的 worker 接手的记录不再阻止（`let_go`）：迟到的提交不需要那个工作树，会放到 `tendly/late-<run>`；取消的工单如果分支还在，就接在分支上。还在排队等重派的工单仍受保护，它的下一个 worker 要从那里开始。其余情况（正在做、待验收、已交付但那边还没清理）可以等，也可以解除配对。
- **代码没能取回时说原因。** 结果不能用（大小写冲突、子模块、改写历史等）会退回给 worker，原因记在这一行的 `view.code_refused`，收下新代码后清掉。界面在工单行和详情里用自己的话说出来，并列出涉及的文件。
- **替身会话。** 工单绑定一个本地会话，指向本地工作树，但永远不启动客户端。汇报、验收和复审照旧从它找到工作树和分支。是不是替身只问 `remote_dispatch::stands_in`，启动、开终端和换检出都会因此被拒绝；卡住检查和看门狗跳过指定了机器的工单，由派单方按对方的状态处理。
- **先落库再发送。** `remote_dispatches`（迁移 0053）在发送前就记下 `run_id` 和启动请求原文，应答丢失后照原文重发。`start_failed` 或换了起始提交时换新的 `run_id`。新行在账本锁里核对过工单没有变动才写入。同一张工单以它绑定的那一行为准，还没绑定时看最新的一行；没被工单认领的 `placing` 不会取代正在跑的 run。
- **一行走五步**：`placing`（还没请对方启动）→ `starting`（请了，结果未知）→ `running` → `closing`（工单已结束，还没通知到）→ `closed`。对方明确没有启动时（名额满、启动失败）工单退回队列；应答丢失后再问，只有查过这个 `run_id` 才给出的拒绝算“没有启动”，`not_allowed` 这类不算；只要可能已经启动，失联或中断都不会再派一份。
- **汇报分两步入账。** 汇报和游标在一个事务里写入，按“`run_id` + 对方编号”去重；接下来该做的事（进入验收、通知大脑）做完才标 `applied`，中途退出后重启会补做。`ready` 的代码先取到 `refs/tendly/in/<run>`，不持锁；随后在账本锁里依次做完：核对替身工作树仍在工单分支上、连同工作树一起推进分支、再核对一次、把汇报和提交号在一个事务里写入、进入验收，交付不会插在中间。各种交付物走同一个核对。万一分支已经前进而汇报没入账（中途退出，或刚推进就被切走），工单在补上汇报之前不能交付。取代码期间工单已交付的，新提交放到 `tendly/late-<run>`。
- **发件箱。** 消息用本机的消息编号排队，看返回的 `delivery` 判断是否送达，不看状态码。结果未知的停在 `uncertain`，不再发送；对方的 run 视图先报了未知的，发送之前就这样记下。每次发送前在账本锁里再看一次工单，已取消就不发。换了 run 或改回本机时，旧 run 发出过、可能已送达的消息不转交（`sent_before`），只转交确定没送达的：没发出，或对方明确拒收（`delivery_failed` 说的是这个编号的每一次）。
- **停下时用本地工单的同一套机制。** 需要人决定的情况（被中断、消息结果未知、失联、授权降低、版本不支持、额度或鉴权失败、没有汇报）写进工单的 `stall` 并记一条 `blocked` 报告，正文以 `HELD_UP` 开头，收件箱照此转述。只是联系不上时不写。原因消失后自动清掉。都在 `remote_dispatch/recover.rs`；`stall.rs` 和看门狗不处理远程工单。
- **“继续”先落库。** 用户的决定是发件箱里一条 `resume=1` 的消息（迁移 0054），对方离线或本机重启都不会丢。从最早一条没送到的消息开始带 `resume: true` 发，一旦有一条被收下，这次决定就用完，整个 run 的标记清零，状态也同时改成应答里的那个；对方下次报告中断后可以再点一次。重发未知消息的副本，编号由原消息推出，还在途时再点得到的是同一条。“继续”自己说的话也一样，编号由 run 和内容推出：同样的话还在途时不会多出一条，换了内容才算新消息。
- **重派。** 工单回到队列，仍绑着旧会话，这时还没有 `restarts` 记录；新的替身会话和 run 建好后，在一次写入里绑定新会话并追加记录，旧会话的 `superseded_by` 由 0037 的触发器写入。哪个 run 算数只问 `recover::superseded`：机器不同、工单在排队，或 `restarts` 里已把它换掉的都不算。旧 run 的汇报只作 `progress`，新提交放到 `tendly/late-<run>`。
- **轮询。** 每台机器一个任务，逐个询问它的 run，一台不应答不影响别的。没有新情况时间隔逐步拉长，对方不应答时整台一起退避，其余到期的 run 不再去问，但同样记下联系不上并按时提醒，发消息或工单结束时立刻问一次；不应答的机器仍按退避间隔问。
- **锁。** 等对方应答时不持有调度、账本或 `operations` 的锁，每个 run 有自己的一把，避免同时处理两次。
- **对方的话只当文本。** 汇报里的 `command` 和 `check` 只展示，不在本机执行，也不会触发自动继续。

目前的限制：

- 取代码时，同一台机器上别的 run 要等它传完（最长 15 分钟）才会再被询问。
- 第一期只用于 R0/R1 工单。执行方不知道风险等级，由派单方把关：规划、修改、重派、出队时都检查，传完代码、请对方启动之前在账本锁里再查一次，这时已不符合就退回队列并说明原因。请过对方启动之后才抬级的不收回：在那边照常做完，继续、消息和返工仍发给原来的 worker，应答丢失时也照原文再问，只有重派会被拒绝。
- 不支持子模块、LFS、附件、推送和经第三台机器转发；没有对应仓库时不会自动克隆。
- worker 的 `check` 和 `operation` 依赖本机工单，在这里会被拒绝。
- 重新配对会得到新的机器编号，旧编号下的 run 按解除配对处理。
- 执行方的用户手动停掉会话时，对方看到的原因也是 `client_exited`。
- 已结束的 run 的空闲客户端不会被 `idle_stop` 自动停掉，要等确认、取消或手动停止。
