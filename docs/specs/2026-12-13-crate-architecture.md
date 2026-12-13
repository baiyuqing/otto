# Crate 架构重组：按 ports and adapters 划分

日期：2026-12-13
状态：已批准，阶段 0 到阶段 6 均已完成（2026-12-13）。
后续：目录布局和 `LAYERS` 表由 [`2026-12-13-flat-layout-and-cohesion.md`](2026-12-13-flat-layout-and-cohesion.md) 取代。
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
    otto-fs/              基于目录描述符的文件操作、FileDriver 接口、原子发布
    otto-process/         子进程登记和统一终止、进程身份
    otto-sandbox/         Seatbelt sandbox、受限进程启动、环境变量过滤、
                          workspace 访问边界（原 runtime/workspace，2026-12-13 决定）
  storage/
    otto-storage/         SQLite 驱动边界
    otto-session/         session 文件持久化、workspace 身份、lease，并入 failover
    otto-usage/           usage 采集和统计存储（阶段 5 新增，原计划在 otto-application）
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
    otto-approval/        审批服务和持久化（阶段 4b 移出，原计划在阶段 5）
    otto-delivery/        跨 workspace 投递和定时投递（原 delivery、schedule）
    otto-subagent/        subagent 定义、启动和记录（阶段 5 移出）
  frontend/
    otto-cli/             可执行程序 otto：进程启动、命令分派、TUI、REPL（原 otto-app）
    otto-acp/             ACP 服务端和 attach relay
  otto-application/       按配置组装 agent（原 runtime/runtime）、前端共用的会话控制器
                          （原 runtime/app）
  otto-deadline/          Deadline 和 Control，monotonic 截止时间（阶段 5 新增）
  otto-config/            配置 schema 和解析（原 otto-core/src/config）
  otto-config-store/      配置文件和环境变量加载、信任、写入（原 otto-runtime/src/config，
                          阶段 4b 新增，原计划并入 otto-config，见阶段 4b 的偏差）
  otto-log/               进程日志和诊断输出
  otto-herdr/             herdr 集成
  otto-faults/            测试用故障注入，只在测试中依赖
