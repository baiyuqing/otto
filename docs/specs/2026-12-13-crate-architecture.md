# Crate 架构重组：按 ports and adapters 划分

日期：2026-12-13
状态：设计待批准。批准前不改代码。
分支：`crate-architecture-design`（只含本文档）

## 结论

Otto 的 crate 按 ports and adapters（六边形架构）重新划分：

- 核心只有 agent 循环和它的接口（port），不含 I/O。
- 每类接口实现（adapter）是一个 crate，名称就是它的功能。
- 按配置组装 agent、供各前端共用的会话控制器，合成一个应用层 crate `otto-application`。
- 不再有名为 `runtime` 或 `platform` 的 crate。
- `crates/` 下按种类加一级目录，同类 crate 不少于 2 个时才建目录。
- 依赖方向由一个读取 `cargo metadata` 的测试检查。

对外行为、配置格式、session 文件格式、`otto serve` wire format 都不变。本次只重组代码。

## 背景：现状的问题

### 两个大 crate 占了大部分代码

| crate | 行数 | 内容 |
|---|---|---|
| `otto-runtime` | 约 128,800 | 20 个顶层模块，见下表 |
| `otto-core` | 约 72,500 | agent 循环 33.4k、session 12.6k、config 10.5k，以及 Claude 和 OpenAI 的请求、响应编解码 |
| `otto-app` | 约 54,000 | 可执行程序、命令分派、TUI、REPL |
| `otto-session` | 约 25,700 | session 文件持久化、workspace 身份 |
| `otto-http-server` | 约 24,500 | `otto serve` 服务端 |

行数含测试，用 `find <dir> -name '*.rs' | xargs cat | wc -l` 统计。

### `runtime` 这个名字不说明职责

`otto-runtime` 实际装了三类东西：

1. 接口实现（adapter）：provider HTTP 客户端、工具、sandbox、MCP、审批、subagent、调度。
2. 组装：`runtime/runtime`，模块注释是 "Assembles one runnable agent from resolved configuration"。
3. 前端共用的应用层：`runtime/app`，模块注释是 "Shared session lifecycle and the capability contracts every frontend uses"。

`otto-platform` 也有同样的问题，它的拆分已在分支 `split-otto-platform` 上进行，见"与进行中工作的关系"。

### 核心已经具备 ports and adapters 的形状

`otto-core` 里的 `Agent<P, T, S>`（`agent/mod.rs:216`）由 `Agent::new(provider, tools, session, options)` 构造，依赖三个接口：

| 接口 | 位置 | 实现在哪里 |
|---|---|---|
| `Provider` | `provider.rs:284` | `otto-runtime/src/provider` |
| `ToolExecutor` | `tool.rs:180` | `otto-runtime/src/tool` |
| `Session` | `session/mod.rs:231` | `otto-session` |

`otto-core` 的测试（`agent/run_tests/`）用脚本化 provider 只靠 `otto-core` 跑这个循环。重组沿用这个形状，不新造概念。

## 测量：模块依赖

统计方法：对每个顶层模块，在其非测试文件中统计 `crate::<其他模块>` 的出现次数。文件名含 `test` 或路径含 `/tests/` 的文件不计入。`#[cfg(test)]` 内联模块会被计入，所以数字可能偏高。每个阶段开始时用编译结果复核。

### otto-runtime（非测试行数，主要出边）

| 模块 | 行数 | 引用的其他模块（次数） |
|---|---|---|
| runtime | 11,905 | tool 62、subagent 39、sandbox 36、approval 30、plugin 22、schedule 20、usage 20、memory 12、mcp 9 |
| tool | 11,586 | approval 22、sandbox 16、workspace 9、config 9、provider 8、**app 4**、mcp 3、memory 3、skill 2、**runtime 1** |
| sandbox | 10,535 | config 4、**app 2**、workspace 1 |
| subagent | 9,530 | tool 15、skill 7、deadline 3、plugin 3、workspace 2、sandbox 2、**runtime 1** |
| app | 7,406 | subagent 20、runtime 20、tool 14、schedule 13、sandbox 7、approval 6 |
| approval | 5,216 | config 4 |
| provider | 4,262 | auth 3 |
| mcp | 3,570 | auth 2、**tool 1** |
| schedule | 3,079 | tool 4、approval 4、**runtime 1** |
| plugin | 2,724 | tool 14、sandbox 9、config 3、failover 3 |
| auth | 2,632 | （无模块依赖） |
| config | 1,853 | workspace 1 |
| delivery | 1,473 | tool 2、sandbox 1 |
| skill | 1,306 | 无 |
| memory | 1,068 | 无 |
| usage | 1,050 | 无 |
| workspace | 835 | 无 |
| failover | 417 | **tool 4**、**runtime 1** |

加粗的是拆分后会成为反向依赖的边，必须先切断：

