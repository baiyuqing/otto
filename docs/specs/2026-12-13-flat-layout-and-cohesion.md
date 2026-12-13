# Crate 平铺布局与按职责拆分

日期：2026-12-13
状态：已批准（2026-12-13），已完成
取代：[`2026-12-13-crate-architecture.md`](2026-12-13-crate-architecture.md) 中的分类目录（`core/`、`os/`、`storage/`、`http/`、`adapters/`、`services/`、`frontend/`）和 15 级 `LAYERS` 表。该文档中的 ports and adapters 方向和依赖方向测试继续有效。

## 结论

1. `crates/` 改为平铺，每个 crate 一个目录 `crates/<名字>`，目录名不带 `otto-` 前缀。包名和 lib 名保留前缀（`otto-core`、`otto_core`）。
2. 层级关系写在一份从下往上讲的架构文档 `docs/development/architecture.md` 中。依赖方向测试保留，15 个编号层改为 7 个命名层。
3. 每个 crate 只有一个职责。按 SOLID 原则逐个检查现有 29 个 crate，其中 10 个承担多个职责，2 个需要进一步测量，拆分后共 48 个 crate。crate 数量不设上限，不接受一个 crate 承担多个职责。

## 问题

当前布局有四个问题，前三个由 owner 在 2026-12-13 提出，第四个由本次检查发现。

1. 目录同时用三套分类标准：按技术类别（`os/`、`storage/`、`http/`）、按六边形角色（`core/`、`adapters/`、`services/`）、按交付形态（`frontend/`）。`otto-session` 放在 `storage/`，但它也是 `Session` port 的 adapter。读者不能从职责推出目录。顶层还有 7 个不属于任何分类的 crate。
2. 从目录和 `LAYERS` 表看不出 Otto 如何构建。15 个层号是现有依赖的拓扑排序结果，例如 config-store 5、approval 6、tool 7、mcp 8、extension 9、subagent 10，不对应任何架构概念。
3. 每个目录名都带 `otto-` 前缀，浏览目录树时这 5 个字符不提供信息。
4. 10 个 crate 承担多个职责，见"现状检查"。

## 已确认的决策

### 平铺，目录名不带前缀

对照的项目都不按层级建目录：

| 项目 | `crates/` 组织 |
|---|---|
| rust-analyzer | 37 个平铺，目录名不带前缀，层级由名字族体现（`hir-def`、`hir-ty`、`hir`、`ide-db`、`ide`） |
| uv | 92 个平铺，目录名带 `uv-` |
| zed | 239 个平铺，目录名不带前缀 |
| wasmtime | 38 个平铺，目录名不带前缀 |
| Codex | 175 个，大部分平铺，另有 `utils/` 和 `ext/` 两个目录，目录名不带前缀，包名带 `codex-` |

包名保留前缀的原因：

- lib 名 `core` 与 Rust 内置的 `core` crate 冲突。serde、thiserror 的 derive 宏展开为 `::core::fmt` 等路径，依赖一个名为 `core` 的 crate 会使这些路径解析失败。
- `Cargo.lock` 中已有外部 crate `log`，workspace 中再有一个 `log` 包会要求同时使用两者的 crate 重命名其中一个。
- `examples/foundation-consumer/Cargo.toml` 按包名依赖 `otto-core`、`otto-fs`、`otto-session`、`otto-storage`，外部 git 依赖方式相同。

### 层级写在架构文档里

`docs/development/architecture.md` 改写为从下往上的结构：每层一节，列出该层的 crate、每个 crate 的一句话职责、同层内部的依赖。新读者先读这份文档。`docs/code-organization.md` 保留"任务到负责 crate"的路由表，不重复层级说明。

依赖方向测试 `crate_dependencies.rs` 的 `LAYERS` 改为 7 个命名层，每层列出它的 crate。规则不变：生产依赖只能指向更低的层或同一层，同层内部无环（Cargo 拒绝环）。测试另外检查架构文档列出的层和 crate 与 `LAYERS` 一致，文档与测试不会不同步。

## 内聚判定标准

在 crate 粒度上应用 SOLID：

- **单一职责（SRP）**：crate 的 README 用一句话说明职责，这句话不能用"和"连接两件可以独立变化的事。判定方法：列出 crate 每个顶层模块的变更原因，存在两个互不相关的变更原因就拆分。
- **开闭（OCP）**：新增 provider、工具、扩展或前端时，新增一个实现 crate，在组装层注册。不修改 `otto-agent` 和 port 所在的 crate。
- **里氏替换（LSP）**：同一 port 的实现可以互换。已有 `Session`、`Mailbox` 的 conformance 测试，新增 port 时同时提供它的 conformance 测试。
- **接口隔离（ISP）**：一个 crate 只依赖它实际调用的接口。只需要 `Tool` trait 的 crate 不应依赖包含 bash、web 实现的 crate。
- **依赖倒置（DIP）**：`otto-agent` 只依赖 port。存储格式、操作系统沙箱和网络客户端等具体实现不放在 port 所在的 crate。

## 现状检查

行数为非测试代码。数据取自 2026-12-13 的 `main`（`otto-random` 合并后）。

| crate | 行数 | 结论 | 证据 |
|---|---|---|---|
| otto-core | 19,857 | 多职责 | 同时包含 port 和领域类型、Pi v3 JSONL 存储格式（`session/pi.rs`、`session/codec.rs`、`session/context.rs`，约 4.9k 行）、turn 限额策略（`budget` 899、`progress` 725）、秘密和 PII 处理（`redactor` 2,137、`safetext` 282）、模型 context window 目录（`model_limits` 496） |
| otto-sandbox | 9,812 | 多职责 | 操作系统沙箱（`seatbelt` 4,419、`process`、`environment`）之外，还有 workspace 文件访问边界（`workspace` 834）和 URL 凭据检测（`urlprivacy` 774、`gourl` 480） |
| otto-session | 13,687 | 多职责 | transcript 持久化之外，还有 workspace 归属标记（`workspace` 611）和 workspace 路径规范化（`workspace_path`）。`otto-sandbox` 依赖 `otto-session` 只为了 `workspace::{MARKER, READ_ONLY_PATHS, initialize}` |
| otto-serve-protocol | 1,495 | 多职责，名称不符 | turn 事件 JSON（`events`，`otto-session` 把它写入事件日志）、前端 transcript 渲染（`transcript`，由 otto-acp、otto-cli、otto-subagent 使用）、SSE 帧格式（`sse`，只有 otto-http-server 使用）、MCP 状态行（`mcp`）。内容不限于 HTTP 协议 |
| otto-provider | 10,720 | 多职责 | provider 编解码和客户端之外，还有 ChatGPT 登录和凭据（`auth` 2,630），后者被 otto-application、otto-cli、otto-mcp、otto-subagent、otto-tool 使用 |
| otto-tool | 9,595 | 多职责，违反 ISP | `Tool` trait 和注册表与 bash、web、edit 等实现在同一 crate。otto-delivery 只用 `result`，otto-mcp 只用 `project_guard`、`registry`、`result`，却依赖了 tree-sitter、htmd 等实现依赖 |
| otto-extension | 6,182 | 多职责 | plugin、skill、memory 三种扩展在一个 crate。内部依赖为 plugin → skill（8 处）、plugin → memory（1 处），skill 与 memory 互不依赖 |
| otto-delivery | 4,552 | 多职责 | 跨 workspace 投递（`lib`、`receipt`、`tool`）与定时任务（`schedule` 3,079，含存储、worker、时间解析）是两个变更原因 |
| otto-application | 21,015 | 多职责 | `runtime/`（12,284，从配置组装一个可运行的 agent）和 `app/`（7,390，各前端共用的会话控制器 `Controller`）。两者之间唯一的反向引用是 `runtime/otto_tool.rs` 调用 `app::controller_with_approvals` 4 次 |
| otto-cli | 31,018 | 多职责 | 命令行解析和子命令之外，`terminal/`（23,709）是完整的 TUI 和 REPL |
| otto-agent | 11,220 | 待测量 | 循环之外有约 3.7k 行 compaction 和 summary（`compaction`、`compaction_select`、`summary*`、`context_estimate`）。需要测量 compaction 是否可以通过 trait 与循环分开 |
| otto-http-server | 12,136 | 待测量 | `turn_runner.rs` 写着"Turn lifecycle on the server: wake loop, queued turns, approvals and turn start"，而 `otto-application/src/app/mod.rs` 写着 REPL、`otto serve` 和 TUI 都使用同一个 `Controller`。需要确认是否存在两份 turn 生命周期实现 |
| otto-config、otto-config-store | 7,349、2,208 | 内聚，有同名模块 | 一个是配置模型，一个是配置文件读写，职责不同。两者都有 `layered` 模块，执行时按职责改名 |
| 其余 15 个 | | 内聚 | otto-fs、otto-process、otto-random、otto-storage、otto-http-transport、otto-deadline、otto-herdr、otto-log、otto-usage、otto-approval、otto-mcp、otto-subagent、otto-http-client、otto-acp、otto-faults，各自只有一个变更原因 |

## 拆分方案

每项给出新 crate、来源、依赖变化。"执行前测量"的项在对应步骤开始时先按符号测量，测量结果与本文不符时停下报告。

### 1. 新建 `workspace`

- 来源：`otto-sandbox/src/workspace.rs`（受限的 `Workspace`、`.git` 只读保护）、`otto-session/src/workspace.rs`（workspace 归属标记）、`otto-session/src/workspace_path.rs`（`lock_directory`、`canonical_workspace`）、`otto-session` 的 `workspace_key`。
- 职责：workspace 目录的身份和文件访问边界。
- 依赖变化：删除 otto-sandbox → otto-session。otto-config-store 只用 `Workspace`，改为依赖 `workspace`，不再依赖 otto-sandbox。foundation 示例的 `otto_session::workspace_key` 改为 `otto_workspace::workspace_key`。

### 2. 新建 `redact`

- 来源：otto-core 的 `redactor`、`safetext`，otto-sandbox 的 `urlprivacy`、`gourl`。
- 职责：在进程和 provider 边界检测并移除秘密和 PII。
- 依赖：`otto-core`（`redactor` 使用 `agent_error`、`model`、`provider`）。

### 3. 拆分 otto-core

- 新建 `turn-limits`：`budget`、`progress`。职责是规定一个 turn 何时必须停止。使用方为 otto-agent、otto-application、otto-approval、otto-config、otto-log、otto-subagent。
- 新建 `model-catalog`：`model_limits`。职责是模型 context window 数据。使用方为 otto-config、otto-provider。执行时检查 otto-provider 的 `catalog` 是否属于同一职责。
- 新建 `transcript`（包名 `otto-transcript`）：transcript 记录模型、它的 Pi v3 JSONL 编码，以及存放它的 `Session` port。原 `otto_core::session` 整个模块移入：`Session`、`MemorySession`、`pi`、`codec`、`context`、`compaction`、`fork`、`trace`、`turn`、`plan`、`operation`、`memory_recall`、`provider_call`、`recall`、`local_command`、`session_types`，以及 `Session` 的 conformance 检查（feature `conformance`，默认开启）。使用方为 otto-agent、otto-application、otto-session、otto-subagent、otto-tool、otto-delivery、otto-serve-protocol、otto-http-client、otto-http-server、otto-acp、otto-cli。
- otto-core 保留：port（`Provider`、`ToolExecutor`、`Mailbox`）、模型和消息类型、approval、memory、goal 契约、`inbox`、`agent_error`（含 `session_error::SessionError`）、`remote_compaction::RemoteCompaction`、`redaction::RecallRedaction`、`Mailbox` 的 conformance 检查和 `conformance::Failure`。