```

目标共 28 个 crate（含 otto-config-store、otto-faults、otto-usage 和 otto-deadline），阶段 4b 结束时是 24 个，阶段 5 结束时是 28 个（含 otto-runtime 和 otto-app，它们在阶段 6 改名）。阶段 6 结束时仍是 28 个，最终目录见"最终结果"。2026-12-13 新增 `otto-random` 后是 29 个。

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

| 层 | 现有 crate（阶段 4b 结束时的实际层号） |
|---|---|
| 0 | otto-core |
| 1 | otto-agent、otto-config、otto-fs、otto-process、otto-storage、otto-http-transport |
| 2 | otto-herdr、otto-log、otto-provider、otto-serve-protocol |
| 3 | otto-session |
| 4 | otto-sandbox |
| 5 | otto-config-store |
| 6 | otto-approval |
| 7 | otto-tool |
| 8 | otto-mcp |
| 9 | otto-extension |
| 10 | otto-runtime |
| 11 | otto-http-server、otto-http-client |
| 12 | otto-acp |
| 13 | otto-app |

阶段 5 结束时的实际层号见表后的"阶段 5 已完成"一节：otto-deadline 1，otto-usage 2，otto-delivery 8，otto-subagent 10，otto-runtime 11，otto-http-server 和 otto-http-client 12，otto-acp 13，otto-app 14。

阶段 6 结束时的最终层表（`LAYERS`，层号不变，只改名）：

| 层 | crate |
|---|---|
| 0 | otto-core |
| 1 | otto-agent、otto-config、otto-deadline、otto-fs、otto-http-transport、otto-process、otto-storage |
| 2 | otto-herdr、otto-log、otto-provider、otto-serve-protocol、otto-usage |
| 3 | otto-session |
| 4 | otto-sandbox |
| 5 | otto-config-store |
| 6 | otto-approval |
| 7 | otto-tool |
| 8 | otto-delivery、otto-mcp |
| 9 | otto-extension |
| 10 | otto-subagent |
| 11 | otto-application |
| 12 | otto-http-client、otto-http-server |
| 13 | otto-acp |
| 14 | otto-cli |

`otto-faults` 是测试支持，不在层表中。

尚未建立的 crate（otto-delivery、otto-subagent、otto-application、otto-cli）的层号在各自阶段按实际依赖确定。`otto-sandbox` 含 `Workspace`，而 `Workspace` 读取 `otto-session`，所以 `otto-sandbox` 在层 4，位于 `otto-session` 之上。原初定表（阶段 2 前）把 otto-herdr 放在层 1、otto-session 和 otto-serve-protocol 放在层 2，已被实际依赖取代。

阶段 3、阶段 4a 和阶段 4b 的偏差见"分阶段计划"一节中的"阶段 3 已完成"、"阶段 4a 已完成"和"阶段 4b 已完成"。

阶段 2 按实际依赖修正了两处：

- `otto-log` 依赖 `otto-core` 和 `otto-fs`（诊断文件通过 `otto-fs` 访问目录），所以从层 1 移到层 2。
- `otto-herdr` 只依赖 `otto-core`，所以从层 2 移到层 1。

阶段 2 结束时 `crates/otto-app/tests/crate_dependencies.rs` 中的 `LAYERS` 是：otto-core 0，otto-fs、otto-process、otto-http-transport、otto-storage、otto-herdr 1，otto-log、otto-session 2，otto-runtime 3，otto-http-client、otto-http-server 4，otto-acp 5，otto-app 6。该表由每个 crate 的实际依赖边决定，一个 crate 的层号等于它依赖的最高层加 1，没有依赖其他 crate 的 crate 为层 1，`otto-core` 为层 0。

`otto-faults` 只出现在 `[dev-dependencies]` 或 test-support feature 中。

检查方式：新增测试读取 `cargo metadata`，按上表检查每个 crate 的正式依赖只指向更低的层。这个测试替代 `layer_boundary.rs`（原 `crates/otto-runtime/tests/layer_boundary.rs`，阶段 6 已删除），后者只检查 `otto-runtime` 内部模块的层次，`otto-runtime` 拆分后不再适用。

## 分阶段计划

每个阶段单独合并到 `main`。阶段内每步一个 commit，每步编译通过并跑受影响 crate 的测试，阶段结束跑全 workspace 测试。

| 阶段 | 内容 | 前置 |
|---|---|---|
| 0 | 完成 `split-otto-platform` 的前 3 步：Pi 错误和 workspace 规范化移到 otto-session、`random` 和 `hex` 换成外部 crate、`deadline` 移入 otto-runtime | 进行中 |
| 1 | 基础设施：依赖方向测试（先按现有 10 个 crate 建表）、让 `faults_boundary.rs` 和 `scripts/code-limits.mjs` 支持嵌套目录、删除 `otto-runtime/src` 下的空目录 `workflow/`、`tui/`、`storage/` | 0 |
| 2 | 拆完 otto-platform：`os/otto-fs`（含 runtime/workspace）、`os/otto-process`、`http/otto-http-transport`、`otto-log`、`otto-herdr`，删除 otto-platform。`otto-storage`、`otto-session` 移入 `storage/`，`otto-http-server`、`otto-http-client` 移入 `http/` | 1 |
| 3 | 拆 otto-core：切断 core 内指向 agent 的引用，移出 `core/otto-agent`、`otto-config`、`http/otto-serve-protocol`。provider 编解码暂留 otto-core，阶段 4 再移 | 2 |
| 4a | 拆 adapter 的前半（owner 把阶段 4 拆为 4a 和 4b）：`os/otto-sandbox`（含 `Workspace`，见阶段 3 的决定）、`adapters/otto-provider`（含 otto-core 的编解码、auth、retry），failover 并入 otto-session。先切断 sandbox → app、failover → tool | 3 |
| 4b | 拆 adapter 的后半：`otto-config-store`、`services/otto-approval`、`adapters/otto-tool`、`adapters/otto-mcp`、`adapters/otto-extension`，按这个顺序，每个 crate 一个 commit。先切断 tool → app、tool → runtime、mcp ↔ tool | 4a |
| 5 | 拆 service：`storage/otto-usage`、`otto-deadline`、`services/otto-delivery`、`services/otto-subagent`（`otto-approval` 已在阶段 4b 移出）。subagent 和 schedule 对 runtime 的引用经测量只在测试和注释中，不需要新接口，见"阶段 5 已完成" | 4 |
| 6 | otto-runtime 剩余部分改名为 `otto-application`，`otto-app` 改名为 `otto-cli`，`otto-cli`、`otto-acp` 移入 `frontend/`。删除 `layer_boundary.rs`。已完成，见"阶段 6 已完成" | 5 |

阶段 2 已完成（2026-12-13）。拆出的 crate 是 `os/otto-fs`、`os/otto-process`、`http/otto-http-transport`、`otto-log`、`otto-herdr`，otto-platform 已删除，`otto-storage`、`otto-session` 移入 `storage/`，`otto-http-server`、`otto-http-client` 移入 `http/`。与本计划的偏差：

- `runtime/workspace`（`Workspace` 和 `.git` 只读路径）没有移入 `otto-fs`。`git_read_only.rs` 读取 `otto_session::workspace::READ_ONLY_PATHS`，而 `otto-session` 依赖 `otto-fs`，移入会形成 `otto-fs` ↔ `otto-session` 的循环依赖。它留在 `otto-runtime`。后续可选方案：把 `READ_ONLY_PATHS` 常量移到 `otto-fs`，或把 `Workspace` 放进依赖 `otto-session` 的 crate。这两个方案需要单独决定。
- `otto-fs` 的模块沿用原 `fsops` 的子模块名（`posix`、`files`、`root`、`gopath`、`canonical`，其余项在 crate 根），`otto-process` 保留 `child_fence` 和 `process_identity`，`otto-http-transport` 保留 `tls_provider` 和 `sse`，`otto-log` 和 `otto-herdr` 以原文件作为 `lib.rs`。调用方的路径只改 crate 前缀。
- `otto-http-server` 调用 `otto-http-transport` 的 `tls_provider::install`，用于取得 TLS 监听器使用的进程级 crypto provider。除此之外 `otto-http-transport` 与 `otto serve` 无关。
- 层表见"依赖规则"一节，`otto-log` 和 `otto-herdr` 的层号与初定不同。

阶段 3 已完成（2026-12-13）。拆出的 crate 是 `core/otto-agent`、`otto-config`、`http/otto-serve-protocol`，`otto-core` 移到 `core/otto-core`。

阶段 3 的实际层号（`LAYERS`）：otto-core 0。otto-agent、otto-config、otto-fs、otto-process、otto-http-transport、otto-storage 1。otto-herdr、otto-log、otto-serve-protocol 2。otto-session 3。otto-runtime 4。otto-http-client、otto-http-server 5。otto-acp 6。otto-app 7。

owner 决定（2026-12-13）：`Workspace`（`otto-runtime/src/workspace`）在阶段 4 移入 `os/otto-sandbox`，不移入 `otto-fs`。原因：`git_read_only.rs` 读取 `otto_session::workspace::READ_ONLY_PATHS`，而 `otto-session` 依赖 `otto-fs`，移入 `otto-fs` 会形成循环依赖。因此 `otto-fs` 只含目录描述符文件操作、`FileDriver` 和原子发布。

与本计划的偏差：

- 切断 otto-core 对循环的引用时，移入 `otto-core` 的项：`agent::budget`、`agent::progress`、`agent::inbox`、`agent::redactor` 成为顶层模块 `budget`、`progress`、`inbox`、`redactor`。`AgentError` 移入新模块 `agent_error`，因为 `Redactor` 的方法返回并重写它。`combine_compaction_usage` 移入 `model`，与 `Usage` 在一起。`Event` 留在 `otto-agent`，因为只有 wire format 引用它。
- `agent → claude` 的唯一引用是测试 `run_tests/claude_cache_prefix.rs`，生产代码没有。该测试留在 `otto-agent`，仍通过 `otto_core::claude::protocol::build_request` 编码请求。阶段 4 把 claude 编解码移入 `otto-provider` 后，这是 `otto-agent` 对 `otto-provider` 的 dev-dependency，不影响 `LAYERS`。
- `otto-core` 的 `claude::output_budget` 读取 `config::ModelLimits`，而 `otto-config` 依赖 `otto-core`。为避免循环，上下文窗口目录 `model_limits` 留在 `otto-core`，`otto-config` 通过 `otto_core::model_limits` 使用。
- `otto-serve-protocol` 依赖 `otto-agent`（`WireEvent` 从 agent `Event` 转换），所以是层 2，不是层 2 之下。`otto-herdr` 同样依赖 `otto-agent`，从层 1 移到层 2。`otto-session` 的 turn event log 读取 `WireEvent` 和 `TURN_END` 常量，依赖 `otto-serve-protocol`，所以从层 2 移到层 3，其上的 crate 层号各加 1。
- `otto-runtime/src/config`（文件和环境变量加载，约 2.9k 行）没有移入 `otto-config`。它引用 `workspace::confined::Workspace`，而 `Workspace` 留在 `otto-runtime` 直到阶段 4，它还引用 `random`。待 `Workspace` 移入 `otto-sandbox` 后再决定。
- `otto-core` 的 `conformance` feature 只检查 `Session` 和 `Mailbox` 接口，不引用循环，没有改动。
- `otto-agent`、`otto-config`、`otto-serve-protocol` 各带一份 `tests/io_boundary.rs`，`memory_retraction_boundary.rs` 随代码移入 `otto-agent`。

阶段 4a 已完成（2026-12-13）。拆出的 crate 是 `os/otto-sandbox`（`sandbox/` 和 `Workspace`）、`adapters/otto-provider`（otto-core 的三个编解码、`provider/`、`auth/`），failover 并入 `otto-session`，`CallGuard` 移入 `otto-core`。mcp、tool、extension 属于阶段 4b，只改了调用方路径。与本计划的偏差：

- `sandbox/config_edit.rs` 没有移入 `otto-sandbox`。它修改用户配置文件的 `[sandbox]` 表，并调用 `otto-runtime` 的 `config::write_bytes` 和 `config::load_required`，不属于访问限制。它移到 `otto-runtime/src/config/sandbox_edit.rs`，调用方是 `app`、bash 工具、`otto-http-server` 和 `otto-app`。`otto-sandbox` 的其余文件不需要 `otto-runtime` 的配置层，没有其他阻塞项。`sandbox/control.rs` 和 `info.rs` 中指向 `crate::app` 的引用只在文档注释中，已改写。
- `otto-provider` 的模块布局：otto-core 的三个编解码放在 `codec::{claude, openaicompat, openairesponses}`，HTTP 客户端放在 crate 根的 `claude`、`openaicompat`、`chatgpt`，另有 `catalog`、`retry`、`auth`。编解码与客户端同名，所以编解码单独放在 `codec` 下。`provider_dialect_tests.rs` 随编解码移到 `codec/dialect_tests.rs`。
- `otto-provider` 不依赖 `otto-runtime` 的 `deadline`、`random`、`usage` 和 `fixtures::provider_http`。处理方式：`random` 中 OAuth 用到的两个函数（`random_bytes`、`random_hex`）在 `otto-provider/src/random.rs` 重复一份。`fixtures::provider_http` 只被 provider 测试使用，移入 `otto-provider` 作为测试专用模块 `origin_tests.rs`，其中新增的 `TimedControl` 替代两个重试测试使用的 `deadline::Control`。读取 `usage::Store` 的 Claude 缓存用量测试移到 `otto-runtime/tests/claude_cache_usage.rs`。
- `otto-agent` 和 `otto-provider` 互为 dev-dependency（`claude_cache_prefix` 测试用 provider 编解码，provider 的 ChatGPT 重试测试用 `Agent`）。dev-dependency 不进入 `LAYERS`，两个 crate 的正式依赖没有环。
- `CallGuard` 的签名只用 `otto_core::model::RetrySafety`，所以直接移入 `otto_core::tool`。`failover` 中的 `CommitGuard` 实现它，工具 `Registry` 从 `otto-core` 引用它。`failover/mod.rs` 中两个构造 `Registry` 的测试移到 `otto-runtime/src/tool/registry/commit_guard_tests.rs`。`failover/ownership.rs` 的两个测试用 `runtime::builder::MemoryHandle`，移到 `otto-runtime/src/runtime/builder/writer_registry_tests.rs`，`WriterRegistry` 改为 `pub` 并新增测试用的 `registered_for_test`。
- `otto-sandbox` 和 `otto-provider` 各有一个 `test-support` feature，由 `otto-runtime` 的 `test-support` 启用。`make sandbox-acceptance` 的第一行改为 `cargo test -p otto-sandbox --lib`。`scripts/check-changed.mjs` 的 `LIB_CRATES` 加入 `otto-sandbox` 和 `otto-provider`。
- 层表：`otto-provider` 依赖 `otto-config`、`otto-core`、`otto-http-transport`，是层 2。`otto-sandbox` 依赖 `otto-session`，是层 4，`otto-runtime` 及以上各加 1。`layer_boundary.rs` 中 `auth`、`provider`、`sandbox`、`workspace`、`failover` 已删除。

阶段 4b 已完成（2026-12-13）。拆出的 crate 按顺序是 `otto-config-store`、`services/otto-approval`、`adapters/otto-tool`、`adapters/otto-mcp`、`adapters/otto-extension`，每个 crate 一个 commit。与本计划的偏差：

- 新增 `otto-config-store`（层 5）。阶段 3 留下的问题"`otto-runtime/src/config` 何时移走"在阶段 4b 第 1 步解决：`Workspace` 已在 `otto-sandbox`，配置文件加载依赖 `otto-sandbox`，不能并入只依赖 `otto-core` 的 `otto-config`，所以单独成 crate。它含 `layered`、`sandbox_edit`、`model_change`、`model_listing` 和 `config` 根模块的文件读写。
- `otto-approval` 从阶段 5 提前到阶段 4b 第 2 步，位置是 `services/otto-approval`（层 6）。原因是 `tool/approval.rs`、`bash` 和 `registry` 引用 `approval` 的类型，`otto-tool` 必须在 `otto-approval` 之上，否则 tool → approval 的边要靠移动更多代码才能切断。阶段 5 只剩 `otto-delivery` 和 `otto-subagent`。`tree-sitter` 和 `tree-sitter-bash` 随 `approval/shell.rs` 移入 `otto-approval`。
- `tool/otto.rs`（审批控制工具 `Approvals`、`Queue`）没有移入 `otto-tool`。它引用 `app::Controller`，而 `app` 属于 `otto-runtime`。它移到 `otto-runtime/src/runtime/otto_tool.rs`，由 `app/approval_control.rs` 和 `runtime/retry_safety.rs` 使用。`otto-runtime/src/tool/` 目录已不存在。
- `Guard::watch_mcp` 引用 `mcp::Servers`，会形成 tool → mcp 的边。它改为 `otto_mcp::watch_project_trust(&Guard, &Arc<Servers>)`，`Guard` 留在 `otto_tool::project_guard`。MCP 工具名前缀常量 `NAME_PREFIX` 移到 `otto_tool::registry::MCP_NAME_PREFIX`，`otto-mcp` 引用它，`otto-tool` 不引用 `otto-mcp`。
- `tool/skill.rs` 和 `tool/memory_service.rs` 引用 `skill` 和 `memory`。没有把 `skill`、`memory` 移到 `otto-tool` 之下，而是让这两个工具随 `skill`、`memory` 移入 `otto-extension`（`otto_extension::tool::{skill, memory_service}`），与 `otto-mcp` 持有 MCP 工具适配器的做法相同。`otto-tool` 不引用 `skill`、`memory`。
- `otto-extension` 依赖 `otto-mcp`（plugin 运行 MCP 服务器），所以它在 `otto-mcp` 之上（层 9），与计划中的"依赖 otto-tool 和 otto-config-store"相比多一条边。
- MCP 客户端上报给服务器的 `clientInfo.version` 原来取 `otto_runtime::VERSION`。`otto-mcp` 不能引用它，改为 `otto_mcp::set_client_version`，由 `otto-runtime` 在连接服务器前以同一个值调用。未调用时使用 `otto-mcp` 的包版本。发出的内容不变。
- 测试：`FakeSandbox` 从 `otto-runtime` 的 `fixtures` 移入 `otto_sandbox::control`（`test-support`）。需要 `faults::sandbox::FaultyDriver` 的 bash 测试 `a_driver_launch_failure_is_not_started_and_runs_nothing` 移到 `otto-runtime/tests/fault_sandbox.rs`。两个需要 `Builder` 的 plugin 测试移到 `otto-runtime/src/runtime/wiring/plugin_runtime_tests.rs`。`plugin_package::Fixture` 随 `plugin` 移入 `otto-extension`，由 `test-support` feature 编译。`otto-tool`、`otto-mcp`、`otto-extension`、`otto-config-store` 各有 `test-support` feature，由 `otto-runtime` 的 `test-support` 启用。
- 这一步各 crate 各有一份私有的 `random.rs`（`otto-provider`、`otto-config-store`、`otto-tool` 等）。这些副本于 2026-12-13 合并为 `os/otto-random`，见“最终结果”。
- `layer_boundary.rs` 的 `capability` 层已空，整层删除。`config`、`approval`、`tool`、`mcp`、`skill`、`memory`、`plugin` 从表中删除。`storage_boundary.rs` 按 crate 目录扫描 `approval`、`memory`、`skill`。`GENERIC_NAME_EXCEPTIONS`（`scripts/code-limits.mjs`）已空，不再有 `config/mod.rs` 的例外。
- 工具定义不变：`crates/otto-runtime/tests/testdata/tool_definitions.jsonl` 的 md5 在阶段 4b 前后都是 `ed75c052d0fd529c1c2fab80b3639986`，`definition_parity` 测试通过。
- 实际层号（`LAYERS`）：otto-core 0。otto-agent、otto-config、otto-fs、otto-process、otto-http-transport、otto-storage 1。otto-herdr、otto-log、otto-provider、otto-serve-protocol 2。otto-session 3。otto-sandbox 4。otto-config-store 5。otto-approval 6。otto-tool 7。otto-mcp 8。otto-extension 9。otto-runtime 10。otto-http-client、otto-http-server 11。otto-acp 12。otto-app 13。

阶段 5 已完成（2026-12-13）。拆出的 crate 按顺序是 `storage/otto-usage`、`otto-deadline`（连同 `otto_core::duration_text`）、`services/otto-delivery`、`services/otto-subagent`，每个 crate 一个 commit。与本计划的偏差：

- 新增 `storage/otto-usage`（层 2，依赖 `otto-core`、`otto-agent`、`otto-storage`）。原计划把 `usage` 放进 `otto-application`，但 `subagent` 引用 `usage::Collector`，所以 `Collector`、`Sink`、记录类型、`UsageRepository` 和 SQLite `Store` 一起移出。`Store::open_in_memory` 在 `test-support` feature 下对其他 crate 的测试可见。
- 新增 `otto-deadline`（层 1，依赖 `otto-core`、`tokio` 的 time 驱动和 `tokio-util`）。`schedule` 和 `subagent` 需要 `round_to_seconds`，`subagent` 还需要 `Deadline` 和 `Control`（共 4 处引用，阶段前的测量只数了 `round_to_seconds`）。`round_to_seconds` 只是对 `chrono::TimeDelta` 的算术，移入 `otto_core::duration_text`（新增 2 个单元测试）。`Deadline` 和 `Control` 使用 `tokio::time::Instant`，而 `otto-core` 和 `otto-agent` 只在测试中依赖 `tokio`，所以单独成 crate。`otto-runtime/src/deadline.rs` 已删除。
- `schedule → runtime` 和 `subagent → runtime` 没有真实的代码依赖，因此没有引入 trait。`schedule` 对 `runtime::builder::Runner` 的引用只是文档注释（改写）。`subagent` 对 `runtime::session_resources` 的引用只是文档注释（改写）。`subagent::runner::Config` 本来就以闭包接收 `child_session`、`child_mailbox` 和 `parent_fork`，由 `runtime::wiring` 填充。
- 测试方面：`schedule` 的 worker 测试用到 `fixtures::CapturedLog`，在 `schedule/worker/tests.rs` 中保留一份私有副本（约 20 行）。`fixtures::header` 在 `otto_subagent::doubles` 中有一份副本。`fixtures::subagent_doubles` 整体移入 `otto-subagent`，改名 `doubles`，由 `test-support` feature 编译，调用方（`otto-runtime`、`otto-http-server`、`otto-app` 的测试）改为 `otto_subagent::doubles`。`doubles::test_config` 的预算时钟由 `runtime::clock::process_clock()` 改为 `otto_core::budget::untimed()`，因为 `SessionBudgetCell` 的默认策略没有时长限制，这些测试不读取时钟。`doubles::child_store` 的第三个参数由 `FaultPlan` 改为 `Option<Arc<dyn FileDriver>>`，这样 `doubles` 不依赖 `otto-faults`，唯一使用故障计划的测试自行构造 `FaultyFileDriver`。
- 一个需要运行时组装的测试移出：`subagent::runner::tests::resume::resume_delivers_parent_messages_the_child_had_not_read` 原来用 `runtime::wiring::child_mailbox()` 从 sidecar 文件恢复未读消息。它在 `otto-subagent` 中改为传入一个返回已含该消息的 mailbox 的构造闭包。`child_mailbox` 本身的行为（恢复 sidecar、排空后删除 sidecar、损坏的 sidecar 生成通知）由 `otto-runtime/src/runtime/wiring/child_mailbox_tests.rs` 测试。
- `otto-delivery` 和 `otto-subagent` 各有一个 `test-support` feature，由 `otto-runtime` 的 `test-support` 启用。`otto-delivery` 的该 feature 暴露 `Reminders` 和收据存储的测试辅助函数，`otto-subagent` 的该 feature 暴露 `doubles`。
- 供 `otto-runtime` 和前端调用的项由 `pub(crate)` 改为 `pub`（`schedule::tools`、`schedule::remind`、`subagent::runner`、`subagent::tasks`、`subagent::recovery` 等）。`subagent` 的原模块根 `mod.rs` 成为 `otto-subagent` 的 `lib.rs`，`delivery.rs` 成为 `otto-delivery` 的 `lib.rs`，`schedule/` 成为 `otto_delivery::schedule`。
- `layer_boundary.rs`：`persistence` 层只剩 `random`，`orchestration` 层已空并删除。同层环检测的单元测试改用测试自带的层表，因为真实层表已没有含两个模块的层。`storage_boundary.rs` 的 `usage`、`schedule`、`subagent` 域目录指向新 crate，`tool_argument_contract.rs` 和 `retry_safety` 的源码扫描覆盖 `otto-delivery` 和 `otto-subagent`。
- 工具定义不变：`crates/otto-runtime/tests/testdata/tool_definitions.jsonl` 的 md5 在阶段 5 前后都是 `ed75c052d0fd529c1c2fab80b3639986`，`definition_parity` 和 `tool_argument_contract` 通过。
- 依赖（生产依赖，见 `docs/code-organization.md`）：`otto-usage` 依赖 `otto-agent`、`otto-core`、`otto-storage`。`otto-deadline` 依赖 `otto-core`。`otto-delivery` 依赖 `otto-approval`、`otto-core`、`otto-fs`、`otto-log`、`otto-process`、`otto-sandbox`、`otto-session`、`otto-storage`、`otto-tool`。`otto-subagent` 依赖 `otto-agent`、`otto-approval`、`otto-core`、`otto-deadline`、`otto-extension`、`otto-fs`、`otto-process`、`otto-sandbox`、`otto-serve-protocol`、`otto-session`、`otto-storage`、`otto-tool`、`otto-usage`。
- 实际层号（`LAYERS`）：otto-core 0。otto-agent、otto-config、otto-deadline、otto-fs、otto-process、otto-http-transport、otto-storage 1。otto-herdr、otto-log、otto-provider、otto-serve-protocol、otto-usage 2。otto-session 3。otto-sandbox 4。otto-config-store 5。otto-approval 6。otto-tool 7。otto-mcp、otto-delivery 8。otto-extension 9。otto-subagent 10。otto-runtime 11。otto-http-client、otto-http-server 12。otto-acp 13。otto-app 14。

阶段 6 已完成（2026-12-13）。每步一个 commit，顺序是：`otto-runtime` 改名为 `otto-application`（目录 `crates/otto-application`），删除 `layer_boundary.rs`，`otto-acp` 移入 `crates/frontend/otto-acp`，`otto-app` 改名为 `otto-cli` 并移入 `crates/frontend/otto-cli`，最后是文档。与本计划的偏差：

- 包名、库名（`otto_application`、`otto_cli`）、依赖键、`features = [...]` 引用、`[workspace.dependencies]`、`Makefile`、`Dockerfile`、`scripts/check-changed.mjs`、`scripts/release.mjs`（`make bump` 的 `Cargo.lock` 包名列表）、`crates/frontend/otto-cli/tests/version.rs` 都按新名字更新。可执行文件仍是 `otto`，Cargo feature 名称不变（`env-encrypted-transcripts` 等）。
- `crates/otto-application` 与原 `crates/otto-runtime` 在同一层级，相对路径（`include_str!`、`../services/...` 等）不变。`otto-acp` 和 `otto-cli` 下移一级，只有各自的 `AGENTS.md` 中的 `../../` 链接改为 `../../../`。
- `layer_boundary.rs` 共 5 个测试（`modules_respect_the_layer_order` 扫描真实源码，其余 4 个是扫描器本身的单元测试），全部删除。它检查的内部顺序是 `random` < `runtime` < `app` < 测试支持。保留的约束只有两条：生产代码不引用 `fixtures` 和 `faults`（`faults_boundary.rs` 已检查），以及 `runtime` 的非测试代码不引用 `app`（目前无测试检查，已在 `docs/development/architecture.md` 说明）。没有重建测试。
- `otto_application::runtime` 和 `otto_application::app` 两个内部模块名保留。路径 `otto_application::runtime` 中的 runtime 指组装一个可运行 agent，这个含义与 crate 名 `otto-application` 并存时需要读文档才能区分。改模块名要改所有 `otto_application::runtime::` 和 `otto_application::app::` 的引用，不在本阶段范围内。可选方案：`runtime` 改为 `assembly`，`app` 改为 `session_controller`，各自单独一个 PR。
- 安装方式（`make install`）不变。CHANGELOG 在 Unreleased 下加了一条开发类条目，说明包改名和 `-p otto-cli`。
- 工具定义不变：`crates/otto-application/tests/testdata/tool_definitions.jsonl` 的 md5 仍是 `ed75c052d0fd529c1c2fab80b3639986`。

## 最终结果

共 29 个 crate，其中 28 个有层号，`otto-faults` 是测试支持。2026-12-13 把 8 份私有的 `random.rs`（`otto-provider`、`otto-tool`、`otto-cli`、`otto-application`、`otto-config-store`、`otto-log`、`otto-subagent`、`otto-session`）合并为 `os/otto-random`，它只依赖 `getrandom` 和 `hex`，层号 1。

| 目录 | crate |
|---|---|
| `crates/core/` | `otto-core`、`otto-agent` |
| `crates/os/` | `otto-fs`、`otto-process`、`otto-random`、`otto-sandbox` |
| `crates/storage/` | `otto-storage`、`otto-session`、`otto-usage` |
| `crates/http/` | `otto-http-transport`、`otto-serve-protocol`、`otto-http-server`、`otto-http-client` |
| `crates/adapters/` | `otto-provider`、`otto-tool`、`otto-mcp`、`otto-extension` |
| `crates/services/` | `otto-approval`、`otto-delivery`、`otto-subagent` |
| `crates/frontend/` | `otto-cli`、`otto-acp` |
| `crates/`（顶层） | `otto-application`、`otto-deadline`、`otto-config`、`otto-config-store`、`otto-log`、`otto-herdr`、`otto-faults` |

最终层号（`LAYERS`）：otto-core 0。otto-agent、otto-config、otto-deadline、otto-fs、otto-http-transport、otto-process、otto-random、otto-storage 1。其余层号不变。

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
2. `otto-config` 放在第 1 层的前提是它不依赖 agent 循环。阶段 3 已把 `BudgetPolicy` 等类型移入 otto-core，`otto-config` 只依赖 `otto-core`，层 1 成立。
3. `usage`（1,050 行）放在 `otto-application`。如果阶段 4 发现 adapter 也需要它，改为单独 crate 或移入 `storage/`。已解决：`otto-subagent` 引用 `Collector`，阶段 5 第 1 步移入 `storage/otto-usage`。