| 边 | 引用的具体项 |
|---|---|
| tool → app | `app::controller_with_approvals`（4 处）、`app::Controller` |
| tool → runtime、subagent → runtime、schedule → runtime、failover → runtime | `runtime::builder::Runner`、`runtime::builder::MemoryHandle`、`runtime::wiring::child_mailbox`、`runtime::session_resources` |
| sandbox → app | 2 处，阶段 4 开始时确认具体项 |
| mcp ↔ tool | mcp → tool 1 处，tool → mcp 3 处，构成循环 |
| failover → tool | 4 处 |

### otto-core（非测试行数，主要出边）

| 模块 | 行数 | 引用的其他模块（次数） |
|---|---|---|
| agent | 26,237 | session 181、model 81、tool 59、provider 31、diagnostics 26、approval 9、**claude 1** |
| session | 8,573 | model 18、goal 13、**agent 1** |
| config | 7,853 | **agent 2**、approval 1 |
| wire | 1,495 | agent 5、model 5、approval 2 |
| openaicompat、claude、openairesponses | 3,816 | model、provider、session |
| 其余（model、approval、memory、conformance、goal、provider、tool、safetext、diagnostics、mailbox、operation） | 约 7,500 | 只引用 model、provider、operation 等基础类型，少数引用 agent |

把 agent 循环移出 `otto-core` 时，以下引用要处理：

| 边 | 引用的具体项 | 处理 |
|---|---|---|
| agent → claude | `claude::protocol::build_request` | 改为通过 `Provider` 或 `RequestSizer` 接口取得 |
| session → agent、config → agent、diagnostics → agent、mailbox → agent、operation → agent | `agent::budget::BudgetPolicy`、`agent::compaction::combine_compaction_usage`、`agent::redactor::Redactor`、`agent::progress` | 被引用的类型移入 `otto-core` |

## 目标布局

```
crates/
  core/
    otto-core/            领域类型和接口：model、tool、provider 接口、session 格式和 Session 接口、
                          approval 类型、memory 接口、goal、mailbox、operation、safetext、diagnostics
    otto-agent/           agent 循环：turn、预算、压缩、进度、重试判断
  os/
    otto-fs/              基于目录描述符的文件操作、FileDriver 接口、原子发布、
                          workspace 访问边界（原 runtime/workspace）
    otto-process/         子进程登记和统一终止、进程身份
    otto-sandbox/         Seatbelt sandbox、受限进程启动、环境变量过滤
  storage/
    otto-storage/         SQLite 驱动边界
    otto-session/         session 文件持久化、workspace 身份、lease，并入 failover
  http/
    otto-http-transport/  对外 HTTP：TLS client 构造、SSE 解析
    otto-serve-protocol/  otto serve 的 wire format（原 otto-core/src/wire）
    otto-http-server/     otto serve 服务端
    otto-http-client/     otto serve 客户端
  adapters/
    otto-provider/        Claude、OpenAI 兼容、ChatGPT 的请求编解码和 HTTP 客户端、
                          模型目录、重试、ChatGPT 登录和凭据（原 auth）
    otto-tool/            内置工具
    otto-mcp/             MCP 客户端和 MCP 工具
    otto-extension/       plugin、skill、memory source
  services/
    otto-approval/        审批服务和持久化
    otto-delivery/        跨 workspace 投递和定时投递（原 delivery、schedule）
    otto-subagent/        subagent 定义、启动和记录
  frontend/
    otto-cli/             可执行程序 otto：进程启动、命令分派、TUI、REPL（原 otto-app）
    otto-acp/             ACP 服务端和 attach relay
  otto-application/       按配置组装 agent（原 runtime/runtime）、前端共用的会话控制器
                          （原 runtime/app）、usage 统计
  otto-config/            配置 schema 和解析（原 otto-core/src/config）、
                          文件和环境变量加载（原 otto-runtime/src/config）
  otto-log/               进程日志和诊断输出
  otto-herdr/             herdr 集成
  otto-faults/            测试用故障注入，只在测试中依赖
```

共 23 个 crate，现在是 10 个。

### 目录规则

- 种类目录（`core/`、`os/`、`storage/`、`http/`、`adapters/`、`services/`、`frontend/`）只表示种类。crate 的职责由 crate 名称说明。
- 同一种类有 2 个及以上 crate 时才建目录。只有 1 个 crate 的放在 `crates/` 顶层。
- 目录名和 package 名一致，例如 `crates/os/otto-fs`。
- `os/` 只放直接调用操作系统接口的 crate。
- `adapters/` 放实现 `otto-core` 接口的 crate。`otto-session` 也实现 `Session` 接口，但按种类放在 `storage/`。

### 命名说明