### 4. 拆分 otto-serve-protocol

- 新建 `events`：turn 事件 JSON（`events.rs`）。它同时是 `otto-session` 事件日志的存储格式和 SSE 传输格式，名称不再限定 HTTP。
- 新建 `transcript-view`：`transcript.rs` 中把历史和实时事件折叠成显示用 transcript 的 reducer，以及 `format_args_compact`。使用方为 otto-acp、otto-cli、otto-subagent。
- `sse.rs` 帧格式移入 `http-transport`，与已有的 SSE 解析器放在一起。
- `McpServer` 移入 `mcp`，它描述 MCP server 的状态，由 otto-mcp 产生。
- 删除 otto-serve-protocol。

### 5. 新建 `auth`

- 来源：otto-provider 的 `auth`。
- 职责：ChatGPT 登录流程和凭据读写。
- otto-provider 改为依赖 `auth`。

### 6. 拆分 otto-tool

- `tool`：`Tool` trait、定义、结果类型、注册表、approval 适配、`project_guard`。这是工具的 port。
- `file-tools`：`read`、`write`、`edit`。
- `shell-tool`：`bash`、`bash_output`（含 tree-sitter-bash 依赖）。
- `web-tools`：`web_fetch`、`web_search`（含 htmd、encoding_rs 依赖）。
- `session-tools`：`plan`、`goal`、`session_info`、`session_directory`。
- `model-tools`：`models`（`list_models`）。它随 provider 的目录 API 变化，不随会话记录模型变化，所以不并入 `session-tools`（2026-12-13 步骤 6 的决定）。
- 注册表不依赖具体工具。默认工具集由组装层注册，新增工具不修改 `tool`（OCP）。
- otto-mcp、otto-delivery 和 skill、memory、plugin 只依赖 `tool`（ISP）。otto-subagent 按它实际使用的工具依赖对应 crate。
- 执行前测量：注册表当前如何构造默认工具集。

### 7. 拆分 otto-extension

- `skill`：skill 加载和 skill 工具（`tool/skill.rs`）。
- `memory`：memory 客户端和 memory 工具（`tool/memory_service.rs`）。
- `plugin`：plugin 包、hooks、运行时，依赖 `skill`、`mcp`，`memory` 只在测试中使用（见步骤 7 记录）。

### 8. 拆分 otto-delivery

- `delivery`：跨 workspace 投递和回执。
- `schedule`：定时任务的存储、worker、时间解析和提醒，依赖 `delivery`。

### 9. 拆分 otto-application

- `assembly`：从配置组装一个可运行的 agent（原 `runtime/`，不含 `otto_tool.rs`）。这是组装根（composition root）。
- `controller`：各前端共用的会话控制器（原 `app/`）和 `otto` 工具（原 `runtime/otto_tool.rs`）。依赖 `assembly`。
- 名称 `assembly`、`controller` 可以在批准时修改。

### 10. 拆分 otto-cli

- `tui`：终端界面和 REPL（原 `terminal/`）。
- `cli`：参数解析、子命令和进程入口，依赖 `tui`。可执行文件仍为 `otto`。

### 11. 两项调查

- otto-http-server 的 `turn_runner` 与 `Controller` 是否重复实现 turn 生命周期。若重复，server 改用 `Controller`，单独作为一步。
- otto-agent 的 compaction 能否通过 trait 与循环分开。若能，新建 `compaction`，循环只依赖 trait。

调查结果写回本文档，经批准再执行。

## 目标布局

| 层 | crate | 说明 |
|---|---|---|
| base | fs, process, random, storage, http-transport | 通用基础库，不含 Otto 领域类型，不依赖其他 workspace crate |
| domain | core, transcript, redact, turn-limits, model-catalog, deadline, workspace, config | port、领域类型、存储格式和配置模型 |
| agent | context-estimate, compaction, agent, events, transcript-view | agent 循环、compaction 的选择和摘要函数、token 估算和 turn 事件 |
| infra | config-store, session, sandbox, provider, auth, usage, log, herdr | port 的实现：持久化、沙箱、模型接入、日志 |
| capabilities | approval, tool, file-tools, shell-tool, web-tools, session-tools, model-tools, mcp, skill, memory, plugin, delivery, schedule, subagent | 模型可调用的能力和它们的审批 |
| application | assembly, controller | 组装和会话控制 |
| interfaces | http-server, http-client, acp, tui, cli | 对外入口 |
| （测试） | faults | 只用于测试，不参与分层 |

共 48 个 crate（47 个参与分层）。`compaction` 和 `context-estimate` 属于 agent 层。

同层内部的生产依赖（其余依赖都指向更低的层）。下面的列表按步骤 12 完成时（commit 9cdd1939）`cargo metadata` 的结果列出，只计生产依赖，不计 dev-dependency：

- base：无同层依赖。
- domain：config → core、model-catalog、turn-limits。deadline、redact、transcript、turn-limits → core。core、model-catalog、workspace 不依赖同层 crate，workspace 只依赖 base 层的 fs 和 random。
- agent：compaction → context-estimate，agent → compaction、context-estimate，events → agent，transcript-view → events。
- infra：provider → auth。session 与 sandbox 不再相互依赖，两者都依赖 domain 层的 workspace。
- capabilities：approval 不依赖同层 crate。tool → approval。file-tools、web-tools、model-tools、session-tools、memory、delivery → tool。shell-tool、mcp、schedule → tool、approval。skill → tool、file-tools。plugin → tool、skill、mcp，memory 只是 plugin 的 dev-dependency。subagent → tool、approval、session-tools、skill、plugin。schedule 与 delivery 互不依赖。
- application：controller → assembly。
- interfaces：cli → tui、acp、http-server。acp → http-server、http-client。tui → http-client。cli 不直接依赖 http-client。

## 执行步骤

每步一个本地分支，完成后合并到本地 `main`，然后执行 `cargo clean`。每步保持构建通过、工具定义（`tool_definitions.jsonl`）md5 不变、wire 和会话格式不变。

| 步骤 | 内容 |
|---|---|
| 0 | 平铺：`crates/<分类>/otto-x` 移到 `crates/x`，只改路径，不改代码。已完成，commit 62c821ed |
| 1 | `workspace`。已完成，commit bedf6be8 |
| 2 | `redact`。已完成，commit 72ae14b8 |
| 3 | otto-core 拆分：`turn-limits`、`model-catalog`、`transcript`。3a（`model-catalog`、`turn-limits`）已完成，commit 6caf359d、b536ffd4。3b（`transcript`）已完成，commit fd7e9013。步骤 3 全部完成 |
| 4 | otto-serve-protocol 拆分：`events`、`transcript-view`，sse 和 `McpServer` 移走。已完成，commit 38fca6af（`events`）、c7973891（`transcript-view`）、902a9c97（sse）、c97d2601（`McpServer` 和删除 otto-serve-protocol） |
| 5 | `auth`。已完成，commit a2d93d1b |
| 6 | otto-tool 拆分：`file-tools`、`shell-tool`、`web-tools`、`session-tools`、`model-tools`。已完成，commit 92fad5e6（拆分和各 crate 的 README、AGENTS）、文档 commit 紧随其后 |
| 7 | otto-extension 拆分：`skill`、`memory`、`plugin`。已完成，commit 7ef235a7（拆分和各 crate 的 README、AGENTS）、文档 commit 紧随其后 |
| 8 | otto-delivery 拆分。已完成，commit 95537bc8（拆分和 `otto-schedule` 的 README、AGENTS）、文档 commit 紧随其后 |
| 9 | otto-application 拆分。已完成，commit 09c915a0（拆分和 `otto-assembly`、`otto-controller` 的 README、AGENTS）、文档 commit 紧随其后 |
| 10 | otto-cli 拆分。已完成，commit aa41317e（拆分和 `otto-tui` 的 README、AGENTS）、文档 commit 紧随其后 |
| 11 | 两项调查，结果写回本文档。调查 A 结论为 http-server 内聚。调查 B 的部分拆分（`context-estimate`、`compaction`）已完成，commit 1a43fe7c |
| 12 | `LAYERS` 改为命名层，改写 `docs/development/architecture.md`，测试检查文档与 `LAYERS` 一致，更新各 README 和 `docs/code-organization.md`。已完成，commit d8447d26（测试和 `architecture.md`），文档 commit 紧随其后 |

### 步骤 1 记录

与方案不同或方案未写明的地方：

- **错误类型**：新建 `otto_workspace::Error`，有两个变体：`InvalidIdentity`（marker 无效，或与 `memory.workspace_ids` 冲突）和 `Other(String)`（其余失败，消息原样使用）。原因是原有函数返回的 `PiError` 有两种 kind（`Invalid` 和 `Other`），不全是 I/O 失败。`otto-session` 在 `fsops::workspace_error` 中把两个变体转换回 `PiError::invalid` 和 `PiError::other`，用户可见的错误文本和 kind 不变。`Workspace` 和 `refuse_git_read_only` 本来返回 `std::io::Error`，没有改动。
- **`trusted_projects` 留在 otto-cli**：`admission.rs` 中的 `trusted_projects` 调用 `otto_config::parse` 读取配置文件，而 `workspace` 不依赖 `otto-config`。它只有 otto-cli 使用，移到 `crates/cli/src/serve/workspaces.rs`，函数体不变。`admit_workspace` 和 `canonicalize_workspace_roots` 随 `admission.rs` 移入 `workspace`。
- **`super::write` 不是代码依赖**：`confined.rs` 中的 `super::write::write_file_atomic` 只出现在文档注释里，`write_file_atomic` 实际在 `otto-tool/src/write.rs`。该注释改为不带链接的文字，没有移动 `write`。
- **模块名**：`session/src/workspace.rs` 移为 `otto_workspace::identity`，`workspace_path.rs` 移为 `otto_workspace::path`，`workspace/admission.rs` 移为 `otto_workspace::admission`。`otto-sandbox` 的 `workspace::confined` 和 `workspace::git_read_only` 移为 `otto_workspace::confined` 和 `otto_workspace::git_read_only`。`identity::session_key` 由 `pub(crate)` 改为 `pub`，供 `otto-session` 调用。
- **依赖**：`otto-workspace` 依赖 `otto-fs`、`otto-random` 和外部 crate，不依赖 `otto-core`、`otto-session`、`otto-sandbox`、`otto-config`。`otto-session` 删除对 `otto-config` 的依赖，原先只有 `admission.rs` 中的 `trusted_projects` 使用它。
- **层号**：`otto-workspace` 在当前编号表中为 2。`otto-session`、`otto-sandbox`、`otto-config-store` 都降为 3。第 4、5 层空出，步骤 12 重写 `LAYERS` 时处理。
- **foundation 示例**：依赖改为 `otto-fs`、`otto-storage`、`otto-workspace`。`otto-core` 的依赖删除，因为示例代码从未直接使用它，只是通过 `otto_session::workspace_key` 返回的 `PiError` 间接引用。因此示例不再检查 `otto-core` 作为外部依赖的可用性。步骤 3 之后如需检查，应在示例中直接使用 `otto-core` 的类型。

