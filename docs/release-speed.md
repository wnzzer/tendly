# 发版耗时与提速方案

测量于 2026-12-03（UTC），数据来自 GitHub Actions API 和运行日志。前半部分保留改动前的测量和建议，后半部分记录实际改动与验证。返回 [README](../README.md)。

## 结论

- **从推 tag 到 npm 更新完成：中位数 9.5 分钟**（0.1.135–0.1.139 分别是 9.9 / 9.6 / 9.0（失败）/ 9.4 / 8.8）。各 job 排队时间都不到 0.1 分钟，排队不是问题。
- **关键路径 = 最慢的那个 release 构建 job → npm job（0.6 分钟）**。最慢的通常是 `x86_64-pc-windows-msvc`（中位数 8.7 分钟，5 次里有 3 次最慢），其次是 `aarch64-apple-darwin`（中位数 7.5，最慢 8.9）。release 里的 check 闸门（最慢的是 Windows，中位数 5.4）比构建短，目前不在关键路径上。
- **构建 job 的时间几乎都在 `cargo build --release` 这一步**，里面又分两段：
  1. 编译依赖（约 250 个 crate）：0.6–2.3 分钟。**release 构建的 rust-cache 每次都没命中**（5 个目标在最近 5 次发版里全是 `No cache found`），所以这段每次都从零编。
  2. 编译 `tendly-server` 再做 fat LTO（`codegen-units = 1`，基本单线程）：2.4–5.0 分钟，Windows 稳定在约 4.1 分钟。**这是最大的一块。**
- 最慢的三个环节：
  1. `tendly-server` 的 fat LTO + 单 codegen unit：每个目标 2.4–5.0 分钟，Windows 约 4.1 分钟。
  2. release 依赖缓存未命中，每个目标都从零编依赖：0.6–2.3 分钟（Windows 约 2 分钟）。
  3. 发版前等 main 上的 Check：约 5–6 分钟。这段不算在 9.5 分钟里，是推 tag 之前的人工等待（0.1.139 在 main 的 Check 跑完 1 分钟后才打 tag）。

## 当前耗时

### Release（最近 5 次，单位：分钟）

| job | 中位数 | 最短 | 最长 | 其中 Build 步（中位数） |
|---|---|---|---|---|
| x86_64-pc-windows-msvc | **8.7** | 6.7 | 9.2 | 7.15 |
| aarch64-apple-darwin | 7.5 | 3.8 | 8.9 | 6.35 |
| x86_64-apple-darwin | 6.3 | 3.2 | 8.1 | 5.37 |
| aarch64-unknown-linux-musl | 5.0 | 3.7 | 5.8 | 3.97 |
| x86_64-unknown-linux-musl | 4.3 | 4.0 | 5.1 | 3.50 |
| check / test (windows-latest) | 5.4 | 4.5 | 5.7 | — |
| check / test (macos-latest) | 4.4 | 3.9 | 4.7 | — |
| check / test (ubuntu-latest) | 2.8 | 2.5 | 3.1 | — |
| npm（等 check + build） | 0.6 | | | Publish 0.41 |
| publish（GitHub Release） | 0.3 | | | |

macOS 的波动很大（3.2–8.9），是 runner 本身的差异，同一个目标前后两次能差一倍。

构建 job 里 Build 之外的准备步骤（checkout、toolchain、pnpm、node、`pnpm install`、`build:web`、zig）合计约 1.0–1.5 分钟，Windows 最多（toolchain 0.37、pnpm 0.27、node 0.18、build:web 0.27）。

### Build 步内部（从日志里 `Compiling` 的时间戳算，单位：分钟）