| 名称 | 理由 |
|---|---|
| `otto-agent` | 内容是 agent 循环 |
| `otto-application` | 应用层（application layer）是通用术语：用例和组装，不含界面 |
| `otto-cli` | 原 `otto-app` 改名。`otto-app` 和 `otto-application` 并存会混淆。2026-12-11 时因与 `otto-client` 混淆而没有采用 `otto-cli`，`otto-client` 现已改名为 `otto-http-client`，这个顾虑已不存在 |
| `otto-serve-protocol` | 服务端和客户端共用的 wire format。服务端和客户端都依赖它，彼此不依赖，"客户端不得引用服务端内部类型"这条约束继续由 crate 边界保证 |
| `otto-extension` | plugin、skill、memory source 都是扩展机制。用户手册已有 `memory-and-extensions.md` |

## 依赖规则

依赖只能从上层指向下层。初定的层次如下，阶段中按编译结果修正，修正写回本文档。

| 层 | crate |
|---|---|
| 0 | otto-core |
| 1 | otto-agent、otto-config、otto-fs、otto-process、otto-storage、otto-http-transport、otto-herdr |
| 2 | otto-session、otto-log、otto-sandbox、otto-provider、otto-serve-protocol |
| 3 | otto-tool、otto-mcp、otto-extension、otto-approval、otto-delivery |
| 4 | otto-subagent |
| 5 | otto-application |
| 6 | otto-http-server、otto-http-client、otto-acp、otto-cli |

阶段 2 按实际依赖修正了两处：

- `otto-log` 依赖 `otto-core` 和 `otto-fs`（诊断文件通过 `otto-fs` 访问目录），所以从层 1 移到层 2。
- `otto-herdr` 只依赖 `otto-core`，所以从层 2 移到层 1。

阶段 2 结束时 `crates/otto-app/tests/crate_dependencies.rs` 中的 `LAYERS` 是：otto-core 0，otto-fs、otto-process、otto-http-transport、otto-storage、otto-herdr 1，otto-log、otto-session 2，otto-runtime 3，otto-http-client、otto-http-server 4，otto-acp 5，otto-app 6。该表由每个 crate 的实际依赖边决定，一个 crate 的层号等于它依赖的最高层加 1，没有依赖其他 crate 的 crate 为层 1，`otto-core` 为层 0。

`otto-faults` 只出现在 `[dev-dependencies]` 或 test-support feature 中。

检查方式：新增测试读取 `cargo metadata`，按上表检查每个 crate 的正式依赖只指向更低的层。这个测试替代 `crates/otto-runtime/tests/layer_boundary.rs`，后者只检查 `otto-runtime` 内部模块的层次，`otto-runtime` 拆分后不再适用。

## 分阶段计划

每个阶段单独合并到 `main`。阶段内每步一个 commit，每步编译通过并跑受影响 crate 的测试，阶段结束跑全 workspace 测试。

| 阶段 | 内容 | 前置 |
|---|---|---|
| 0 | 完成 `split-otto-platform` 的前 3 步：Pi 错误和 workspace 规范化移到 otto-session、`random` 和 `hex` 换成外部 crate、`deadline` 移入 otto-runtime | 进行中 |
| 1 | 基础设施：依赖方向测试（先按现有 10 个 crate 建表）、让 `faults_boundary.rs` 和 `scripts/code-limits.mjs` 支持嵌套目录、删除 `otto-runtime/src` 下的空目录 `workflow/`、`tui/`、`storage/` | 0 |
| 2 | 拆完 otto-platform：`os/otto-fs`（含 runtime/workspace）、`os/otto-process`、`http/otto-http-transport`、`otto-log`、`otto-herdr`，删除 otto-platform。`otto-storage`、`otto-session` 移入 `storage/`，`otto-http-server`、`otto-http-client` 移入 `http/` | 1 |
| 3 | 拆 otto-core：切断 core 内指向 agent 的引用，移出 `core/otto-agent`、`otto-config`、`http/otto-serve-protocol`。provider 编解码暂留 otto-core，阶段 4 再移 | 2 |
| 4 | 拆 adapter：`os/otto-sandbox`、`adapters/otto-provider`（含 otto-core 的编解码、auth、retry）、`adapters/otto-mcp`、`adapters/otto-tool`、`adapters/otto-extension`，failover 并入 otto-session。先切断 tool → app、tool → runtime、sandbox → app、failover → tool、mcp ↔ tool | 3 |
| 5 | 拆 service：`services/otto-approval`、`services/otto-delivery`、`services/otto-subagent`。subagent 对组装层的引用（`Runner`、`wiring::child_mailbox`）改为依赖一个由 `otto-application` 实现的接口 | 4 |
| 6 | otto-runtime 剩余部分改名为 `otto-application`，`otto-app` 改名为 `otto-cli`，`otto-cli`、`otto-acp` 移入 `frontend/`。删除 `layer_boundary.rs` | 5 |