### 步骤 2 记录

与方案不同或方案未写明的地方：

- **core 的 `Session` port 引用了 `Redactor`**：`Session::citation_sources` 的参数 `_redactor: &Redactor`（`crates/core/src/session/mod.rs`）使 core 依赖具体的 `Redactor`，而 `otto-redact` 依赖 `otto-core`，形成环。决定（依赖倒置）：在 `otto_core::session::recall` 新增 trait `RecallRedaction`，只有 `allows_dynamic_content(&self) -> bool` 和 `redact_local_recall(&self, text: &str) -> Option<String>` 两个方法，即 `otto-session` 的 `recall` 实际调用的方法。port 参数改为 `&dyn RecallRedaction`，`otto-redact` 为 `Redactor` 实现该 trait。`otto-session` 的 `Store::recall`、`recall_citation_sources`、`safe_text` 和 `SessionHandle::recall` 都只用这两个方法，改为 `&dyn RecallRedaction`，`otto-application` 的 `SharedSession` 同样。`otto-agent` 的 `compaction.rs` 仍传 `&Redactor`，自动转换为 trait 对象。行为不变。
- **`tool::redaction` 随 `redactor` 一起移走**：`crates/core/src/tool/redaction.rs` 调用 `safetext::contains_redaction_marker`，而 `redactor/feedback.rs` 又调用它，三者互相引用。决定：把它移为 `otto_redact::tool_arguments`，公开项名称不变（`argument_error`、`guards_arguments`、`contains_placeholder`、`placeholder_only`、`ARGUMENT_POLICY`、`ARGUMENT_ERROR`）。移动前核对过，core 内没有其他代码使用它。`otto-agent` 和 `otto-tool` 改为调用 `otto_redact::tool_arguments::...`。工具定义的 md5 不变。移动后 core 不含 `redactor`、`safetext` 和工具参数检查。
- **依赖**：`otto-redact` 依赖 `otto-core`、`regex`、`memchr`、`url`、`base64`、`sha2`、`chrono`、`serde_json`。`memchr` 和 `url` 在 core 中不再被使用，已从 `otto-core` 的 `Cargo.toml` 删除，`memchr` 加入 `[workspace.dependencies]`（版本与锁文件一致）。`regex`、`base64`、`sha2`、`chrono` 在 core 其他模块仍被使用，保留。`otto-sandbox` 不再直接使用 `otto-core`，改为依赖 `otto-redact`（`SecretCollector` 和 `urlprivacy`），删除对 `otto-core` 的依赖。
- **新增依赖方**：`otto-agent`、`otto-log`、`otto-provider`、`otto-session`、`otto-sandbox`、`otto-tool`、`otto-mcp`、`otto-extension`、`otto-subagent`、`otto-application`、`otto-cli` 依赖 `otto-redact`。
- **层号重算**：`otto-agent` 使用 `Redactor`，所以 `otto-redact` 必须低于 `otto-agent`，原编号表无法容纳。决定：`LAYERS` 重新计算为最长依赖路径（无工作区依赖为 0，否则为 1 加依赖的最高层号），`otto-faults` 的处理不变。步骤 12 再改为命名层。新编号：0 为 `otto-core`、`otto-fs`、`otto-http-transport`、`otto-process`、`otto-random`、`otto-storage`，1 为 `otto-config`、`otto-deadline`、`otto-redact`、`otto-workspace`，2 为 `otto-agent`、`otto-config-store`、`otto-log`、`otto-provider`、`otto-sandbox`，3 为 `otto-herdr`、`otto-serve-protocol`、`otto-usage`，4 为 `otto-session`，5 为 `otto-approval`，6 为 `otto-tool`，7 为 `otto-delivery`、`otto-mcp`，8 为 `otto-extension`，9 为 `otto-subagent`，10 为 `otto-application`，11 为 `otto-http-client`、`otto-http-server`，12 为 `otto-acp`，13 为 `otto-cli`。`docs/code-organization.md` 中的层图、边表和层号文字同步改写。
- **`gourl` 保持私有**：`gourl` 只被 `urlprivacy` 使用，在 `otto-redact` 中仍是私有模块（`mod gourl`）。

### 步骤 3a 记录

与方案不同或方案未写明的地方：

- **按契约和策略拆分 `budget`、`progress`**：`otto-core` 自己的契约引用 `budget::{Exceeded, HolderHandle, UserPause}` 和 `progress::Stall`（`AgentError`、`Diagnostics`、`OperationControl`），所以这些项不能移走，`otto-core` 也不能依赖新 crate。决定：`otto_core::budget` 和 `otto_core::progress` 两个模块名保留，只含被契约引用的类型。下表给出每一项的去向。移动前测量：移走的部分占原 `budget` 和 `progress` 共 2.3k 行（含测试）中的约 2.2k 行，`otto-core` 留下 180 行，不满足"策略部分不足三分之一"的停止条件。
- **`HolderHandle` 引用了具体的 `RootBudget`**：`HolderHandle` 和 `UserPause` 原先持有 `Arc<HolderShared>`，其中有 `RootBudget` 和时钟，所以不能原样留在 core。决定（依赖倒置，与步骤 2 的 `RecallRedaction` 相同）：core 新增 trait `budget::HolderControl`，方法为 `begin_pause` 和 `end_pause`。`HolderHandle` 和 `UserPause` 持有 `Arc<dyn HolderControl>`，`pause_for_user` 调用 `begin_pause`，`UserPause` 的 `Drop` 调用 `end_pause`。`otto-turn-limits` 的 `HolderShared` 实现该 trait，方法体是原来 `pause_for_user` 和 `UserPause::drop` 中对 phase 和时钟的同一段代码，行为不变。
- **`otto-log` 不依赖 `turn-limits`**：方案列出的使用方包含 `otto-log`，测量后它只使用 `Exceeded`、`BudgetKind`、`Stall`、`StallKind`，这些留在 core，所以 `otto-log` 没有新增依赖。`turn-limits` 的使用方是 `otto-agent`、`otto-application`、`otto-approval`、`otto-config`、`otto-subagent`。
- **`model-catalog` 无依赖**：`model_limits.rs` 整体移为 `otto_model_catalog`，没有改动代码，不依赖任何工作区 crate 或外部 crate。otto-core 没有其他模块使用它。`otto-provider` 的 `catalog` 和 `catalog_cache` 是向 provider 网络查询模型列表（`CatalogModel`、`ModelCatalog` 和 ChatGPT 账号范围的缓存），不含 context window 数据，不属于同一职责，没有移动。
- **层号重算**：`otto-config` 依赖 `otto-turn-limits`（层 1），升为 2。`otto-config-store` 和 `otto-provider` 随之升为 3。新编号：0 为 `otto-core`、`otto-fs`、`otto-http-transport`、`otto-model-catalog`、`otto-process`、`otto-random`、`otto-storage`，1 为 `otto-deadline`、`otto-redact`、`otto-turn-limits`、`otto-workspace`，2 为 `otto-agent`、`otto-config`、`otto-log`、`otto-sandbox`，3 为 `otto-config-store`、`otto-herdr`、`otto-provider`、`otto-serve-protocol`、`otto-usage`，4 至 13 与步骤 2 相同。

`budget`、`progress` 的拆分：

| 项 | 去向 | 原因 |
|---|---|---|
| `budget::Exceeded`、`BudgetKind` | 留在 `otto_core::budget` | `AgentError::BudgetExceeded` 和 `Diagnostics::turn_budget_exceeded` 引用 |
| `budget::HolderHandle`、`UserPause`、新 trait `HolderControl` | 留在 `otto_core::budget` | `OperationControl::holder` 返回 `HolderHandle` |
| `progress::Stall`、`StallKind` | 留在 `otto_core::progress` | `AgentError::NoProgress` 和 `Diagnostics::turn_stalled` 引用 |
| `budget::Limit`、`BudgetPolicy`、`DEFAULT_MAX_*` | `otto_turn_limits::budget` | 只有配置和策略使用，core 的契约不引用 |
| `budget::RootBudget`、`TurnBudget`、`BudgetScope` | `otto_turn_limits::budget` | 计数和判定 |
| `budget::Holder`（实现 `HolderControl`）、`clock`（`MonotonicClock`、`SharedClock`、`Untimed`、`untimed`、`ManualClock`） | `otto_turn_limits::budget` | 活动时间计量 |
| `budget::SessionBudgetCell`、`SessionBudget`、`WakeGate`、`Withheld`、`SkipReport` | `otto_turn_limits::budget` | 会话级预算根，core 的契约不引用 |
| `progress::ProgressPolicy`、`ProgressGuard`、`canonical_arguments`、`DEFAULT_REPEATED_CALLS`、`DEFAULT_CONSECUTIVE_FAILURES` | `otto_turn_limits::progress` | 观察工具调用并判定停滞 |

### 步骤 3b 记录

与方案不同或方案未写明的地方：

- **移动范围从 Pi v3 格式扩大到整个 `session` 模块**：方案只移 `pi.rs`、`codec.rs`、`context.rs`，`Session` port 留在 core。移动前测量：`session` 模块其余文件都建立在该格式上，`fork.rs` 调用 `codec::decode_pi_entry`，`context.rs` 使用 `plan`、`memory_recall`、`turn` 和 `compaction`，`trace`、`session_types` 和 `mod.rs` 使用 `context` 和 `pi`。整个模块在自身之外只依赖 `crate::goal` 和 `crate::model`。决定：整个模块移入 `otto-transcript`，crate 根（`lib.rs`）是原 `session/mod.rs`，所以原路径 `otto_core::session::X` 对应 `otto_transcript::X`，`session::codec::...` 对应 `otto_transcript::codec::...`。移动的代码含测试约 13.4k 行（`git mv`，历史保留）。
- **`Session` trait 的签名不引用 Pi 类型**：执行前测量的结论。签名只用 `Message`、`OperationFact`、`OperationLedger`、compaction、`PlanStep`、`TurnMemoryReferences`、`recall::CitationSources` 等 transcript 自己的类型，所以 `Session` 随记录模型一起移动，不需要反转依赖。
- **留在 core 的项**：core 的契约引用它们，core 不能依赖 `otto-transcript`。

| 项 | 去向 | 原因 |
|---|---|---|
| `SessionError`、`OperationFactError` | 新模块 `otto_core::session_error` | `AgentError::Persist` 的 `source` 是 `SessionError`，`SessionError::Operation` 携带 `OperationFactError`。两者只依赖 `model::ValidationError`。`otto_transcript::operation` 从 core 导入 `OperationFactError`，不再导出 |
| `RemoteCompaction`（结构体和 `Debug`） | 新模块 `otto_core::remote_compaction` | `provider::Request` 和 `Response` 携带它。原 `session/remote_compaction.rs` 的校验、编码、解码、常量和 `PiError` 依赖留在 `otto_transcript::remote_compaction`，结构体从 core 导入 |
| `RecallRedaction` trait | 新模块 `otto_core::redaction` | 见下一条 |
| `Mailbox` 的 conformance 检查、`conformance::Failure` | `otto_core::conformance`（feature `conformance`） | `Mailbox` port 留在 core。`Failure` 是两个 crate 共用的错误类型 |
| `Session` 的 conformance 检查（含 `memory_references`） | `otto_transcript::conformance`（feature `conformance`，默认开启） | 检查使用 `OperationFact`、`CompactionDetails` 等 transcript 类型。失败返回 `otto_core::conformance::Failure`。`ensure` 和 `fail` 两个私有辅助函数在两个 crate 各有一份 |