| 目标 | 依赖编完（第一个 tendly crate 开始） | 开始编 tendly-server | Finished | server + LTO 段 |
|---|---|---|---|---|
| windows-msvc（3 次） | 1.9 / 2.2 / 2.3 | 2.6 / 3.0 / 3.1 | 6.4 / 7.1 / 7.4 | **3.8 / 4.1 / 4.3** |
| aarch64-apple（3 次） | 1.6 / 0.6 / 1.5 | 1.8 / 0.8 / 1.8 | 6.8 / 3.2 / 5.7 | 5.0 / 2.4 / 3.9 |
| x86_64-apple（3 次） | 1.0 / 1.4 / 1.7 | 1.2 / 1.6 / 2.0 | 5.4 / 5.2 / 6.4 | 4.2 / 3.6 / 4.4 |
| x86_64-musl（3 次） | 1.2 / 0.8 / 0.8 | 1.5 / 1.0 / 1.0 | 4.2 / 3.2 / 3.2 | 2.7 / 2.2 / 2.2 |
| aarch64-musl（3 次） | 1.5 / 0.8 / 1.0 | 1.8 / 1.0 / 1.2 | 5.0 / 3.0 / 3.6 | 3.2 / 2.0 / 2.4 |

（三次分别是 0.1.139 / 0.1.138 / 0.1.135。）

### Check（main 上最近 10 次；成功的 8 次统计）

| job | 中位数 | 最短 | 最长 |
|---|---|---|---|
| test (windows-latest) | **5.5** | 4.7 | 5.7 |
| test (macos-latest) | 4.1 | 2.1 | 7.2 |
| test (ubuntu-latest) | 3.1 | 2.1 | 3.4 |

Windows 各步中位数：`cargo test` 1.95、`pnpm test` 0.78、`cargo clippy` 0.60、toolchain 0.33、rust-cache 恢复 0.28、pnpm 0.28、build:web 0.25、`cargo fmt` 0.23、format:check 0.22，加上 checkout、node、install、post 缓存约 1 分钟。Check 的 rust-cache 三个平台都是全命中（`full match: true`），没问题。

### 缓存现状

- Check 的 `v0-rust-test-*` 缓存：main 每次推送都会保存，三平台都命中。
- release 构建的 `v0-rust-<target>-build-*` 缓存：都是 2026-11-18 那次手动 dry run 存的，最后一次被读是 11-27。之后 stable 升到了 1.100.1，rust-cache 的环境哈希变了（日志里的 key 是 `…-Linux-x64-0c0b627b`，缓存里存的是 `…-2fd77104`），连只按前缀匹配的 restore key 也对不上，**所以 0.1.129 以后的发版全是冷编译**。`rust-toolchain.toml` 写的是 `channel = "stable"`，每次 Rust 升级（大约每 6 周一次，外加小版本）都会这样失效一轮，要等有人在 main 上再手动 dry run 一次才恢复。
- 仓库缓存总用量 6.0 GB / 10 GB。每个 tag 都会存一份 25–45 MB 的 zig 缓存，但别的 tag 读不到，属于浪费，不过量不大。
- 仓库是公开的，标准 runner 不按分钟计费，预热缓存只花缓存空间和排队时间。

## 本机对比：release profile 的几种配置

在本机（Ryzen 7 7735U，`nice -n 19`，`-j 4` 大致模拟 4 核 runner，每个配置用独立的 `CARGO_TARGET_DIR`，只编本机 x86_64-linux-gnu）编译 `tendly-server`。「冷」是从零编；「依赖已缓存」是只清掉 4 个 workspace crate 再编，相当于 CI 缓存命中、版本号变化后的情形。单位：秒。

| 配置 | 冷 | 依赖已缓存 | 二进制 | gzip -9 |
|---|---|---|---|---|
| **现状** fat, cgu=1, opt=z | 232 | **150 / 145** | 16.4 MB | 9.08 MB |
| thin, cgu=1, opt=z | 211 | 174 | 17.8 MB | 9.43 MB |
| fat, cgu=16, opt=z | 205 | 125 | 18.0 MB | 9.88 MB |
| **thin, cgu=4, opt=z** | 133 | **70** | 19.8 MB | 9.90 MB |
| thin, cgu=16, opt=z | 170 | 82 / 80 | 21.6 MB | 10.60 MB |
| lto=off, cgu=16, opt=3 | 200 | 80 / 81 | 28.5 MB | 13.38 MB |
| thin, cgu=16, opt=3 | 199 | 176 / 107 | 29.1 MB | 13.58 MB |

