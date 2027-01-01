<h3 align="center">
  <picture>    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/wordmark-dark.png">    <img src="docs/assets/wordmark-light.png" alt="Tendly" width="300">  </picture><br>  Claude Code 和 Codex 在一张画布上并排，旁边就是 diff
</h3>

<p align="center">
  <a href="https://www.npmjs.com/package/@wnzzer/tendly"><img src="https://img.shields.io/npm/v/%40wnzzer%2Ftendly?logo=npm&label=npm&color=0f7f70" alt="npm"></a>  <a href="docs/"><img src="https://img.shields.io/badge/文档-guides-4285F4?logo=readthedocs&logoColor=white" alt="文档"></a>  <a href="README.md"><img src="https://img.shields.io/badge/README-English-EA4335" alt="English README"></a>  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-34A853" alt="许可证：MIT"></a>  <a href="https://github.com/wnzzer/tendly/stargazers"><img src="https://img.shields.io/github/stars/wnzzer/tendly?logo=github&color=FBBC04" alt="GitHub Star"></a>  <a href="https://gitcode.com/wnzzer/tendly"><img src="https://gitcode.com/wnzzer/tendly/star/badge.svg" alt="AtomGit Star"></a>
</p>

<p align="center">
  <img src="docs/assets/demo.zh-CN.gif" alt="Claude Code 和 Codex 在 Tendly 里并排工作：Claude 干活时补一句话，随后 Git 窗格显示它改出的 diff。" width="100%">
</p>

Claude Code 和 Codex 在终端里最好用，也被终端限制住：一个窗口只能盯一个 Agent，diff 在第二个窗口，文件在第三个。

**Tendly** 把它们放到一张网页画布上，旁边就是它们在改的文件、Git 和终端。它运行在代码所在的机器上，直接驱动你已经装好、登录好的 CLI，所以你的模型、hooks、MCP 服务器和 `CLAUDE.md` 照样生效，权限确认会出现在对话里。它自己不做 Agent 循环。

支持 **Claude Code 和 Codex**，也支持 Pi 和 Antigravity（Google 的 `agy`），运行在 **macOS、Linux 和 Windows** 上，**电脑和手机浏览器**都能用。

## 目录