- **`RecallRedaction` 没有随 `recall` 移动**：方案记录和任务说明预期它随 `recall` 移入 `otto-transcript`，这样 `otto-redact` 要依赖 `otto-transcript`。没有环（`otto-transcript` 不依赖 `otto-redact`），但 `otto-redact` 会升到层 2，`otto-agent` 及其上所有依赖 `otto-redact` 的 crate 的层号都要顺延，而 `otto-redact` 只为一个两方法的 trait 依赖整个记录模型。决定（与步骤 3a 的 `HolderControl` 相同的做法）：trait 留在 core，模块名 `otto_core::redaction`。`otto-redact` 为 `Redactor` 实现它，`otto-transcript` 的 `Session::citation_sources` 以 `&dyn RecallRedaction` 接收它，行为不变。结果是 `otto-redact` 不依赖 `otto-transcript`，`otto-transcript` 不依赖 `otto-redact`。步骤 2 记录中的路径 `otto_core::session::recall::RecallRedaction` 因此改为 `otto_core::redaction::RecallRedaction`。
- **`model/input_provenance_tests.rs` 移入 `otto-transcript`**：该测试验证 `project_input_provenance` 经过 Pi 条目往返后的结果，使用 `Header` 和 `context` 函数，所以移为 `otto_transcript::input_provenance_tests`。被测的 `project_input_provenance` 仍在 `otto_core::model`。
- **I/O 守卫随代码移动**：`crates/core/tests/io_boundary.rs` 原本扫描整个 core `src`，其中包含 `session`。移动后新增 `crates/transcript/tests/io_boundary.rs`（同一份扫描，`otto-core` 的两个预期测试文件换成 `tests.rs` 和 `codec/tests.rs`），否则这部分代码不再受 I/O 约束。
- **fixture 路径**：`codec/tests.rs` 的 `include_bytes!` 相对路径少一级（从 5 个 `..` 改为 4 个）。`testdata/session/pi-v3` 文件没有移动。
- **core 移除的外部依赖**：`regex`（只有 `session/context.rs` 使用）和 `sha2`（只有 `session/recall.rs` 使用）。`otto-transcript` 的外部依赖是 `async-trait`、`chrono`、`regex`、`serde`、`serde_json`、`sha2`、`thiserror`，版本取工作区依赖。
- **依赖边**：新增 `otto-transcript` -> `otto-core`。新增依赖 `otto-transcript` 的 crate：`otto-agent`、`otto-session`、`otto-tool`、`otto-delivery`、`otto-serve-protocol`、`otto-subagent`、`otto-application`、`otto-http-client`、`otto-http-server`、`otto-acp`、`otto-cli`。`otto-provider` 只在测试中使用 `MemorySession`，所以是 dev-dependency。`otto-redact` 没有新边。
- **层号重算**：`otto-transcript` 只依赖 `otto-core`，层号 1。其他 crate 的层号不变，因为每个依赖它的 crate 原本已高于层 1。新编号：1 为 `otto-deadline`、`otto-redact`、`otto-transcript`、`otto-turn-limits`、`otto-workspace`，其余与步骤 3a 相同。
- **未改动**：Pi v3 JSONL 格式、每条校验规则和错误字符串、持久化记录和 wire 输出。`codec` 测试和 `testdata/session/pi-v3` fixture 逐字节检查。`tool_definitions.jsonl` 的 md5 仍为 ed75c052d0fd529c1c2fab80b3639986。

### 步骤 4 记录

与方案不同或方案未写明的地方：

- **`events` 和 `transcript-view` 的模块路径**：两个模块各自成为 crate 根（`lib.rs`），所以原路径 `otto_serve_protocol::events::X` 对应 `otto_events::X`，`otto_serve_protocol::transcript::X` 对应 `otto_transcript_view::X`。`transcript` 的测试文件移为 `crates/transcript-view/src/tests.rs`。
- **依赖**：`otto-events` 依赖 `otto-agent`（`to_wire` 从 agent `Event` 转换）、`otto-core`、`otto-transcript`（`PlanStep`）、`serde`、`serde_json`。`otto-transcript-view` 只依赖 `otto-core`、`otto-events`、`serde`、`serde_json`，不依赖 `otto-agent` 和 `otto-transcript`，因为 reducer 不使用它们的类型。两个 crate 各有一份 `tests/io_boundary.rs`（原 otto-serve-protocol 的同一份扫描）。`otto-transcript-view` 的版本断言预期的离线测试文件是 `tests.rs`，`otto-events` 没有离线测试文件，所以不含该断言。
- **`format_args_compact` 留在 `transcript-view`**：`format_args_compact` 和 `format_args` 共用同一个私有函数 `format_json`（保持成员顺序和数字字面量的重新格式化），reducer 自己调用两者：`format_args` 渲染历史和事件中的工具参数，`format_args_compact` 生成 `phase` 文本里的参数预览。所以它是 reducer 的显示格式化辅助函数，没有单独成 crate。`otto-subagent` 只用它一次：`format::task_steps` 把子 agent 历史中每个工具调用的参数压成一行，作为 `agent_status` 的步骤列表。因此 `otto-subagent` 依赖 `otto-transcript-view` 只为这一个函数。是否值得把它移到更低的 crate 不在本步骤范围，作为后续检查项。
- **sse 的布局**：`otto-http-transport` 的 `sse` 模块改为目录，有两个子模块：`sse::parser`（原 `sse.rs`，`SseParser`、`SseEvent`，代码未改）和 `sse::frame`（原 otto-serve-protocol 的 `sse.rs`，`format_frame`、`parse_frames`、`Frame`、`ParsedFrames`）。没有合并成一个文件，因为两者读的是不同格式：`parser` 按 WHATWG 规则读任意服务端的流，`frame` 是 otto serve 自己写的固定格式，两者不共用类型或函数。`sse.rs` 只含两条 `pub mod`。`otto-mcp` 和 `otto-http-client` 的导入改为 `sse::parser::SseParser`，`otto-http-server` 导入 `sse::frame`。`Frame` 派生 `Serialize` 和 `Deserialize`，所以 `otto-http-transport` 新增外部依赖 `serde`，仍没有工作区依赖。
- **`McpServer` 的位置**：移入 `otto_mcp::wire_status`，该模块原来只含 `ServerStatus` 与 `McpServer` 之间的转换，现在把结构体定义放在同一文件，并由私有模块改为公开模块。新增依赖边 `otto-http-client` -> `otto-mcp` 和 `otto-http-server` -> `otto-mcp`（后者方案未写，但 `otto-http-server` 的 `mcp.rs` 同样使用该类型）。`otto-mcp` 层号 7，两个 crate 都是层 11，没有环。`otto-mcp` 删除对 `otto-serve-protocol` 的依赖。
- **新增依赖方**：`otto-events` 的依赖方为 `otto-session`、`otto-transcript-view`、`otto-http-server`、`otto-http-client`、`otto-acp`、`otto-cli`。`otto-transcript-view` 的依赖方为 `otto-acp`、`otto-cli`、`otto-subagent`。`otto-session` 的依赖从 `otto-serve-protocol` 改为 `otto-events`。
- **层号重算**：`otto-events` 依赖 `otto-agent`（层 2），层号 3。`otto-transcript-view` 依赖 `otto-events`，层号 4。otto-serve-protocol 原为层 3，已删除。其他 crate 的层号不变，因为每个依赖方原本已高于相应的层。新编号：0 为 `otto-core`、`otto-fs`、`otto-http-transport`、`otto-model-catalog`、`otto-process`、`otto-random`、`otto-storage`，1 为 `otto-deadline`、`otto-redact`、`otto-transcript`、`otto-turn-limits`、`otto-workspace`，2 为 `otto-agent`、`otto-config`、`otto-log`、`otto-sandbox`，3 为 `otto-config-store`、`otto-events`、`otto-herdr`、`otto-provider`、`otto-usage`，4 为 `otto-session`、`otto-transcript-view`，5 至 13 与步骤 3b 相同。
- **未改动**：事件 JSON、SSE 字节、`/v1/sessions/{id}/mcp` 的响应和持久化的事件日志。现有的 wire 测试、`otto-http-server` 和 `otto-http-client` 的测试以及 `otto-session` 的事件日志测试验证这一点。`tool_definitions.jsonl` 的 md5 仍为 ed75c052d0fd529c1c2fab80b3639986。

### 步骤 5 记录

与方案不同或方案未写明的地方：

- **模块路径**：原 `auth/mod.rs` 成为 crate 根（`lib.rs`），子模块 `claims`、`login`、`oauth`、`service`、`token` 保持名称。原路径 `otto_provider::auth::X` 对应 `otto_auth::X`，`otto_provider::auth::token::TokenSource` 对应 `otto_auth::token::TokenSource`。
- **对 otto-provider 的引用**：编译器确认 `auth` 不引用 otto-provider 的任何模块。`auth` 的工作区依赖为 `otto-http-transport`（`tls_provider`）、`otto-random` 和 `otto-redact`（`safetext`），dev-dependency 为 `otto-faults`。otto-provider 依赖 `otto-auth`：`chatgpt.rs` 用 `TokenSource` 和 `AuthError`，`catalog_cache.rs` 用 `write_secret_file`。
- **可见性变化**：`TokenSource::refresh_rejected` 由 `pub(crate)` 改为 `pub`，因为 `chatgpt.rs` 现在在另一个 crate。`TokenSource::with_endpoint` 和 `expiry` 原为 `pub(crate)`（后者 `cfg(test)`），ChatGPT 客户端测试需要它们，改为 `pub` 并以 `#[cfg(any(test, feature = "test-support"))]` 限定，新增 feature `test-support`，行为与 otto-provider 的同名 feature 相同。`TokenSource::new` 原先调用 `with_endpoint`，改为调用私有的 `from_endpoint`，使生产构建不依赖该 feature。`Service::with_flow` 原来由 otto-provider 的 `test-support` 开启，现在由 `otto-auth/test-support` 开启，otto-cli 和 otto-provider 的 dev-dependency 启用它。
- **依赖变化**：otto-cli 和 otto-mcp 不再依赖 otto-provider，改为依赖 `otto-auth`（两者只用 `auth`）。otto-application 增加 `otto-auth`，保留 otto-provider（客户端类型）。otto-tool 和 otto-subagent 只在测试中用 `otto_auth`，增加 dev-dependency，保留 otto-provider。otto-provider 删除 `nix` 和 `otto-random`（只有 `auth` 使用），这两项移入 `otto-auth`。`otto-auth` 另外声明 OAuth 使用的 `sha2`、`base64`、`chrono`、`reqwest`、`thiserror`、`tokio`、`tokio-util`、`serde` 和 `serde_json`。其中 `sha2`、`base64`、`chrono` 仍被 otto-provider 的其他模块使用，所以两个 crate 都声明。
- **层号**：`otto-auth` 依赖 `otto-redact`（层 1），层号 2。`otto-provider` 依赖 `otto-auth` 和 `otto-config`（层 2），层号仍为 3。其他 crate 的层号不变。新编号：2 为 `otto-agent`、`otto-auth`、`otto-config`、`otto-log`、`otto-sandbox`，其余与步骤 4 相同。
- **未改动**：凭据文件的字节布局和路径、回环端口、token 刷新、错误文本。`otto login` 的测试和 otto-provider 的 ChatGPT 测试验证这一点。`tool_definitions.jsonl` 的 md5 仍为 ed75c052d0fd529c1c2fab80b3639986。
- **`.gitleaksignore`**：auth 测试的 token 样例没有被 gitleaks 报告，没有新增条目。

