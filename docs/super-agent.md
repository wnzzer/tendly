# 超级 agent

一个常驻的调度会话（大脑）接需求、拆工单，把工单派给 Claude Code / Codex / Pi / Gemini 执行，并把需要人处理的事集中到一处。Tendly 不做 agent loop：调度只用各家已有的命令和事件，账本存在 SQLite，执行会话都是可以随时点进去接管的真实会话。返回 [README](../README.md)。

## 角色（已实现）

| 角色 | 能用的客户端 | Tendly 工具 | 原生工具 |
| --- | --- | --- | --- |
| 大脑 `brain` | Claude Code、Codex | `tendly_ticket`、`tendly_status`、`tendly_list`（含各端点余额与额度）、`tendly_session`、`tendly_usage`、`tendly_balance`、`tendly_endpoint` | Claude Code 只留 Read / Grep / Glob；Codex 关掉 shell，保留改代码 |
| 执行者 `worker` | 四家都可以 | `tendly_status`、`tendly_report`、`tendly_usage`、`tendly_show`（仅限自己 worktree 内的文件与自身会话/Git 变更） | 各家自带；在自己的 worktree 里以 `trusted` 运行（见下） |

细节见 [Agent tools · Roles](agent-tools.md#roles)。角色只能在会话停止时设置（`PUT /api/sessions/:id/role`）。

## 已定的决策

| 问题 | 决定 |
| --- | --- |
| 执行会话权限 | 执行者在自己的 worktree 里用 `trusted`（已实现：启动时切到不询问模式），不隔离的执行者按你的默认设置；大脑保持各自的权限模式。Pi 本来就不问。 |
| 大脑默认客户端 | Claude Code；每个调度台可改成 Codex。 |
| 几个超级 agent | 任意多个，各有名字、一段对话和自己的需求与工单；槽位全局共用。界面上大脑就叫超级 agent，它只跑在 Claude Code 或 Codex 上，输入框里只能换同一客户端的端点，不能交给 Pi / Gemini。 |
| 选端点 | 大脑按 `tendly_list endpoints` 里的余额和额度选；读数过期先刷新。 |
| worker 中断 | 额度用尽、被限流、认证失败、回合失败或进程自己退出：工单仍是 `running`，但标为受阻（`stall`，带原因和重置时间），以 `blocked` 汇报进「等你处理」并投给大脑，不再提醒它汇报，也不占槽位；额度、限流、认证这三类还会暂停该端点派新工单，到重置时间为止（没给时间就分别暂停 1 小时、5 分钟、30 分钟）（已实现，见下文「Worker 中断与换端点续做」）。 |
| 已开工的单换人 | 不取消重建，用 `restart` 换客户端或端点：同一个 worktree 和分支，起新的 worker 会话接着做，旧会话留着可查看（已实现）。 |