- [安装](#安装)
- [画布](#画布)
- [超级 Agent](#超级-agent)
- [账号与端点](#账号与端点)
- [从手机或其他电脑访问](#从手机或其他电脑访问)
- [工作原理](#工作原理)
- [开发](#开发)
- [许可证](#许可证)

## 安装

需要 **Node.js 24+**，以及同一台机器上的 [Claude Code](https://www.npmjs.com/package/@anthropic-ai/claude-code)和/或 [Codex](https://www.npmjs.com/package/@openai/codex)：

```bash
npm install -g @wnzzer/tendly
tendly
```

打开 <http://127.0.0.1:28789/>，选一个目录当工作区，在 *设置 → 官方账号* 引入已有登录，然后新建会话。

| 命令 | 作用 |
|---|---|
| `tendly` | 后台启动，只监听本机 |
| `tendly status` | 查看访问地址和令牌 |
| `tendly logs` | 查看服务日志 |
| `tendly update` | 升级到最新版 |
| `tendly stop` / `restart` | 停止或重启服务 |
| `tendly service install` | 开机自启（systemd、launchd 或 Windows 登录项）；`uninstall` 取消 |
| `tendly serve` | 前台运行，给 systemd 用 |

提供 macOS（arm64、x64）、Linux（x64、arm64）和 Windows（x64）预编译包。状态都在`~/.tendly/`，没有任何遥测。全部选项见[配置](docs/configuration.md)。

## 画布

一张画布可以放 **Agent 会话、文件树与编辑器、Git 窗格和终端**，来自任意多个项目，递归分屏、标签页随意排。窗格不绑进程：关掉窗格或浏览器，会话照跑。

<p align="center">
  <a href="docs/assets/screenshot-canvas.zh-CN.png"><img src="docs/assets/screenshot-canvas.zh-CN.png" alt="Tendly 画布：左边是 Claude Code 会话，右边是 Codex 会话，下方是带 diff 的 Git 窗格。" width="100%"></a>
</p>

工具调用折叠成卡片，一轮还在跑也能补一句：

<p align="center">
  <a href="docs/assets/screenshot-steer.zh-CN.png">    <img src="docs/assets/screenshot-steer.zh-CN.png" alt="在进行中的一轮里插入一条消息，发送菜单展开。" width="100%">  </a>
</p>

| 操作 | 方法 |
|---|---|
| 插进正在跑的这一轮 | <kbd>Enter</kbd> |
| 排到下一轮 | <kbd>Alt</kbd>+<kbd>Enter</kbd> |
| 两个 Agent 改同一个仓库 | 各自作为隔离任务启动，独占 worktree 和分支，看过 diff 再合并回去。每个工作区可以设好要复制进去的文件（`.env`、`node_modules`）和一条初始化命令 |
| 接着之前的活干 | 在工作区里打开原生 Claude Code 或 Codex 历史 |
| 中途换客户端 | 在另一个客户端的新会话里继续这段对话，从 Claude Code 到 Codex，或反过来 |

布局、停靠和 Git 窗格见[会话与画布](docs/sessions-and-canvas.md)。

## 超级 Agent

一个目标大到一个会话做不完时，可以交给超级 Agent。它把目标拆成工单，默认等你批准计划后才开工。每张代码工单交给一个 worker，在自己的 worktree 和分支里做。worker 就是普通会话，随时可以点进去看、直接跟它说话。它们在自己的 worktree 里运行工具时不再逐次询问。

<p align="center">
  <a href="docs/assets/screenshot-super-agent.zh-CN.png"><img src="docs/assets/screenshot-super-agent.zh-CN.png" alt="超级 Agent 的对话和它的工单：一张已交付，一张在复审，一张在做，一张在排队。" width="100%"></a>
</p>

- **复审**：默认情况下，worker 报告代码做完后，由另一个会话审查 diff。Tendly 优先换一个客户端来审，没有可用的就换同一客户端的另一个端点。阻塞问题会发回给 worker 修改。
- **顺序**：有依赖的工单，等前一张交付后才开始。交付工单不会合并它的分支。
- **没有另造 Agent**：超级 Agent 本身也是上述某个客户端的会话。Tendly 负责保存工单、启动 worker 和运行检查。

计划、复审和交付的细节见[超级 Agent](docs/super-agent.md)。

## 账号与端点

每个会话自己选 CLI 用哪份登录。官方账号会显示剩余额度，例如 5 小时和本周的限额。

<p align="center">
  <a href="docs/assets/screenshot-accounts.zh-CN.png">    <img src="docs/assets/screenshot-accounts.zh-CN.png" alt="官方账号页：5 小时与本周额度环。" width="100%">  </a>
</p>

| 来源 | 适合 |
|---|---|
| 本机登录 | `claude` 或 `codex` 在这台机器上本来就用的登录 |
| 官方账号 | 更多 Claude Code、Codex 或 Antigravity 登录，各自独立的客户端目录 |
| 端点配置 | 自定义网关或 API 服务商，带自己的模型 |

见[官方账号](docs/official-accounts.md)和[端点配置](docs/endpoint-profiles.md)。

## 从手机或其他电脑访问

屏幕窄时，分屏折叠成标签页，菜单变成底部弹层，长按代替右键。

<p align="center">
  <a href="docs/assets/screenshot-mobile.zh-CN.png">    <img src="docs/assets/screenshot-mobile.zh-CN.png" alt="手机上的 Tendly：分屏折叠为标签页。" width="300">  </a>
</p>

| 方式 | 谁能连 |
|---|---|
| Tailscale（*设置 → 远程访问*） | 只有你的 tailnet，全程 HTTPS |
| `ssh -L 28789:127.0.0.1:28789 user@server` | 有 SSH 权限的人 |
| `tendly --lan` | 整个局域网，明文 HTTP |

> [!WARNING]
> Tendly 只面向**单个受信任用户**：能访问它的人拥有你这个系统用户的全部权限，Tendly 也**不会给** `claude`、`codex` 或其他客户端**另加沙箱**。开放到本机以外之前，请先读[安全与边界](docs/security.md)。

## 工作原理

```mermaid
flowchart LR
  browser["浏览器<br/>Vue 3"] <-- "HTTP + WebSocket" --> server["tendly-server<br/>Rust"]
  server <--> claude["claude<br/>stream-json"]
  server <--> codex["codex<br/>app-server"]
  server <--> pi["pi<br/>RPC"]
  server <--> agy["agy<br/>ACP"]
```

Rust 服务端负责协议、鉴权、SQLite 和进程监管，并把各客户端自己的接口映射成会话事件。账号登录、原生历史和文件搜索由小型 Node.js 辅助程序完成。见[架构](docs/architecture.md)。

## 开发

需要 **Rust 1.89+、Node.js 24+ 和 pnpm 10.30.3**：

```bash
pnpm install --frozen-lockfile
pnpm run dev       # → http://127.0.0.1:5173/
pnpm run check && cargo test --workspace
```

完整检查清单见[开发文档](docs/development.md)。欢迎提 [Issue](https://github.com/wnzzer/tendly/issues) 和 PR。

## 许可证

Tendly 以 [MIT](LICENSE) 许可发布，第三方内容见[第三方声明](docs/third-party-notices.md)。Claude Code、Codex 和 Antigravity 分别是 Anthropic、OpenAI 和 Google 的产品；Tendly 是独立项目，与这些公司没有隶属或背书关系。感谢 [LINUX DO](https://linux.do/) 社区。

[![Star History Chart](https://star-history.dera.page/svg?repos=wnzzer/tendly&type=Date)](https://star-history.dera.page/#wnzzer/tendly&Date)