### 步骤 6 记录

与方案不同或方案未写明的地方：

- **新增 `model-tools`**：方案把 `models` 放入 `session-tools`。`models` 读取各 provider 的原生模型目录，随 provider 目录 API 变化。`plan`、`goal`、`session_info`、`session_directory` 读写会话记录，随会话记录模型变化。两者变化原因不同，所以 `models` 单独成 crate `otto-model-tools`，依赖 `otto-tool` 和 `otto-provider`。
- **注册表不依赖具体工具**：测量确认 `registry` 不引用任何具体工具，应用在 `runtime/builder/runner_assembly.rs` 构造 `Registry::new(tools)`。`registry.rs:457` 和 `lib.rs` 的 `SCOPED_WRITE_TOOLS` 只以字符串 `"bash"` 比较工具名，不是代码依赖，保持不变。
- **端口调用了实现，用 trait 反转**：`otto-tool` 的 `approval::Control` 有字段 `legacy: Option<Arc<bash::BashApprovals>>`，`approval_revoke` 在审批服务找不到请求时调用 `BashApprovals::revoke`。拆分后 `otto-tool` 不能引用 `otto-shell-tool`。决定：在 `otto_tool::approval` 定义 trait `RevocableApprovals { fn revoke(&self, session_id: &str, id: &str) -> Result<(), &'static str> }`，`Control.legacy` 改为 `Option<Arc<dyn RevocableApprovals>>`，`otto-shell-tool` 为 `BashApprovals` 实现它，`runner_assembly.rs` 在构造 `Control` 时转换。签名、错误文本和工具定义不变。这与步骤 2 的 `RecallRedaction`、步骤 3a 的 `HolderControl` 是同一种依赖反转：低层 crate 定义 trait，高层 crate 实现。
- **`approval` 留在 `otto-tool`**：`approval.rs` 是 `request_approval`、`approval_pending`、`approval_revoke` 三个工具，依赖 `otto-approval` 和 `otto-session`（`TurnOrigin`），不依赖任何实现 crate（加上 trait 之后）。按方案归入端口。
- **模块路径**：`web` 的 `mod.rs` 成为 `otto-web-tools` 的 `lib.rs`，`models.rs` 成为 `otto-model-tools` 的 `lib.rs`，原路径 `otto_tool::web::X` 对应 `otto_web_tools::X`，`otto_tool::models::X` 对应 `otto_model_tools::X`。其余保持模块名：`otto_file_tools::{read, write, edit}`、`otto_shell_tool::bash`、`otto_session_tools::{plan, goal, session_info, session_directory}`。`bash_output` 是 `otto-shell-tool` 的私有模块。
- **`otto-tool` 公开项**：`result` 中原为 `pub(crate)` 的 `RETRIEVAL_BYTES`、`valid_utf8_prefix`、`CappedByteCollector::new`、`write`、`write_atomic`、`RedactingCollector::with_collector`、`write`、`into_collector` 改为 `pub`，因为 `otto-file-tools` 和 `otto-shell-tool` 现在在另一个 crate 使用它们。`testutil` 保留在 `otto-tool`，实现 crate 的测试通过 `otto-tool/test-support` 使用。`BashTool::new` 的 `test-support` feature 随 `bash` 移入 `otto-shell-tool`，`otto-application` 的 `test-support` 和 `otto-subagent` 的 dev-dependency 启用它。
- **`otto-tool` 测试**：`project_guard` 的一个测试原来用 `session_info::SessionInfo` 作为只读工具，改为测试内的本地只读工具，行为断言不变。
- **依赖变化**：`otto-tool` 删除 `otto-fs`、`otto-random`、`otto-transcript`、`otto-http-transport`、`otto-provider`，外部依赖 `base64`、`encoding_rs`、`hex`、`htmd`、`nix`、`regex`、`reqwest`、`sha2`、`url`、`thiserror`，dev-dependency `otto-auth`、`otto-faults`、`libc`。`otto-tool` 没有 tree-sitter 依赖（bash 不使用 tree-sitter），所以没有可移动的 tree-sitter 依赖。`otto-mcp`、`otto-delivery` 只依赖 `otto-tool`。`otto-extension` 依赖 `otto-tool` 和 `otto-file-tools`（`skill` 工具使用 `MAX_READ_FILE_BYTES`）。`otto-subagent` 依赖 `otto-tool` 和 `otto-session-tools`（`session_info` 和 scratch 目录），`otto-file-tools` 与 `otto-shell-tool` 只在测试中使用。`otto-application` 依赖全部五个新 crate。`otto-cli` 依赖 `otto-shell-tool`（`parse_approval_request`），`otto-web-tools` 只在测试中使用。`otto-http-server` 只在测试中使用 `otto-shell-tool` 和 `otto-session-tools`。
- **层号**：`otto-tool` 仍为 6。五个新 crate 都只依赖 `otto-tool` 和更低的 crate，层号 7。`otto-extension` 依赖 `otto-file-tools`（层 7），仍为 8。其他 crate 的层号不变。新编号：7 为 `otto-delivery`、`otto-file-tools`、`otto-mcp`、`otto-model-tools`、`otto-session-tools`、`otto-shell-tool`、`otto-web-tools`，其余与步骤 5 相同。
- **源码扫描测试**：`tool_argument_contract.rs` 和 `retry_safety.rs` 的扫描目录由 `../tool/src` 改为 `../tool/src` 加五个新 crate 的 `src`。`tool_argument_contract` 只扫描目录下的顶层 `.rs` 文件，所以 `otto-web-tools/src` 的顶层文件现在被扫描，而原来的 `tool/src/web/` 没有。扫描没有报告问题。`.gitleaksignore` 中所有涉及移动文件的条目都带 commit hash，没有修改。
- **未改动**：工具名、描述、输入 schema 和行为。`tool_definitions.jsonl` 的 md5 仍为 ed75c052d0fd529c1c2fab80b3639986，`definition_parity` 和 `tool_argument_contract` 通过。
- **commit 数量**：五个新 crate 共享 `Cargo.toml` 成员、`RevocableApprovals` 的改动和扫描测试的路径，分开提交会产生不能构建的中间状态，所以拆分是一个 commit，文档是第二个 commit。

### 步骤 7 记录

与方案不同或方案未写明的地方：

- **`plugin` 对 `memory` 的依赖只在测试中**：测量确认 `plugin` 的生产代码只使用 `skill`（`runtime.rs` 的 `Catalog` 和 `Catalog::extend_plugin`），对 `memory` 的唯一引用是测试 `hooks/memory_source_tests.rs` 构造 `memory::client::Client`。所以 `otto-plugin` 只把 `otto-memory` 列为 dev-dependency，生产依赖是 `otto-skill`、`otto-mcp`、`otto-tool` 和更低的 crate。`skill` 与 `memory` 互不依赖，也都不依赖 `plugin`。
- **模块路径**：三个模块的根文件成为各 crate 的 `lib.rs`，子模块文件上移一层。工具文件成为各自的 `tool` 子模块：`tool/skill.rs` 成为 `otto_skill::tool`，`tool/memory_service.rs` 成为 `otto_memory::tool`。原路径 `otto_extension::skill::X`、`otto_extension::memory::X`、`otto_extension::plugin::X`、`otto_extension::plugin_package::Fixture`、`otto_extension::tool::skill::X`、`otto_extension::tool::memory_service::X` 对应 `otto_skill::X`、`otto_memory::X`、`otto_plugin::X`、`otto_plugin::plugin_package::Fixture`、`otto_skill::tool::X`、`otto_memory::tool::X`。`plugin_package` 保持 `test-support` feature 门控，`otto-application` 的 `test-support` 和 `otto-cli` 的 dev-dependency 改为启用 `otto-plugin/test-support`。
- **可见性**：`otto_skill::Catalog::extend_plugin` 原为 `pub(crate)`，现在 `otto-plugin` 在另一个 crate 调用它，改为 `pub`。没有其他可见性变化。
- **依赖拆分**：`otto-skill` 生产依赖 `otto-core`、`otto-file-tools`、`otto-fs`、`otto-tool`、`otto-workspace`、`async-trait`、`nix`、`serde`、`serde_json`、`tokio-util`，`regex`、`tempfile` 只在测试中使用。`otto-memory` 生产依赖 `otto-core`、`otto-redact`、`otto-tool`、`otto-workspace`、`async-trait`、`regex`、`serde`、`serde_json`、`sha2`、`tokio`、`tokio-util`，`hex`、`tempfile` 只在测试中使用。`otto-plugin` 保留 `jsonschema`、`reqwest`、`url`、`nix`、`hex`、`sha2`、`tempfile`、`otto-mcp`、`otto-agent`、`otto-config`、`otto-config-store`、`otto-log`、`otto-sandbox`、`otto-session`、`otto-redact`。`otto-file-tools` 只被 `otto-skill` 使用，`otto-mcp` 只被 `otto-plugin` 使用。每个依赖都用编译器逐个验证：删除后库不能编译的才保留，只在测试中用到的移入 dev-dependencies。
- **层号**：`otto-memory` 为 7（只依赖 `otto-tool` 和更低的 crate）。`otto-skill` 依赖 `otto-file-tools`（7），为 8。`otto-plugin` 依赖 `otto-skill`（8）和 `otto-mcp`（7），为 9。`otto-subagent` 依赖 `otto-plugin`，为 10，之上的 crate 各加 1：`otto-application` 11，`otto-http-client` 和 `otto-http-server` 12，`otto-acp` 13，`otto-cli` 14。其他 crate 的层号不变。
- **源码扫描测试**：`retry_safety.rs` 的扫描目录由 `../extension/src` 改为 `../skill/src`、`../memory/src`、`../plugin/src`。`tool_argument_contract.rs` 原来扫描 `../extension/src/tool` 目录，现在 `tool` 文件是 crate 的一个文件，所以把 `../skill/src/tool.rs` 和 `../memory/src/tool.rs` 加入 `FEATURE_TOOLS`，不扫描整个 `src`。`storage_boundary.rs` 的 `domain_dir` 对 `memory` 和 `skill` 返回各自 crate 的 `src`，原来只扫描 `extension/src/memory` 和 `extension/src/skill` 子目录，现在也包含 `tool.rs`。`otto_extension::memory::Service` 这个禁用 token 改为 `otto_memory::Service`。扫描没有报告问题。`.gitleaksignore` 没有涉及 `crates/extension` 的条目，没有修改。
- **未改动**：工具名、描述、输入 schema 和行为，plugin 状态文件、skill 文件格式和 memory wire 格式。`tool_definitions.jsonl` 的 md5 仍为 ed75c052d0fd529c1c2fab80b3639986，`definition_parity` 和 `tool_argument_contract` 通过。迁移前后 `otto-extension` 与三个新 crate 的单元测试都是 120 个（skill 51、memory 27、plugin 42）。
- **commit 数量**：三个新 crate 共享 `Cargo.toml` 成员、调用方的 import 和扫描测试的路径，分开提交会产生不能构建的中间状态，所以拆分是一个 commit，文档是第二个 commit。

