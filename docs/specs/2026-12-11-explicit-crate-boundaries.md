# Crate 命名与应用层合并方案

日期：2026-12-11
状态：方案已确认，代码迁移与文档同步已在本分支完成，尚未提交。
分支：`refactor/explicit-crate-boundaries`

## 目标与已确认决策

当前 crate 名称存在歧义：`otto-cli` 与 `otto-client` 容易混淆，
`otto` 与 `otto-server` 没有明确表达运行时和 HTTP 接口层边界。
CLI 入口与终端交互层的拆分也增加了跨 crate 阅读成本。

采用以下目标布局：

- `crates/otto-core/`：保持不变，负责共享领域逻辑、Agent 循环和协议。
- `crates/otto/` → `crates/otto-runtime/`：原生运行时、工具、服务和持久化适配。
- `crates/otto-cli/` 与 `crates/otto-terminal/` → `crates/otto-app/`：
  合并为应用组装层，负责进程入口、参数解析、命令分派、TUI、REPL、登录和退出。
- `crates/otto-client/` → `crates/otto-http-client/`：调用 `otto serve` 的 HTTP 客户端库。
- `crates/otto-server/` → `crates/otto-http-server/`：HTTP 路由、请求处理和流式响应。
- 用户运行的可执行文件保持叫 `otto`，不随 Cargo package 名称变化。

其余 crate 的职责不变。此次不是重写 Agent runtime，也不合并 HTTP 两端。

## 边界与依赖

- `otto-app` 是应用组装层，不向其中迁移 runtime 的领域逻辑。
- 原终端模块放入 `otto-app` 内部清晰命名的模块边界；具体路径在实施前根据
  两个现有 crate 的模块、名称冲突和调用关系确定，避免无关的内部重构。
- `otto-http-client` 保持独立，供应用 attach 模式和 ACP attach relay 复用。
  它不依赖应用层或 HTTP 服务端。
- `otto-http-server` 依赖 runtime 及其下层，不依赖应用层。
- `otto-acp` 等现有消费者调整 crate 导入和依赖名，但保留原有职责。
- `otto-runtime` 不反向依赖应用、HTTP 或 ACP 前端。
- 现有 feature 默认值和测试支持边界保持不变，不因合并扩大生产依赖中的测试能力。

## 兼容性与非目标

保持以下用户可见行为不变：

- `otto` 命令、子命令、参数、退出码及安装后的文件名。
- 配置路径、环境变量、工作区身份和会话存储位置。
- HTTP/ACP 协议、SSE 语义、审批和沙箱边界。
- 会话历史格式及追加写入要求。
- 默认 feature，尤其加密会话的入口限制和子进程环境隔离。

Cargo package 名称、Rust crate 导入路径及仓库源码路径会变化；开发命令与文档
需同步更新。不提供旧 crate 名称的空壳兼容层，避免保留两套职责名称。
不改版本号，不改 Git 历史，不涉及 `otto-plus` 或新增浏览器前端。

## 实施步骤

1. 追踪当前入口与依赖，读取所有待改目录的 `AGENTS.md` 和 README。
   清点 Cargo manifests、feature、模块导出、集成测试、路径引用和构建脚本。
2. 执行 runtime、HTTP client 和 HTTP server 的 package、目录及导入重命名，
   同步所有消费者，不留下临时依赖环。
3. 将 CLI 和 terminal 合并到 `otto-app`，保留显式的 `otto` binary target；
   调整模块可见性、crate 内引用、测试导入与资源相对路径。
4. 更新 workspace、Cargo.lock、Makefile、安装/发布/验证脚本及测试。
   同步 crate README、作用域说明、代码组织图及仍有效的架构文档和 Unreleased。
   对旧名称逐项分类，保留确有意义的历史文本或合成测试数据，避免盲目替换。
5. 执行聚焦验证，检查正常入口、feature 与依赖方向，记录通过项和未覆盖项。

## 验证与验收

- Cargo metadata 显示目标 package 名称和路径；原五个 package 名称不再是 workspace 成员。
- `otto-app` 的 binary target 名称仍为 `otto`，构建和安装脚本指向正确目标。
- 所有 workspace targets 的编译检查通过；按需要分别检查默认和受影响的 feature 组合。
- `cargo fmt --all` 后格式检查通过。
- runtime、HTTP client/server、应用命令边界的聚焦离线测试通过。
- 终端合并覆盖 TUI/REPL、attach 和登录相关现有测试；加密会话入口限制、
  默认/非默认 feature 行为及子进程隔离采用现有聚焦测试验证。
- 构建、安装和发布脚本的相关离线测试通过，不调用真实模型或使用真实凭据。
- 文档链接、源码路径、命令示例和 diff 空白检查通过。
- 不运行完整 `make check` 或 `make check-linux`，除非用户另行要求。
- 检查只涉及结构调整，没有意外的协议、配置或持久化变更。

检查失败时区分编译错误、测试失败、平台限制和未运行项，不以部分测试通过
宣称完整兼容。耗时或平台约束导致的缺口写入结果。

## 当前进度与后续

- 终端模块位置：`otto_app::terminal::{cli, tui, program_resume}`，源码在
  `crates/otto-app/src/terminal/`。crate 内 180 处 `crate::cli|tui|program_resume`
  改为 `crate::terminal::...`，`tests/tui_boundary.rs` 的源码路径同步修改。
- 五个旧 package 已移除，workspace 成员为新名称，`otto` binary target 不变。
- `.gitleaksignore` 中带 commit 前缀的条目保持原路径，两条无前缀条目改为
  `crates/otto-runtime/...`。历史 changelog、旧 spec 与 chat-connector 测试数据保留旧名称。
- `crates/otto-runtime/src/tool/otto` 是名为 `otto` 的模块，`tool::otto::...` 路径不属于 crate 重命名范围。
- 已通过：workspace 全部 targets 的 `cargo check`（默认、`otto-app --no-default-features`、
  `--features eval`），`cargo fmt`，`cargo clippy --workspace --all-targets -D warnings`，
  `otto-app` lib 测试（默认与 `--no-default-features`），`tui_boundary`、`version`、
  `binary_e2e`、`tui_pty`，`otto-runtime` 全部测试，`otto-http-client`、`otto-http-server`、
  `otto-acp`、`otto-eval` 测试，`scripts/*.test.mjs`，Markdown 链接与锚点检查，`git diff --check`。
  需要 loopback 端口或 Unix socket 的测试在沙箱外运行。
- 未覆盖：`docs/architecture/otto-architecture.png` 是渲染图，仍显示旧名称，未重新生成。
  未运行 `make check`、`make check-linux`、`tui_attach_pty` 及其余 PTY 测试。
- 本改动是内部重构，按 changelog 规则不加 Unreleased 条目。