斜杠后面是负载低时重跑的结果。前几轮跑的时候机器上别的会话把负载推到过 48，「冷」那一列和 thin/cgu16/opt=3 的第一次结果受了影响，看「依赖已缓存」列和重跑的数字更可靠。

- 只把 fat 换成 thin、cgu 还是 1，几乎没用：thin LTO 的并行靠多个 codegen unit。
- **thin + cgu=4 最划算**：server 段从约 147 秒降到 70 秒（-52%），gzip 后的下载包大 9%（+0.8 MB），解压后的二进制大 21%（+3.4 MB）。
- cgu=16 不比 cgu=4 快，体积还更大；opt-level=3 体积大很多，速度没赢。
- 没测运行性能。Tendly 是 IO 型的本地服务，opt=z 本来就没追求速度，thin LTO 对运行性能的影响预计可以忽略，但这一点没有实测。

## 建议（按性价比排序）

预计节省都是指「推 tag → npm 更新」这段（中位数 9.5 分钟），第 3 条除外。CI 上的数字是按本机的比例套到 CI 日志里那段耗时上估出来的，不是实测。

### 1. 修好 release 构建缓存（固定 toolchain 版本，或者自动预热）

- **现状**：自 Rust 1.100 起每次发版都是冷编译，依赖段 0.6–2.3 分钟。
- **预计节省**：关键路径上的 Windows 约 1.5–2 分钟（依赖段约 2 分钟，减去恢复约 300 MB 缓存的 0.3–0.5 分钟）。本机对比：冷 232 秒 → 依赖已缓存 147 秒（-37%）。
- **做法 A（推荐）**：`rust-toolchain.toml` 固定成具体版本（如 `channel = "1.100.1"`），升级 Rust 变成一次显式提交，提交后在 main 上 dry run 一次 Release 存缓存。代价：要记得手动升级 Rust，不升就一直停在这个版本。顺带让 Check 和本地构建用同一个编译器，clippy 也不会在某天突然冒出新的 lint 把 main 弄红。
- **做法 B**：加一个定时（每周）+ `Cargo.lock` / `rust-toolchain.toml` 变化时触发的 workflow，在 main 上跑 5 个 release 构建，只存缓存不发布。代价：每次触发 5 个 runner 跑约 8 分钟（公开仓库免费），缓存多占约 1.3 GB（10 GB 配额内放得下）；但 stable 刚升级、预热还没跑的那一段时间里，发版仍然是冷的。
- 两种做法可以一起用。**风险低**，产物不变。

### 2. release profile 改成 `lto = "thin"`、`codegen-units = 4`（**需拍板：体积换速度**）

- **预计节省**：server 段 -50% 左右。Windows 那段 4.1 → 约 2 分钟，mac 大致 3–4 → 1.5–2 分钟。关键路径上约 **2 分钟**。
- **代价**：gzip 下载包 +9%（9.1 → 9.9 MB），解压后 +21%（16.4 → 19.8 MB），每个平台都差不多。
- **风险**：低。thin LTO 是 rustc 常规配置，MSVC 和 zig 链接都支持。运行性能没测，预计无感。
- 只想小改的话，可以保留 fat、只把 cgu 放到 16：省 15% 左右，体积 +10%。

### 3. 发版不再先等 main 上的 Check，直接打 tag

- **预计节省**：推 tag 之前的 **5–6 分钟人工等待**（main 上 Check 的时长）。这是所有建议里单项省得最多的，但省的是 9.5 分钟之外的时间。
- **为什么安全**：release.yml 里的 check 闸门已经保证 Check 不过就不会发 npm、也不建 GitHub Release（0.1.137 就是这样被拦下来的）。
- **代价 / 风险**：Check 失败时版本号会作废，要再发下一个（0.1.137 → 0.1.138 就是这样）。本地先跑一遍完整 check（format:check、build:web、typecheck:bridge、fmt、clippy、test）可以挡掉大部分。
- **需拍板**：能不能接受偶尔浪费一个版本号。
- 附带：「Release x.y.z」这个提交推到 main 时又会触发一次 Check，和 release 自己的 check 闸门检查的是同一个提交，是重复的。不影响墙钟时间，只占 runner。