### 步骤 8 记录

与方案不同或方案未写明的地方：

- **`schedule` 不依赖 `delivery`**：方案写 `schedule` 依赖 `delivery`。测量确认 `schedule/` 没有 `crate::` 引用 `delivery` 的任何项，`delivery` 也只在 `lib.rs` 用一行 `pub mod schedule;` 声明它。所以 `otto-schedule` 不依赖 `otto-delivery`，两个 crate 互不依赖。
- **模块路径**：`schedule/mod.rs` 成为 `otto-schedule` 的 `lib.rs`，子模块 `remind`、`sqlite`、`store`、`time`、`tools`、`worker` 保持名称。原路径 `otto_delivery::schedule::X` 对应 `otto_schedule::X`，`otto_delivery::schedule::worker::Worker` 对应 `otto_schedule::worker::Worker`。crate 内部的 `crate::schedule::X` 改为 `crate::X`。
- **依赖**：`otto-schedule` 依赖 `otto-approval`、`otto-core`、`otto-fs`、`otto-log`、`otto-session`、`otto-storage`、`otto-tool`、`otto-transcript`，外部依赖 `async-trait`、`chrono`、`serde`、`serde_json`、`tokio`、`tokio-util`，dev-dependency `otto-faults`、`libc`、`tempfile`。`otto-faults` 只在 `remind` 的测试中使用，没有可选的生产依赖，`faults_boundary.rs` 不需要改。`otto-delivery` 删除 `otto-approval`、`otto-fs`、`otto-log`、`otto-session`、`otto-transcript`、`chrono`，dev-dependency 删除 `otto-faults`、`libc`，剩余依赖为 `otto-core`、`otto-process`、`otto-sandbox`、`otto-storage`、`otto-tool`、`otto-workspace`。
- **依赖方**：`otto-acp`、`otto-http-client`、`otto-http-server` 只使用 `schedule`，由 `otto-delivery` 改为 `otto-schedule`。`otto-application` 和 `otto-cli` 同时使用两者，保留 `otto-delivery` 并增加 `otto-schedule`。新增边 13 条（`otto-schedule` 的 8 条依赖，5 个依赖方各 1 条）。删除边 8 条（acp、http-client、http-server 对 `otto-delivery` 各 1 条，`otto-delivery` 对 `otto-approval`、`otto-fs`、`otto-log`、`otto-session`、`otto-transcript` 各 1 条）。
- **`test-support`**：`Reminders::schedule` 的 `test-support` feature 随 `remind` 移入 `otto-schedule`，`otto-delivery` 保留收据存储的 `test-support`。`otto-application` 的 `test-support` 同时启用两者。
- **源码扫描测试**：`tool_argument_contract.rs` 的 `FEATURE_TOOLS` 和 `storage_boundary.rs` 的 `schedule` 域目录指向 `../schedule/src`，`retry_safety.rs` 的扫描目录增加 `../schedule/src`。`storage_boundary.rs` 的 `is_domain_mod` 把 `otto-schedule/src/lib.rs` 视为域的根文件（原来是 `schedule/mod.rs`，按文件名匹配），否则 `lib.rs` 中的 `pub use crate::sqlite::SqliteScheduleStore as Store` 被判为具体存储导入。`.gitleaksignore` 没有涉及移动文件的无 commit hash 条目。
- **层号**：`otto-schedule` 依赖 `otto-tool`（层 6）和 `otto-approval`（层 5），层号 7。`otto-delivery` 依赖 `otto-tool`，仍为 7。其他 crate 的层号不变。新编号：7 增加 `otto-schedule`，其余与步骤 6 相同。
- **未改动**：工具名、描述、输入 schema、SQLite schema、持久化的定时数据和故障注入点名称。`tool_definitions.jsonl` 的 md5 仍为 ed75c052d0fd529c1c2fab80b3639986，`definition_parity` 和 `tool_argument_contract` 通过。

### 步骤 9 记录

与方案不同或方案未写明的地方：

- **测量结果**：`runtime/` 的生产代码没有引用 `app/`，两者之间只有测试互相引用，与方案一致。唯一例外是 `runtime/retry_safety.rs`，见下一条。
- **`retry_safety` 移入 `otto-controller`**：它的 `BASE_SAFETY` 表引用 `otto_tool::APPROVAL_QUEUE_RETRY`，而 `otto_tool.rs` 按方案移入 controller。留在 assembly 会形成 assembly 依赖 controller 的环。`replacement.rs` 和 `otto-cli` 改为调用 `otto_controller::retry_safety::is_replayable`。assembly 中 `builder/tests/tool_sets.rs` 的一个测试原来断言 `ls`、`find`、`grep` 不可重放，该断言移到 controller 的 `retry_safety` 测试，原测试改名为 `retired_file_tools_are_not_dispatched_through_bash`。
- **模块路径**：`runtime/mod.rs` 成为 `otto_assembly` 的 `lib.rs`，`app/mod.rs` 成为 `otto_controller` 的 `lib.rs`，子模块名不变。`runtime/otto_tool.rs` 成为 `otto_controller::otto_tool`。`otto-tui` 的 `cli/mod.rs` 把 `otto_controller` 重新导出为 `controller`。
- **`VERSION` 和 `build.rs`**：留在 `otto-assembly`，因为 `build.rs` 读取的 `OTTO_BUILD_METADATA` 只在 assembly 的 `VERSION` 中使用，`otto-cli`、ACP 和 HTTP 前端改为引用 `otto_assembly::VERSION`。`otto --version` 的格式 `otto X.Y.Z+<12 位提交>[.dirty]` 不变。
- **fixtures 和 faults 的划分**：`faults/`（`mcp.rs`、`sandbox.rs`）和 `fixtures.rs` 的其余部分留在 assembly。需要 `Controller` 的 `controller`、`controller_with_memory_service` 和 `runtime_session` 移到 `otto_controller::fixtures`。feature 名 `test-support` 和 `fault-injection` 不变。`otto-controller` 只有 `test-support`，它启用 `otto-assembly/test-support`。
- **测试划分**：使用 assembly API 的集成测试留在 `crates/assembly/tests/`（`claude_cache_usage`、`context_not_in_request`、`fault_*`、`herdr_report`、`mcp_stdio`、`memory_record_references`、`memory_retraction_notices`、`memory_summary_invalidation`、`session_conformance`、`smart_approval`、`sqlite_storage`）。同时使用两个 crate 的测试和扫描两个 crate 源码的测试移到 `crates/controller/tests/`（`definition_parity`、`memory_plugin_source`、`memory_service_conformance`、`faults_boundary`、`mailbox_boundary`、`storage_boundary`、`tool_argument_contract`）。`memory_service_conformance` 移到 controller，因为它的 `injected_service.rs` 使用 controller 的 fixtures。`tool_definitions.jsonl` 新路径为 `crates/controller/tests/testdata/tool_definitions.jsonl`，md5 仍为 ed75c052d0fd529c1c2fab80b3639986。
- **源码扫描测试的改动**：`faults_boundary` 的 `TEST_ONLY` 改为按 crate 列出（`otto-assembly`：`faults`、`fixtures`，`otto-controller`：`fixtures`），`UPWARD` 加入 assembly 的模块名，扫描根目录改为 `../assembly/src/faults`。`storage_boundary` 扫描两个 crate 的 `src`，分层检查改为拒绝 `otto_assembly::` 和 `otto_controller::`。`mailbox_boundary` 扫描两个 crate，允许 assembly 中除 `faults` 和 `fixtures` 之外的文件，并删除已不存在的 subagent 允许项。`tool_argument_contract` 的文件列表改为 `src/otto_tool.rs` 和 `../assembly/src/task_control/tools.rs`。
- **可见性变化**：controller 现在在另一个 crate 中调用的 assembly 项，约 60 个由 `pub(crate)` 或私有改为 `pub`，包括 `Builder`、`Runner`、`SharedSession` 的方法和字段，`task_control` 的类型和方法，`task_control::tools` 模块，`MemoryWiring::user_scope_override`。`Run::requeue` 改为 `#[cfg(any(test, feature = "test-support"))] pub fn`。`management_dispatch.rs` 中的 `pub(in crate::app)` 改为 `pub(crate)`。
- **依赖变化**：`otto-herdr` 和 `url` 在 assembly 中只被测试使用，移到 dev-dependencies。`otto-compaction` 从 assembly 的依赖中删除。`otto-http-client` 只依赖 `otto-controller`，不再依赖 assembly，并删除了没有被使用的 dev-dependency。`otto-cli` 只有对 `otto-assembly` 的 dev-dependency。`otto-http-server`、`otto-acp`、`otto-tui` 同时依赖两个 crate。
- **层号**：重新按最长依赖路径计算，`otto-assembly` 为 13，`otto-controller` 为 14，`otto-http-client` 和 `otto-http-server` 为 15，`otto-acp` 和 `otto-tui` 为 16，`otto-cli` 为 17。其他 crate 的层号不变。
- **测试数**：`otto-application`（`--all-features`）拆分前 475 个测试通过，1 个忽略，另有 `mcp_stdio` 自定义 harness 的 8 项。拆分后 `otto-assembly` 297 个通过、1 个忽略，`otto-controller` 178 个通过，合计 475，`mcp_stdio` 仍为 8 项。
- **文档中的两处过时表述**：`app/mod.rs` 第 3 行的"a later TUI"已按 `otto-tui` 已存在的事实改写。`docs/code-organization.md` 中"http-server 只依赖 otto-application 和 otto-core"改为按 `cargo metadata` 生成的依赖表。
- **`.gitleaksignore`**：其中两条 `crates/application/src/memory/service/...` 没有 commit hash，指向的文件在步骤之前已删除，没有被移动，所以没有改动。
- **脚本和 Makefile**：`scripts/check-changed.mjs` 的 `LIB_CRATES` 加入 `assembly`、`controller`，`FIXTURES` 匹配两个 crate 的 `src/fixtures`。`scripts/release.mjs` 的锁文件列表、`crates/cli/tests/version.rs` 和 `Makefile` 的 `sandbox-acceptance` 目标改为新包名。
- **clippy 基线**：6 个警告点不变，没有新增。
- **未改动**：session、事件和 wire 格式，工具定义，`otto --version` 的输出格式。
- **commit**：09c915a0（拆分和两个 crate 的 README、AGENTS），文档 commit 紧随其后。

### 步骤 10 记录

与方案不同或方案未写明的地方：

