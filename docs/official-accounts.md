# 官方账号：实现、存储与限制

账号页管理的是本机官方客户端的账号目录及官方操作，不是新的 OAuth 服务、模型代理或通用 token 导入器。完整请求字段见 [API 合同](api.md#official-accounts)。这里的实现说明不代表已替用户完成真实 OAuth 或额度消费验收。

## 账号与配置的关系

`POST /api/accounts {name,provider}` 创建私密目录、`account.json` manifest 和关联的原生配置 profile；不会自动登录、启动会话或调用模型。Manifest 仅含账号 ID、名称、provider、profile ID，不包含访问令牌。

```text
<state-dir>/accounts/<account-id>/
├── account.json                 # Tendly 身份与 profile 关联
├── config.toml                  # Codex 原生配置；使用文件式凭证存储
├── auth.json                    # 如存在，由官方 Codex 客户端管理
├── .credentials.json            # 如存在，由原生客户端管理
└── quota-reset-attempts.json     # 已授权 reset 重试键，不含 token
```

Unix 上目录为 0700，受管理 manifest、配置、凭证和 reset 元数据文件为 0600；拒绝把这些文件或账号目录替换成符号链接。原生客户端仍拥有登录缓存及历史的更新权。不要把这些目录提交到 Git、放进公开文件预览目录，或通过普通下载接口暴露。

关联 profile 固定 provider/source/directory/目录环境上下文。管理账号的 profile 不允许在普通配置页被孤立删除；不能留下一个仍存在但失去关联 profile 的账号 manifest。当前没有账号 DELETE API。导入宿主机已有配置是另一条流程：它保留原目录引用，不会把全局凭证复制到上述账号目录。

## Codex：只使用官方接口

- 浏览器和设备码登录走官方 `account/login/start`；页面显示官方 URL／设备码，登录结果由原生客户端写入自己的凭证存储。远程 Linux 上应选择合适的设备码或官方支持的回调/转发方式，不能假定浏览器机器的 localhost 就是服务器。
- 取消登录对应官方 `account/login/cancel`，仅取消该尝试；不批量结束用户 Agent 会话。
- 状态与显式 token 刷新走 `account/read`，其中 `refreshToken` 交给官方客户端处理。Tendly 不解析 `auth.json`、交换 token 或返回 token 值。
- 注销走官方 `account/logout`，需要明确确认；不是删除账号目录、清空其他账号或结束所有会话。
- Codex 额度通过官方 `account/rateLimits/read` 获取。Claude 的额度通过用户主动点击后的官方 OAuth usage 查询获取。账户或客户端可能不提供某些窗口、套餐或重置时间；未知保持 unknown/null，不能显示成“0%”“0 剩余”或伪造套餐。

每个账号的操作串行化。会改变认证、显式刷新 token 或消费 reset credit 的操作，在该账号仍有活跃会话时返回冲突，**不会自动 stop**。维护/登录进行中也阻止冲突的新启动。只读查看缓存、普通状态查询与改变认证是不同动作。

## 额度重置不是“重置任意限制”

只在官方支持并提供可用 **earned rate-limit reset credits** 时，调用 `account/rateLimitResetCredit/consume`。这不是充值、绕过限流、刷新所有账号额度，或通过私有接口制造重置机会。

要求 `confirmed:true` 和稳定 `idempotency_key`，可选 `credit_id`。调用前重新读取官方 credit 状态，不以过期 UI 数字授权。Rust 先把此次重试键私密、持久化落盘，确认落盘后才可消费 credit；网络结果不确定时保留同一键以查询/重试原操作，不自动换键重复消费。

仅接受官方已知终态：

| outcome | 含义 |
|---|---|
| `reset` | 官方确认本次重置 |
| `alreadyRedeemed` | 同一次操作已经兑换，不再次计为新重置 |
| `nothingToReset` | 当前没有需要重置的限制 |
| `noCredit` | 没有可用 credit |

错误、unsupported、未知 outcome 或超时不显示为成功。取消等待也不是撤销已发生消费的保证。此功能依赖具体账号资格和客户端 API，不能承诺每个账号都能重置。

## Claude Code：登录由官方客户端管理，额度支持显式查询

账号页不托管 Claude 订阅 OAuth 登录，也不替代官方客户端刷新 token。用户仍通过官方 Claude Code 完成本地配置/登录。

点击“查询用量”时，Tendly 会从官方客户端的 native store（macOS Keychain `Claude Code-credentials`，或 Linux/兼容环境的官方 `.credentials.json`）在服务端内存中取得 OAuth access token，并请求官方 `GET https://api.anthropic.com/api/oauth/usage`。该请求参考 [CPA Usage Keeper](https://github.com/Willxup/cpa-usage-keeper) 使用的 [CLIProxyAPI](https://github.com/router-for-me/CLIProxyAPI) 逻辑：解析 `five_hour`、`seven_day`、模型窗口的 `utilization` 和 `resets_at`。默认只有用户点击时触发（打开该账号的「自动查询剩余额度」后由服务端按下节的节奏查询），不把 token 写进数据库/日志/浏览器；凭证找不到或官方接口不可用时明确显示原因。

查询走的网络与该账号的会话一致，按以下顺序决定代理：

1. 该账号对应的端点（一个账号只对应一个端点）环境变量里的 `HTTP_PROXY`、`HTTPS_PROXY`、`ALL_PROXY`、`NO_PROXY`（大小写均可，包括“移除该变量”和密钥引用），其次是账号的代理设置。端点里的变量只替换名称完全相同（含大小写）的那一个，与会话启动时一致；
2. Claude 账号再按 Claude Code 自己的规则叠加它配置目录下 `settings.json` 的 `env`：同名变量以该文件为准，小写名优先于大写名。Tendly 只取这四种代理变量；文件不存在、超过 1 MiB 或格式错误时忽略。独立账号只读自己的目录；
3. 都没有时直连，不使用 Tendly 服务器 shell 里的代理。

同一端点里的密钥和 `ANTHROPIC_BASE_URL` 等地址变量不影响官方查询：官方凭证只发往官方地址。接口返回 401 时提示重新登录；返回 403 表示官方拒绝了这次请求，可能是网络出口或账号权限，应先检查端点代理。

Claude 的 quota reset 仍不提供。CPA/CLIProxyAPI 的 `reset-quota` 主要清理其代理路由的 cooldown，不等于重置 Anthropic 订阅额度，不能直接当作 Claude 官方额度重置。

Anthropic 官方说明：未经批准，不允许第三方开发者为产品提供 claude.ai 登录或额度，包括基于 Agent SDK 的产品。这里的实现不新增登录流程、不交换 token、不代理模型请求，只在用户主动点击时读取本机官方登录上下文并调用官方 usage endpoint；遇到官方拒绝或接口变化，应明确提示 unavailable，而不是伪造数字。

## Gemini（Antigravity）：用 `agy usage` 查询登录和额度

agy 自己管理 Google 登录，可以使用 macOS 登录钥匙串。Tendly 通过无需交互的 `agy usage` 查询登录和额度：收到额度就确认已登录，收到 agy 明确的登录提示就显示未登录，联网或客户端异常会显示查询失败。只有旧版 agy 明确不支持 `usage` 时，才检查旧文件 `antigravity-cli/antigravity-oauth-token`，确认有登录记录后调用 `agy -p /quota`。Tendly 不返回令牌或 agy 的原始诊断输出。

额度查询使用账号代理，不消耗模型额度，最多等待 45 秒。解析第一组（Gemini Models）的 5 小时与每周窗口。尚未开始的窗口会报告 `1970-01-01`，界面显示为没有重置时间。查询失败会按下节退避。打开「自动查询剩余额度」后，即使 agy 确认未登录，Tendly 也会继续按 5 分钟间隔检查，发现登录或登出后更新状态。也可在「设置 → 官方账号」选中账号，点「刷新官方状态」或「查询用量」。

## 额度自动刷新、过旧标记与「已用尽」

**以前的问题（根因）。** 自动查询原来只在浏览器里跑：只有 Tendly 页面打开且在前台时才查；而且服务重启后账号状态都是 `unknown`，页面的定时器只查 `signed_in` 的账号，于是重启后一个也不查。界面和 `tendly_list` 一直拿到的是 `usage.json` 里的旧读数（`availability:"cached"`、`retained_checked_at` 为当时时间、`checked_at:null`），既不刷新也不提示过旧；会话被「额度用尽」拒绝时也没有任何回馈。

**现在。** 服务端自己查（`crates/server/src/accounts/refresh.rs`），不需要打开页面：

- 后台最多同时查询 4 个账号。同一账号重叠的相同只读查询共用一次结果，包括失败。Gemini 的刷新状态和查询用量共用一次 agy 查询。Claude 的登录状态和限频用量查询分开处理。
- 后台定时查询只覆盖用户在账号页打开了「自动查询剩余额度」的账号（偏好 `auto_refresh_accounts`，旧的 `official_auto_refresh:true` 仍表示全部）。间隔：agy 和 Codex（免费的账号读取）5 分钟，Claude（官方 usage 接口限频）15 分钟。重启后若缓存读数比一个间隔还新，不会立刻再查。
- 失败退避：连续第 n 次失败后等「间隔 × 2^(n−1)」，最长 2 小时；接口给了 `retry_after` 时不少于它。成功后恢复正常间隔。手动点「查询用量」也计入同一套记录。
- 会话收到额度/限流错误（如 agy 的 `Individual quota reached … Resets in 3h51m`、Codex 的 `usage limit … try again in …`、Claude 的 `usage limit reached|<epoch>`）时：额度类错误把账号标为**已用尽**，带上从错误里读出的重置时间；对开启了自动查询的账号立刻查一次（同一账号一分钟内最多一次）。带重置时间的标记持续到该时间（被拒的可能是界面不显示的模型组）；没带时间的，下次成功读数显示还有余量或经过两个刷新间隔就解除。当前读数里某个窗口用到 100% 且未到重置时间，同样算已用尽。
- 账号视图新增 `quota_refresh`：`automatic`、`figures_checked_at`（读数实际读取时间）、`stale`（读数超过 2 个间隔、或沿用的是旧读数、或最近一次查询失败）、`last_attempt_at`、`last_success_at`、`next_check_at`、`last_error`、`failures`；以及 `exhausted: {resets_at, reason, noted_at}`。账号页在过旧时显示「数据已过旧：上次成功查询是 …」和失败原因，用尽时显示「额度已用尽，… 恢复」；端点徽标和用量页标出「旧数据」。旧读数可查看，派单、复审和会话启动按额度未知处理。Claude 状态栏以捕获时间为准，旧版本归一化的 Claude 缓存等重新查询后才用于判定。
- `tendly_list what=endpoints` 的 `quota` 与 `tendly_usage` 返回：`windows[]`（`window`、`used_percent`、`remaining_percent`、`resets_at`，已过重置时间的窗口按 0% 已用）、`remaining_percent`（最紧的窗口）、`checked_at`（读数时间）、`stale`、`automatic`、`last_attempt_at`、`next_check_at`、`last_error`、`exhausted`，原有 `usage` 保留。
- 给调度器用：`crate::accounts::exhausted(state, profile_id) -> Option<Exhaustion>`，端点背后的官方账号已用尽时返回原因和恢复时间。

## 文件维护、备份和验收

- 先确认没有该账号的活跃会话、登录或维护任务，再进行手工文件维护。不要为测试功能自动终止用户会话。
- 私密备份应同时考虑 SQLite 的 profile/session 关联和对应账号目录；数据库使用一致性备份，账号文件另做受限权限、必要时加密的备份。不要只复制 manifest 后假设登录状态也已恢复。
- `auth.json`、`.credentials.json` 的格式和迁移由官方客户端负责。Tendly 没有原始密钥导入/导出 API，不将凭证文件内容转换成自研认证格式。
- 已运行的老服务不会因刷新前端自动获得 `official_accounts` 等 capability。现有 5173/8787 四个用户会话保持运行；新能力使用独立预览状态与端口验证。
- fixture 验证覆盖协议、隔离、取消、维护互斥和 reset 幂等边界，不等于真实 OAuth 登录、真实 credit 消费、付费模型回合或真实手机设备验收。具体证据由 [mvp-status.md](mvp-status.md) 记录。

## 官方来源

- [Codex App Server：官方账户与限额接口](https://developers.openai.com/codex/app-server/)
- [Codex Authentication：登录与凭证存储](https://developers.openai.com/codex/auth/)
- [Claude Code CLI reference](https://code.claude.com/docs/en/cli-reference)
- [Claude Agent SDK overview：第三方登录限制](https://code.claude.com/docs/en/agent-sdk/overview)

### 工单额度保留

超级 agent 默认保留每个官方账号窗口的 20%。任何一个窗口低于保留线都会暂停向该端点派新工单，窗口重置后自动恢复。派工发现额度数据超过两倍刷新间隔时，会先尝试查询一次，并遵守账号查询的失败退避。取不到当前额度时显示「额度未知」。已经在运行的 worker 继续执行。