### 4. 做完 1 和 2 之后，check 闸门会变成新的瓶颈

- 1 和 2 都做了以后，Windows 构建 job 预计约 4.5–5 分钟，比 release 里的 Windows check（5.4 分钟）还短。总耗时会降到约 **5.5 + 0.6 ≈ 6–6.5 分钟**，瓶颈换成 Windows check。
- 想再往下压：
  - 和平台无关的步骤（`pnpm format:check`、`cargo fmt --check`、`pnpm typecheck:bridge`）只在 ubuntu 上跑：Windows/mac 各省约 0.5 分钟。代价很小，风险是平台相关的格式问题（比如换行符）不再在 Windows 上检查。
  - `cargo test` 改用 cargo-nextest：Windows 上 `cargo test` 是 1.95 分钟，nextest 一般能省 20–40% 的测试执行时间，但要多装一个工具（install-action 约 0.1–0.2 分钟），对编译时间没有帮助。预计净省 0.3–0.5 分钟，**收益不确定**，建议放到后面。
- 预计节省：0.5–1 分钟。

### 5. check 失败时尽早取消构建

- 0.1.137 的 check 在第 1.9 分钟就失败了，但整个 run 又跑了 7 分钟，等构建跑完才宣告失败。加一个 `needs: check`、`if: failure()` 的小 job 调 `gh run cancel`，失败能在约 2 分钟内看到。
- 只在失败时有用（最近 5 次里 1 次），**代价小**。

### 不建议做的

- **sccache**：GitHub Actions 上要走缓存后端往返，在依赖已经被 rust-cache 缓存的前提下帮不上忙。大头是单个 crate 的 LTO，sccache 也缓存不了（版本号一变就失效）。
- **把 pnpm install / build:web 合并成一个 job 再分发**：每个构建 job 里这几步合计只有 0.5–0.8 分钟，改成先跑一个 web job（约 1 分钟）再下载产物，构建反而要等它，关键路径会更长。
- **拆分 check job**（比如 clippy 和 test 分开）：每多一个 Windows job 就多约 1.3 分钟准备时间，再加上一份缓存恢复，收益小于代价。
- **Windows 改从 Linux 交叉编译（cargo-xwin）**：可能省 2–3 分钟，但 MSVC 交叉编译 + 打包 SQLite C 代码的风险和维护成本都高；做完 1 和 2 之后 Windows 也不再是唯一的瓶颈。
- **更大的 runner**：公开仓库只有标准 runner 免费，larger runner 要付费。

## 合计预估

| 方案 | 推 tag → npm |
|---|---|
| 现状 | 9.5 分钟（中位数） |
| + 1（缓存） | 约 7.5–8 分钟 |
| + 1 + 2（thin + cgu=4） | 约 6–6.5 分钟（瓶颈变成 Windows check） |
| + 1 + 2 + 4 | 约 5.5 分钟 |
| 3（不等 main Check） | 推 tag 之前再省 5–6 分钟 |

## 怎么测的

- `gh run list` 取最近 5 次 Release（0.1.135–0.1.139）和 main 上最近 10 次 Check；`gh api repos/wnzzer/tendly/actions/runs/<id>/jobs` 取每个 job、每一步的起止时间；`gh run view <id> --log` 取日志，在里面找 `Cache restored` / `No cache found` / `full match`，再用 `Compiling` 和 `Finished` 的时间戳切出 Build 步内部的几段。
- `gh cache list` / `actions/cache/usage` 看缓存的 key、大小和最后访问时间。
- 本机对比用 `CARGO_PROFILE_RELEASE_{LTO,CODEGEN_UNITS,OPT_LEVEL}` 环境变量覆盖 profile，没有改 `Cargo.toml`。

## 实施记录

上文保留改动前的测量和估算。本次发版提速选择 `opt-level = "z"`、ThinLTO 和 4 个 codegen units，并固定 Rust 1.100.1。两个 musl 目标使用 Zig 0.14.1 和预编译的 cargo-zigbuild 0.24.1。Windows MSVC 和两个 macOS 目标继续走 Cargo 原生构建。

### 缓存和网络步骤