- **测量结果与方案一致**：`terminal/` 内所有 `crate::` 引用都是 `crate::terminal::...`，没有指向 otto-cli 其他模块的边，没有 `#[path]` 指向 `terminal/` 之外，没有 `include_str!`、`include_bytes!`，也没有 insta 快照。`env!("CARGO_MANIFEST_DIR")` 只出现在 `image_input/tests.rs`，用于在 crate 目录下建临时目录，随代码移动后仍然有效。`super::super` 路径都在 `terminal/tui/` 内部。otto-tui 不依赖 otto-cli，没有出现环。
- **模块路径**：`terminal.rs` 成为 `otto-tui` 的 `lib.rs`，子模块保持 `tui`、`cli`、`osc7501`、`osc7577`、`program_resume`。原路径 `otto_cli::terminal::X` 对应 `otto_tui::X`。方案允许在 `otto_tui::cli` 读起来不通顺时改名为 `repl`。先改过一次，结果是 `repl::repl` 触发 clippy 的 `module_inception` 警告，基线之外多一个警告点，所以改回 `cli`。模块名没有改动。
- **没有加宽可见性**：otto-cli 调用的项（`tui::run_with_observer_bindings`、`tui::attach::{Start, run_with_observer_bindings}`、`tui::reset_terminal_input_modes_after_panic`、`cli::login::{SharedWriter, browser_opener, run_auth_command}`、`cli::repl::{Repl, ...}`、`osc7577::*`、`program_resume::*`）在拆分前已经是 `pub`，因为原来的 `terminal` 就是 `pub mod`。没有 `pub(crate)` 改为 `pub`。没有跨 crate 的测试辅助，所以没有建 `test-support` feature。
- **依赖变化**：`otto-tui` 依赖 `otto-application`、`otto-http-client`、`otto-core`、`otto-transcript`、`otto-agent`、`otto-events`、`otto-transcript-view`、`otto-config`、`otto-config-store`、`otto-session`、`otto-sandbox`、`otto-subagent`、`otto-approval`、`otto-auth`、`otto-mcp`、`otto-schedule`、`otto-shell-tool`、`otto-fs`、`otto-log`，外部依赖 `ratatui`、`crossterm`、`unicode-width`、`pulldown-cmark`、`image`、`objc2-app-kit`、`objc2-foundation`（macOS）、`async-trait`、`base64`、`chrono`、`hex`、`libc`、`serde`、`serde_json`、`sha2`、`tempfile`、`tokio`、`tokio-util`。这些外部 crate 原先不是 workspace 依赖，现在仍直接写在 `otto-tui` 的 manifest 中。dev-dependency 为 `otto-auth`（`test-support`）、`otto-application`（`fault-injection`、`test-support`）、`otto-skill`、`otto-redact`、`otto-usage`、`axum`、`tokio`（`test-util`）、`toml`。每个依赖都用逐个删除后重新编译的方式确认 lib 是否需要，只在测试中使用的依赖（`otto-usage`、`otto-redact`、`toml`、`otto-extension`）放进 dev-dependencies。
- **otto-cli 保留和删除的依赖**：otto-cli 删除 `otto-agent`、`otto-events`、`otto-transcript-view`、`otto-shell-tool`、`otto-http-client`、`ratatui`、`crossterm`、`pulldown-cmark`、`image`、`objc2-app-kit`、`objc2-foundation`、`hex`，dev-dependency 删除 `axum`、`tower`。`base64` 和 `unicode-width` 只在测试中使用，移到 dev-dependencies，`nix` 同样只在测试中使用，只留 dev-dependencies 中的一项。`sha2` 只被 `terminal/` 使用，随代码移走。原先就没有代码使用的 `regex` 和 dev-dependency `otto-faults` 一并删除。新增 `otto-tui`。
- **测试**：`tests/tui_boundary.rs` 扫描 `terminal/tui` 的源码，随源码移到 `crates/tui/tests/`，路径常量改为 `src/tui`。驱动 `otto` 二进制的 `tui_pty`、`tui_attach_pty`、`tui_observer_pty`、`tui_queued_input_pty`、`tui_tool_rows` 和 `program_resume_pty` 留在 otto-cli，其中 `program_resume_pty` 的 `use` 改为 `otto_tui::osc7577`。`terminal/` 下的单元测试随代码移动，测试名前缀由 `terminal::` 变为 `tui::`、`cli::`、`osc7501::`、`osc7577::`、`program_resume::`。测试总数拆分前后相同：otto-cli 拆分前 1,052 个（lib 874、`tui_boundary` 4、其余集成测试 174），拆分后 otto-cli 334 个（lib 160）加 otto-tui 718 个（lib 714、`tui_boundary` 4）。没有 `.snap.new` 文件。
- **层号**：`otto-tui` 依赖 `otto-http-client`（层 11），层号 13（`otto-http-client` 为 12），与 `otto-acp` 同层。`otto-cli` 依赖 `otto-tui` 和 `otto-acp`，仍为 14。其他 crate 的层号不变。新编号：13 为 `otto-acp`、`otto-tui`，其余与步骤 7 和步骤 8 之后相同。
- **脚本**：`scripts/check-changed.mjs` 的 `LIB_CRATES` 加入 `tui`，`otto-tui` 的模块路径映射为 `--lib -- <模块>::` 过滤，`check-changed.test.mjs` 中原来针对 `crates/cli/src/terminal/` 的用例改为 `crates/tui/src/`。`scripts/release.mjs` 和 `crates/cli/tests/version.rs` 的 `Cargo.lock` 清单加入 `otto-tui`。`code-limits`、`retry_safety`、`storage_boundary`、`faults_boundary` 和 `.gitleaksignore` 不引用 `terminal/` 下的文件，没有改动。
- **clippy 基线**：`session_details_tests.rs:128` 的警告随文件移到 `crates/tui/src/tui/features/session_details_tests.rs:128`，其余 5 个警告点不变，没有新增。
- **未改动**：TUI 渲染、按键、REPL 命令、终端转义序列输出和 attach 协议。`tool_definitions.jsonl` 的 md5 仍为 ed75c052d0fd529c1c2fab80b3639986。

### 步骤 11 记录

调查基于 `main` 167cc7c2，只读源码，没有改代码。两项结论如下，第二项的后续改动需要批准后执行。

#### 调查 A：otto-http-server 没有重复实现 `Controller` 的 turn 生命周期

| 职责 | 归属 | 位置 |
|---|---|---|
| 执行 turn（agent 运行、审批重试、后续步骤、预算、wake 运行） | `Controller` | `turn_runner.rs:267-271` 调用 `ctrl.run_with_channel`，实现在 `application/src/app/approval.rs:123` |
| wake 准入（mailbox 非空、预算、预留） | `Controller` | `turn_runner.rs:90` 调用 `prepare_wake`（`app/steering.rs:313`） |
| steering、中断、撤回、控制消息 | `Controller` | `http-server/src/task_control.rs`，每个路由调用一次 `ctrl.*` |
| 排队 prompt 的持久化 | `Controller` 的 `TurnQueue` | `app/turn_queue.rs` |
| HTTP 准入（409 `turn_active`、`queue_full`、`input_id` 去重）和内存中的 `Turn` 队列 | http-server | `turn_runner.rs:453-640`，`session_activity.rs` |
| wake 循环（何时尝试 wake） | http-server | `turn_runner.rs:19-151` |
| 重启后恢复排队的 turn | http-server | `turn_runner.rs:157-234` |
| 等待审批决定（`decide` 回调，600 s 超时） | http-server | `turn_runner.rs:314-418` |
| turn 事件存储、SSE 和事件日志 | http-server | `turn.rs`、`turn/`、`session_stream*` |

serve 为每个会话建一个 `Controller`（`http-server/src/lib.rs:160` 的 `OpenSession.ctrl`）。`turn_runner.rs` 是 `Controller` 外面的 HTTP 层，执行和准入规则都在 `Controller` 里。

重复存在于前端之间，不在 server 与 `Controller` 之间。otto-http-server 和 otto-acp 各自实现了队列（上限都是 16）、`input_id` 去重、wake 循环和重启恢复，TUI 也有自己的恢复顺序。规则不完全相同：

| 规则 | http-server | otto-acp |
|---|---|---|
| 取消排队的工作 | 按 turn id 取消一个 | 清空整个队列 |
| wake 失败 | 记录日志，不等待 | 等待 5 s 后重试 |
| wake turn 中的审批 | 交给 HTTP 客户端 | 一律拒绝（`acp/src/local_session.rs:36`） |
| 审批超时 | 600 s 后拒绝 | 无 |

完全相同的代码只有共享审批检查：`turn_runner.rs:322-346` 和 `acp/src/prompt_turns.rs:386-406`，约 25 行。

把队列、wake 循环和恢复移进 `Controller` 有两个前提。第一，`Controller` 的 `Activity` 只有 Idle、WakeReserved、Active（`app/lifecycle.rs:5-9`），审批等待期间会释放准入，前端则在整个 turn 期间保持忙碌，所以需要新增一个整 turn 状态。第二，上表每一行都要选定一种策略，至少一个前端的行为会改变。

结论：不执行“server 改用 `Controller`”，otto-http-server 判为内聚。可选的小改动是给 `Controller` 加一个共享审批检查方法，供上面两处调用。该改动已于 2026-12-13 完成，方法为 `Controller::resolve_shared_approval`，提交为 0c648f17。统一 serve 与 ACP 的队列、wake 循环和恢复需要单独的设计。两处文档已过时：`application/src/app/mod.rs:3` 写着 “a later TUI”，`docs/code-organization.md` 写着 http-server 只依赖 otto-application 和 otto-core。

#### 调查 B：compaction 可以拆出，但循环不能只依赖一个小 trait

循环调用 compaction 的入口有三处：`provider_step.rs:170`（阈值或空闲时主动压缩）、`provider_step.rs:229`（上下文溢出）和公开的 `Agent::compact_with_control`（`compaction.rs:69`，手动压缩，由 `application/src/runtime/builder/runner.rs:208` 调用）。面向循环的 trait 只需要一个 `compact` 方法。

实现一侧约 948 行是 `impl Agent` 方法（`compaction.rs:54-469`、`compaction/summary_requests.rs`、`compaction/remote.rs`、`compaction/memory_references.rs:52-90`），它们使用：

- `Agent` 的字段：`provider`、`tools`、`session`、`options`、`redactor`。
- hook：`start_hooks`、`hook`（写入私有的 `hook_turn_id`）以及错误、警告、通知三种 hook 输出。
- turn 预算：`begin_budget`、`charge_budget`、`admit_shared`、`report_budget`。自动压缩计入当前 turn 的预算。
- provider 调用记录：`emit_provider_api_call` 和 `append_provider_call`，与普通模型调用写同一种 `otto.provider_call` 记录。

所以把实现移到不依赖 otto-agent 的 crate，需要一个反方向的 `CompactionHost`，约 10 个方法，由 `Agent` 自己实现。还要先把 `context_estimate`（151 行，循环和 compaction 都用）、`memory_retraction` 的 4 个项、`hooks::Response`/`Decision` 和 `Compaction*` 事件类型移到 otto-agent 下层。turn 预算、hook turn id 和 provider 调用记录无论如何都留在 agent 里。

其余约 1,954 行是不访问 `Agent` 的自由函数：`compaction_select`（457）、`summary`（348）、`summary_details`（529）、`summary_validate`（285）、`compaction/citations.rs`（105）、`compaction/memory_references.rs:1-47` 和 `compaction.rs:471-589`。