阶段 2 已完成（2026-12-13）。拆出的 crate 是 `os/otto-fs`、`os/otto-process`、`http/otto-http-transport`、`otto-log`、`otto-herdr`，otto-platform 已删除，`otto-storage`、`otto-session` 移入 `storage/`，`otto-http-server`、`otto-http-client` 移入 `http/`。与本计划的偏差：

- `runtime/workspace`（`Workspace` 和 `.git` 只读路径）没有移入 `otto-fs`。`git_read_only.rs` 读取 `otto_session::workspace::READ_ONLY_PATHS`，而 `otto-session` 依赖 `otto-fs`，移入会形成 `otto-fs` ↔ `otto-session` 的循环依赖。它留在 `otto-runtime`。后续可选方案：把 `READ_ONLY_PATHS` 常量移到 `otto-fs`，或把 `Workspace` 放进依赖 `otto-session` 的 crate。这两个方案需要单独决定。
- `otto-fs` 的模块沿用原 `fsops` 的子模块名（`posix`、`files`、`root`、`gopath`、`canonical`，其余项在 crate 根），`otto-process` 保留 `child_fence` 和 `process_identity`，`otto-http-transport` 保留 `tls_provider` 和 `sse`，`otto-log` 和 `otto-herdr` 以原文件作为 `lib.rs`。调用方的路径只改 crate 前缀。
- `otto-http-server` 调用 `otto-http-transport` 的 `tls_provider::install`，用于取得 TLS 监听器使用的进程级 crypto provider。除此之外 `otto-http-transport` 与 `otto serve` 无关。
- 层表见"依赖规则"一节，`otto-log` 和 `otto-herdr` 的层号与初定不同。

每个阶段同时更新：`docs/code-organization.md`、`docs/development/architecture.md`、受影响 crate 的 `README.md` 和 `AGENTS.md`。新 crate 按根 `AGENTS.md` 要求带 `README.md`。

## 与进行中工作的关系

- 分支 `split-otto-platform` 已提交：`0c1941d7`（Pi 错误和 workspace 规范化移到 otto-session）、`98d4e9cc`（`random`、`hex` 换成外部 crate）。第 3 步（`deadline` 移入 otto-runtime）进行中。这 3 步就是阶段 0。
- 该分支原计划的第 4 步及以后（新建 crate、目录调整）已暂停，由本文档的阶段 2 取代。
- 已合并到 `main` 的五模块迁移（`clock`、`retry`、`urlprivacy`、`program_status`、`program_resume`）不受影响。`retry` 在阶段 4 随 provider 移入 `otto-provider`。

## 不做的事

- 不改对外行为、命令行参数、配置项、session 文件格式、`otto serve` wire format、ACP 协议。
- 不改 `chat-connector/`（Go）。
- 不改 Cargo feature 的对外含义。`otto-app` 上的 feature（如 `env-encrypted-transcripts`）随改名移到 `otto-cli`，名称不变。
- 不在本次重组中删除功能。

## 风险

| 风险 | 机制 | 处理 |
|---|---|---|
| 与其他会话并行提交冲突 | 今天已有其他会话向 `main` 提交（删除 workflow、删除 ACP sub-agent 等）。大范围移动文件后，对方的改动无法自动合并 | 每个阶段单独合并，阶段尽量短。阶段开始前 rebase 到最新 `main` |
| 反向依赖比测量的多 | 统计按 `crate::` 文本匹配，`use super::` 或重新导出的路径可能漏计 | 每个阶段开始时先删掉模块的 `pub use`、编译，按编译错误列出真实依赖 |
| crate 增多导致编译时间变化 | 拆分后增量编译可能更快，但链接和元数据处理的开销增加 | 阶段 2 和阶段 4 结束时记录 `cargo build --workspace` 的干净构建时间和增量构建时间，与阶段 0 对比 |
| 依赖方向测试漏检 | 嵌套目录中的 crate 若未纳入扫描，测试不会报错 | 测试从 `cargo metadata` 取 workspace 成员，不扫描目录 |
| 文档中的路径失效 | 23 个 crate 的 README、AGENTS.md 互相引用 | 每个阶段检查改动的 Markdown 中所有相对链接 |

## 待定问题

1. `otto-application` 是否继续拆分。组装（原 runtime/runtime，11.9k）和会话控制器（原 runtime/app，7.4k）互相引用（app → runtime 20 处，runtime → app 1 处），本方案先放在一起。
2. `otto-config` 放在第 1 层的前提是它不依赖 agent 循环。现在 config → agent 有 2 处引用（`BudgetPolicy` 等），阶段 3 把这些类型移入 otto-core 后才成立。
3. `usage`（1,050 行）放在 `otto-application`。如果阶段 4 发现 adapter 也需要它，改为单独 crate 或移入 `storage/`。