- **Rust**。Release 的 5 个目标各有一个依赖缓存。键包含目标、锁定的工具链、Cargo 配置、依赖锁和编译配置，忽略工作区的纯版本号变化及 runner 预装的其他 Rust 版本。保留编译后的第三方依赖，不保存工作区产物、Cargo 工具二进制和 Zig 的编译缓存。发行 tag 只读，手动运行可在自己的分支保存。
- **预热代价**。`main` 上涉及 Cargo manifest、锁文件、工具链、Cargo 配置或 release workflow 的推送会触发 5 个预热 job。键命中时只探测缓存，无须下载缓存或编译。缺失时跑一次矩阵构建来填充，不上传发行产物、不运行发布闸门。同一次推送里如果改变了依赖或工具链并打 tag，tag 可能先于预热启动而冷编译；纯版本号提交可使用先前的预热。缓存淘汰后可用 main 的手动 dry run 补齐。
- **Checkout 和工具下载**。构建、Check、npm 沿用 checkout 默认深度 1。GitHub Release 用完整历史和 tags 生成 changelog。短检出的收益已拿到，稀疏检出省时有限且需要维护各 job 的文件清单。历史日志确认 cargo-zigbuild 和 git-cliff 已走预编译二进制及校验和验证。
- **pnpm**。release build 只安装 `@tendly/web` 及其工作区依赖，Check 仍完整安装。Node 安装和 pnpm store 恢复共用 setup-node 步骤，GitHub 的步骤计时无法将它们拆开。store 继续共享现有缓存，历史恢复量约 123–138 MiB。拆 store key 会降低复用率，暂时保留。
- **Artifacts**。发行 tarball 已经 gzip 压缩，上传 artifact 关闭二次压缩。npm 和 GitHub Release 仍各下载一次同一批 artifacts，两者只等 Check 和 build，保持并行。合并下载需要合并 job 或增加依赖，会改动发布隔离或延长路径，暂时保留。
- **npm 和 GitHub Release**。npm 并行处理五个平台包，等它们全部成功或确认已存在，且在 registry.npmjs.org 上都能查到后才处理主包（最多等 15 分钟，每 15 秒查一次）。任一平台包发布失败或超时仍查不到时主包不发，重跑跳过已发布版本。dry run 会验证 npm 凭据并对六个包跑 `npm publish --dry-run`。GitHub Release 上传仅在 tag push 执行。
- **Check**。Rust 格式化、Prettier、桥接类型检查集中在 Ubuntu。三平台仍执行前端构建、Clippy、Rust 和 JS 测试。保留 cargo test，nextest 在 Windows 上的净收益需独立测量。发版前最小预检、原子推送和安全重试见 [Release](development.md#release)。

### 发行产物体积

同一 0.1.140 代码的旧 tag 产物和分支 dry run 产物对比。单位为十进制 MB，下载包包含二进制及 README。

| 目标 | 二进制旧 → 新 | tar.gz 旧 → 新 |
| --- | ---: | ---: |
| macOS arm64 | 13.36 → 16.57 | 9.11 → 9.63 |
| macOS x64 | 15.47 → 18.64 | 9.35 → 9.76 |
| Linux musl arm64 | 14.78 → 17.13 | 9.60 → 9.87 |
| Linux musl x64 | 16.69 → 19.25 | 9.80 → 10.07 |
| Windows MSVC x64 | 19.49 → 21.04 | 9.85 → 9.88 |

二进制增加约 8–24%，下载包增加约 0.2–5.8%。两份 musl 产物均为对应架构的静态 ELF，macOS 两份分别为 arm64 和 x86_64 Mach-O，Windows 为 x64 PE。产物验证覆盖编译、打包和文件格式。

本地 Rust 1.100.1 的 release 构建、格式检查、Clippy 和 Rust 测试均通过（523 项通过、2 项忽略）。完整 JS 测试并发限制为 4 后通过（885 项通过、1 项跳过），默认并发在共享主机高负载时有超时。

### 冷跑与热跑

以 GitHub Actions API 的 job 和 step 起止时间计秒。「旧」为 0.1.135、0.1.136、0.1.138、0.1.139 成功发版的中位数，旧报告的整体基线约为 9.5 分钟。「冷」和「热」沿用同一编译与缓存配置，唯一区别是热跑修复了 npm 演练版本与已发布版本冲突的问题。下载和上传表的单元格按「旧 / 冷 / 热」排列。短于计时粒度的步骤可显示为 0，横线表示未执行或无对应步骤。

冷跑在 8 分 04 秒通过 Check 和 build 闸门，npm 完成了 artifact 下载和包构建。该轮到 8 分 26 秒退出，因为 npm 对已经发布的 0.1.140 执行 dry run 时拒绝重用版本。热跑使用只写入生成目录的唯一预发行版本，连同主包的可选依赖版本一并更新，用 `--dry-run` 验证六个包。 [冷跑](https://github.com/wnzzer/tendly/actions/runs/47060879132) [热跑](https://github.com/wnzzer/tendly/actions/runs/47065223249)

真实 GitHub Release 上传和 npm 写操作只在 tag push 执行，以下 dry run 计时覆盖相应闸门、artifact 传输和 npm 演练。历史 v0.1.139 的 GitHub Release 和 npm job 分别在 02:52:06 和 02:52:07 UTC 启动，两者同时执行。 [历史运行](https://github.com/wnzzer/tendly/actions/runs/47022043734)

本地用 Rust 1.100.1、`-j 4` 和各自的依赖缓存，只清理四个工作区 crate 后复测。ThinLTO 的 4 个 codegen units 用时 94.6 秒、二进制 20.40 MB、gzip -9 后 10.45 MB。16 个用时 108.1 秒、二进制 21.89 MB、gzip 后 11.03 MB。共享主机的负载影响绝对耗时，两次测量方向与此前 70 秒对 80–82 秒一致。

热跑在 **5 分 27 秒**完成 npm 演练，比历史约 9 分 30 秒短 4 分 03 秒（约 43%）。五个发行目标均记录 `full match: true`。Windows Check 用时 307 秒，仍是关键路径。Windows MSVC Build 从历史中位数 407.5 秒降到冷跑 267 秒和热跑 169 秒。macOS arm64 单轮冷热顺序相反，符合历史记录中的 runner 波动。五个发行目标的缓存合计约 1.32 GB，一次完整冷预热约需 25 runner 分钟（五个构建 job 的冷跑总和，含打包上传步骤，因此是近似上界）。

**各 job 和编译步骤**

| Job | 旧 job | 冷跑 job | 热跑 job | 旧 Build | 冷跑 Build | 热跑 Build |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| macOS arm64 | 453.5 | 154 | 247 | 377 | 105 | 172 |
| macOS x64 | 375 | 410 | 128 | 318 | 302 | 74 |
| Linux musl x64 | 278.5 | 252 | 152 | 220 | 197 | 98 |
| Linux musl arm64 | 288 | 279 | 142 | 227.5 | 211 | 89 |
| Windows MSVC x64 | 498 | 377 | 269 | 407.5 | 267 | 169 |
| Check Ubuntu | 169 | 208 | 243 | — | — | — |
| Check macOS | 266 | 247 | 248 | — | — | — |
| Check Windows | 324 | 479 | 307 | — | — | — |
| npm | 35 | 20 | 14 | — | — | — |
| GitHub Release | 19.5 | — | — | — | — | — |

**下载及准备步骤**

| Job | Runner 准备 | Checkout | Rust 工具链 | Rust 恢复 | pnpm CLI | Node + store | pnpm install | Zig | 预编译工具 | Artifact 下载 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| macOS arm64 | 8.5/6/10 | 3.5/2/3 | 11.5/6/9 | 2/1/4 | 7/2/5 | 7.5/3/6 | 2.5/1/2 | — | — | — |
| macOS x64 | 7/8/6 | 2.5/3/3 | 7/14/7 | 3/2/4 | 4.5/7/3 | 5.5/7/4 | 1.5/2/2 | — | — | — |
| Linux musl x64 | 4/3/4 | 2/1/2 | 11/13/12 | 1.5/0/4 | 4/4/4 | 3.5/3/3 | 1/1/1 | 5/4/4 | 0/0/0 | — |
| Linux musl arm64 | 3.5/3/3 | 2/2/1 | 9.5/11/11 | 1/1/4 | 4/7/5 | 3.5/8/5 | 1/1/1 | 3.5/3/3 | 0.5/1/0 | — |
| Windows MSVC x64 | 7/7/8 | 6.5/5/6 | 21.5/13/12 | 3.5/5/18 | 15.5/15/14 | 11/14/11 | 2.5/2/2 | — | — | — |
| Check Ubuntu | 2/2/3 | 2.5/4/2 | 9/10/9 | 5.5/2/1 | 6/8/4 | 5.5/7/3 | 1/1/2 | — | — | — |
| Check macOS | 4/2/2 | 3.5/2/3 | 12.5/7/7 | 10/2/1 | 6/4/4 | 6/7/5 | 3/2/2 | — | — | — |
| Check Windows | 2/1/2 | 8/6/6 | 22/12/13 | 16/5/24 | 16.5/18/17 | 10/10/12 | 3/3/3 | — | — | — |
| npm | 1.5/2/2 | 2/5/1 | — | — | — | 1.5/4/1 | — | — | — | 2/1/2 |
| GitHub Release | 2/—/— | 2.5/—/— | — | — | — | — | — | — | 1/—/— | 2/—/— |

**上传与 npm registry 步骤**

| Job | Artifact 上传 | Rust 缓存 post | Zig 缓存 post | pnpm store post | npm Publish | GitHub Release 上传 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| macOS arm64 | 3/1/2 | 0/11/1 | — | 1/1/1 | — | — |
| macOS x64 | 2.5/2/1 | 0/32/0 | — | 0/1/0 | — | — |
| Linux musl x64 | 2/2/2 | 0/6/1 | 1.5/0/0 | 0.5/0/0 | — | — |
| Linux musl arm64 | 1.5/1/1 | 0/6/0 | 1.5/0/0 | 0/1/0 | — | — |
| Windows MSVC x64 | 2.5/3/2 | 0/22/0 | — | 0/0/1 | — | — |
| Check Ubuntu | — | 0/6/6 | — | 0/0/0 | — | — |
| Check macOS | — | 0/16/18 | — | 1/0/0 | — | — |
| Check Windows | — | 0.5/22/0 | — | 0.5/0/0 | — | — |
| npm | — | — | — | — | 24.5/5/4 | — |
| GitHub Release | — | — | — | — | — | 8/—/— |

### 发版复用 main 上的 Check

此前 tag 触发的 Release 会在三平台把 Check 重跑一遍作为闸门，约 8 分钟，也多一次撞上 macOS 偶发测试的机会（0.1.150、0.1.151 都是 main 的 Check 全绿，Release 闸门却因 macOS 偶发测试失败而需要重跑）。现在 `release.yml` 新增轻量的 `gate`（显示名 `main Check`）job，用内置 `GITHUB_TOKEN`（只读 `actions` 和 `contents`）查 GitHub API：

- 找 `check.yml` 在 **同一 SHA、push 事件、`main` 分支**上的 run，取最近一次 `conclusion == success` 的，并要求它的 jobs 全部成功且 ubuntu、macOS、Windows 三个平台都在。满足就输出 `reuse=true`，完整的 `check` job 不再运行。
- run 还在排队或运行：每 20 秒轮询一次，最多等 15 分钟。run 尚未出现（原子推送刚触发）：再多等约 90 秒。
- 其余情况（没有 run、失败、取消、缺平台、超时、API 报错、`gate` job 本身失败）一律回退：`reuse` 不为 `true`，`check` 照旧运行完整闸门。
- `workflow_dispatch` 不复用，行为不变；分支 push 的缓存预热也不涉及这些 job。
- `npm` 和 `publish` 的条件改为：构建全部成功，并且（`check` 成功，或 `gate` 成功且 `reuse == true`）。两条路径都不会在未验证时发布；产物、签名、发包顺序不变。

下次发版时需要实际观察：`gate` 日志是否写出 `Reusing successful main Check run …`，`check` 是否显示为 skipped，`npm` 和 `publish` 是否照常启动。