其他 crate 的生产代码不直接调用 compaction 内部，只有 `compact_with_control` 一个入口。otto-subagent 只用 `CompactionSettings`。

结论：不做 `Compactor` + `CompactionHost` 的完整依赖倒置，因为 host 由 `Agent` 实现，与 turn 绑定的状态留在 agent，循环并不因此只依赖 trait。建议的替代方案是新建 `compaction` crate，只放上面约 1,954 行自由函数（选择、摘要请求构造、摘要校验、checkpoint 块格式、引用），编排部分约 950 行（`compact_locked`、`compact_remote`、`execute_summary_request`、`prepare_summary_requests`、`compaction_retractions`）留在 otto-agent，otto-agent 依赖 otto-compaction。`summary.rs` 和 `compaction.rs:515`、`:536` 改为接收一个小的设置结构体，不再接收 `Options`。`context_estimate` 放进 otto-compaction 或单独成 crate，待定。此方案无行为变化，待批准后执行。

#### 执行：部分拆分（2026-12-13）

2026-12-13 所有者批准了部分拆分，并确定 `context_estimate` 单独成 crate `context-estimate`，不放进 `compaction`。原因是循环（`provider_step`、`provider_request`、`provider_hooks`、`context_report`、`context_exclusion`）和 compaction 函数都使用它，放进 `compaction` 会让循环为了估算 token 而依赖整个 compaction crate。

- **新 crate**：`otto-context-estimate`（layer 2）由 `context_estimate.rs` 构成，依赖 `otto-core` 和 `otto-transcript`。`otto-compaction`（layer 3）依赖 `otto-context-estimate`、`otto-core`、`otto-redact`、`otto-transcript`。`otto-agent` 依赖两者，不被两者依赖。
- **`otto-compaction` 的模块**：`compaction_select`、`summary`、`summary_details`、`summary_validate`、`citations`、`memory_references`（只含 `summarized_memory_references`）、`response`（`validate_provider_response_message`、`validate_raw_summary_response_bound`）、`budget`（`compaction_retained_budget`、`estimate_compacted_context`、`saturating_token_add`）。
- **`AgentError` 的位置**：`AgentError` 已在 `otto-core`（`otto_core::agent_error`），不需要移动。`compaction.rs` 中的 `stopped` 调用 `super::stopped_provider_error`，它属于编排部分，不在被移动的范围内，留在 `otto-agent`。
- **设置结构体**：`summary.rs` 和 `compaction.rs` 中的两个函数读取 `Options` 的 `model`、`system_prompt`、`thinking`、`cache_key`、`request_sizer` 以及 `compaction.hard_input_window`、`compaction.reserve_tokens`。新增 `otto_compaction::budget::CompactionRequestSettings<'a>`，借用这些字段，由 `Options::compaction_request_settings` 构造。`build_summary_request`、`build_cited_summary_request`、`compaction_retained_budget`、`estimate_compacted_context` 的第一个参数由 `&Options` 改为它。
- **移动的类型**：没有。`CompactionSettings`、`CompactionPlan`、`CompactionReason`、`CompactionResult` 不被移动的函数使用，仍在 `otto-agent` 的 `events.rs`，所以 `otto-events`、`otto-usage`、`otto-application`、`otto-subagent`、`otto-cli` 的路径不变。
- **可见性变化**：`build_cited_summary_request`、`validate_provider_response_message`、`citations` 的 `split`、`previous_claims`、`allowed_for`、`summarized_memory_references`，以及 `context_estimate` 中原为 `pub(crate)` 或 `pub(super)` 的 `estimate_string`、`estimate_bytes`、`estimate_tool_definition`、`estimate_unanchored_request` 改为 `pub`。
- **改写的使用者**：`otto-agent` 内部的 `super::summary_details` 等路径改为 `otto_compaction::...`，`context_estimate::` 改为 `otto_context_estimate::`。`otto-http-server` 的 `session_activity_cases.rs` 和 `otto-application` 的 `context_report.rs` 测试改用 `otto_compaction::{summary_validate, summary_details}`，两者增加 dev-dependency `otto-compaction`。
- **留在 `otto-agent` 的部分**：`compaction.rs`（506 行，含 `compact`、`compact_with_control`、`compact_locked`、`SummaryControl`）、`compaction/summary_requests.rs`（300）、`compaction/remote.rs`（193）、新文件 `compaction/retractions.rs`（47，原 `memory_references.rs` 的 `compaction_retractions`）。
- **测试**：`compaction/tests.rs` 的 5 个测试和 `summary_provenance_tests.rs` 随代码移入 `otto-compaction`，其中读取 `Options` 的预算测试改为构造 `CompactionRequestSettings`，断言不变。`otto-agent` 拆分前有 388 个单元测试，拆分后 `otto-agent` 307、`otto-compaction` 72、`otto-context-estimate` 9，合计 388。两个新 crate 各增加 `tests/io_boundary.rs`（2 个测试）。
- **层号**：重新按最长依赖路径计算。`otto-agent` 由 2 变为 4，`otto-events`、`otto-herdr`、`otto-usage` 由 3 变为 5，`otto-session`、`otto-transcript-view` 由 4 变为 6，其上每个 crate 加 2，`otto-cli` 为 16（与 `otto-tui`、`otto-skill`、`otto-memory`、`otto-plugin`、`otto-schedule` 的拆分合并后的结果）。
- **未改动**：compaction 行为、摘要 prompt 文本、checkpoint 块格式、持久化的 compaction 记录、事件和 `otto.provider_call` 记录。`tool_definitions.jsonl` 的 md5 仍为 ed75c052d0fd529c1c2fab80b3639986。
- **commit**：1a43fe7c（拆分和两个 crate 的 README、AGENTS），文档 commit 紧随其后。

### 步骤 12 记录

与方案不同或方案未写明的地方：

- **`LAYERS` 的形状**：类型为 `&[(&str, &[&str])]`，每项是层名和该层的 crate 列表，顺序从下往上：`base`、`domain`、`agent`、`infra`、`capabilities`、`application`、`interfaces`。47 个参与分层的 crate 各出现在一层中。层的位置是它在数组中的下标。
- **规则**：生产依赖（`[dependencies]`、`[build-dependencies]` 和 `[target.*]` 形式）指向同层或更低的层。同层内部的环由 Cargo 拒绝，测试不另查。dev-dependency 不检查。测试仍从根 `Cargo.toml` 的 `members` 取成员，检查每个成员恰好在一层，表中的每个 crate 都是成员。新增检查：同一 crate 在 `LAYERS` 中出现两次时失败。违反规则的消息写出 crate、依赖和两个层名，例如 `otto-fs` (layer `base`) depends on `otto-core` (layer `domain`)。
- **`otto-faults` 的上界**：`FAULTS_MAX_DEPENDENCY_LAYER` 为 `"base"`。它只依赖 `otto-fs` 和 `otto-storage`，都在 base 层，所以 base 是现在成立的最低层。`FAULTS_FEATURES` 的规则不变。
- **文档格式**：`architecture.md` 开头有一张汇总表，表头为 `| Layer | Crates |`，每层一行，第一列是层名（纯文本），第二列是 crate，写成反引号包围的 `otto-x`，用逗号分隔。测试逐行找到表头，跳过分隔行，读到第一个不以 `|` 开头的行为止，只取第二列中反引号内的文字。表头出现两次或没有时失败。层名、层的顺序和每层的 crate 集合必须与 `LAYERS` 相等。差异的消息写出 crate 名和所在层，例如 crate 在 `LAYERS` 中但不在文档表的该行。检查不覆盖各层小节中的 crate 列表，那些列表由编辑者与表保持一致。文档中的说明段落写明这张表受测试检查。
- **新增和改写的测试**：解析器的单元测试（正常表、没有表、两张表、行格式错误），文档与 `LAYERS` 不一致的单元测试（缺少一个 crate、crate 在另一层、层名或顺序不同），同层边允许、上层边拒绝、crate 重复列出拒绝，以及 `otto-faults` 上界的单元测试。集成检查 `architecture_document_lists_the_layers_of_the_test` 读取真实文档。
- **验证中的破坏检查**：在文档表中删除 `otto-herdr`，测试失败并指出该 crate 在 infra 层的 `LAYERS` 中但不在文档表的该行。给 `otto-fs` 加一条指向 `otto-core` 的依赖，测试失败并指出 base 层指向 domain 层的边。两处改动都已还原。
- **方案中同层依赖列表与实际不同**：`otto-schedule` 的生产依赖是 `otto-approval` 和 `otto-tool`，不依赖 `otto-delivery`。`otto-cli` 直接依赖 `otto-tui`、`otto-acp` 和 `otto-http-server`，不直接依赖 `otto-http-client`。`otto-workspace` 依赖 `otto-fs` 和 `otto-random`。`architecture.md` 按 `cargo metadata` 的实际依赖写。步骤 12 合并后，"目标布局"中的同层依赖列表也按 `cargo metadata` 修正，修正时另外发现两处差异：`otto-plugin` 只在测试中使用 `otto-memory`（dev-dependency），`otto-tui` 依赖 `otto-http-client`。
- **`architecture.md`**：改写为从下往上：先是简介、规则和受检查的汇总表，然后"Package boundaries"下每层一节（crate、一句话职责、同层依赖），再是跨层规则、`otto-assembly` 和 `otto-controller` 的模块表，以及原有的 workspace、存储、核心契约、provider 重试和生命周期各节。旧文档中按旧编号层和旧 crate 名排列的依赖链被删除。原文档没有按层讲一个 turn 的流程，所以没有新增这一节。"Package boundaries"标题保留，各 crate 的 `AGENTS.md` 链接到它的锚点。
- **`docs/code-organization.md`**：层表、层图和层号删除，"Rust layers"一节改为指向 `architecture.md` 的说明，路由表和各 crate 的归属说明保留，依赖方向测试一节改为命名层和"同层或更低层"。
- **crate 数量**：根 `Cargo.toml` 的 `members` 有 48 个，其中 47 个在 `LAYERS` 中，`otto-faults` 是测试支持。与方案的数量一致。
- **commit**：d8447d26（测试和 `architecture.md`，两者必须同时提交，否则文档一致性检查失败），文档 commit 紧随其后。

## 风险

- 每次移动或新建 crate 都要同步 `Cargo.toml` members、`scripts/release.mjs`、`scripts/check-changed.mjs`、`LAYERS`、`version.rs` 和各 README。阶段 6 的改名修改了 393 个文件。步骤 0 先完成全部路径变化，之后的步骤只新增 crate。
- otto-core 是 foundation 示例的公开依赖。`transcript`、`redact` 等从 otto-core 移出后，依赖这些模块的外部代码需要改为依赖新 crate。当前 foundation 示例只使用 `otto_session::workspace_key`、`otto_storage::Connection`、`otto_fs::clean_go_path`，步骤 1 改动其中一处。
- （已测量，见步骤 6 记录）步骤 6 的注册表若当前直接构造具体工具，需要先把默认工具集的注册移到组装层，再拆 crate。
- 拆分 `app/` 与 `runtime/` 之后，`controller` 仍是大约 7.4k 行的单一类型。它是否违反接口隔离（每个前端依赖整个 `Controller`）不在本次范围，作为后续检查项。
