# markdown 记忆插件

日期：2026-12-14
状态：owner 于 2026-12-14 批准，待定事项 1 按建议执行。

## 决定

插件 memory 协议保持不变。新增一个插件包 `markdown-memory`，它实现协议的 `memory` 命令，用本机 markdown 文件存储记忆。检索方式借鉴 PageIndex（`VectifyAI/PageIndex`）：不用向量、不切块，`recall` 只返回目录（每条一个名字和一句话描述），模型判断哪条相关后，用 `memory_search` 带 id 读正文。插件内不调用 LLM。

owner 于 2026-12-14 确认的前提：

- 记忆只存在本机，只给一个用户用，不跨机器同步。
- 用户级记忆写到 `~/.otto/memory/`，workspace 级记忆写到 workspace 目录内。
- 什么时候写、写什么，由模型通过 `remember` 和 `forget` 工具决定。插件不声明 `observe`，每轮结束后不自动提取。
- 用户会手工编辑记忆文件。
- 插件用 TypeScript + Bun 编写，放在本仓库。
- Otto 只给插件的 `memory` 命令开放 `~/.otto/memory` 的写权限。

## 组成

| 部分 | 位置 | 内容 |
| --- | --- | --- |
| 插件 | `plugins/markdown-memory/` | TypeScript 源码、`plugin.json`、`install.sh`、测试、README。独立构建，不是 Cargo crate |
| Otto sandbox 改动 | `crates/sandbox`、`crates/plugin` | `memory` 命令额外可写 `~/.otto/memory` |
| 文档 | `docs/manual/memory-and-extensions.md`、`docs/code-organization.md`、`CHANGELOG.md` 的 `Unreleased` | 安装和配置、写权限例外、仓库目录表 |

## 存储布局

```text
~/.otto/memory/                 用户级（scope namespace user）
  MEMORY.md                     目录，由插件生成
  <name>.md                     一条记忆
  .markdown-memory.lock         插件的写锁
<workspace>/.otto/memory/       workspace 级（scope namespace workspace）
  .gitignore                    内容为 *，插件第一次写入时创建
  MEMORY.md
  <name>.md
  .markdown-memory.lock
```

- 插件命令的工作目录就是 workspace（`crates/plugin/src/hooks.rs` 中 `dir: self.execution.workspace`），插件由此得到 workspace 路径，不需要 Otto 另外传。
- `~/.otto/memory/` 里还有旧内置存储的文件：`records/`、`candidates/`、`history/`、`snapshots/`、`tombstones/`、`workspaces/`、`.otto/`、`identity.json`、`.lock`。插件只读写根目录下的 `MEMORY.md`、`*.md` 和自己的锁文件，不读也不改这些子目录和文件。旧数据是否删除由用户决定。锁文件不用 `.lock`，因为旧存储占用了这个名字。

## 文件格式

一条记忆：

```markdown
---
name: prefer-local-branch
description: 在本地分支开发，完成后合入本地 main，不主动 push
type: feedback
---

正文。
```

- `name` 同时是文件名（`<name>.md`），只允许 `[a-z0-9-]`，1 到 64 个字符。
- `description` 一行，最多 150 个字符。
- `type` 取 `user`、`feedback`、`project`、`reference` 之一，缺省为 `project`。
- 单个文件最大 32 KiB，因为 `inspect` 的输出上限是 64 KiB（协议规定插件 stdout 最多 64 KiB）。

`MEMORY.md` 由插件在每次 `remember`、`forget` 后重新生成，内容是每条记忆一行，按 `name` 排序：

```markdown
- [prefer-local-branch](prefer-local-branch.md) — 在本地分支开发，完成后合入本地 main，不主动 push
```

记忆文件的 frontmatter 是唯一的数据来源。`recall` 读取各文件的 frontmatter，不解析 `MEMORY.md`。手工编辑记忆文件立即生效，手工编辑 `MEMORY.md` 会在下一次写入时被覆盖。`MEMORY.md` 只用于人工浏览。

frontmatter 缺失或不合法的文件，`recall` 用文件名作 `name`、正文第一行作 `description`，不报错。这是为了容忍手工编辑。

## 协议操作的实现

请求和结果的 JSON 形式由 `crates/core/src/memory/memory_types.rs` 的 serde 定义，插件在 TypeScript 中定义同样的类型，并在运行时校验输入。

| 操作 | 实现 |
| --- | --- |
| `describe` | `identity = "markdown-memory"`，`version = 1`，声明 `recall`、`inspect`、`remember`、`forget`、`lifecycle` 五个能力。`remember` 和 `forget` 的 effects 为 `change_memory`，`supports_delegated_learning = true`。`forget` 的 `forget_targets = ["item"]`，`forget_levels = ["delete_active"]`。`encryption_at_rest = false` |
| `recall` | 读取 `context.scopes` 中 user 和 workspace 两个目录的记忆，每条返回一个 `RecallItem`：`content` 为 `<name> — <description>`，`reference` 为 `{service, scope, id: name, revision}`（revision 为文件 mtime 毫秒数），`metadata` 含 `type`。workspace 级排在 user 级之前。`query` 非空时，`name` 或 `description` 含有 query 中任一词的条目排在前面，其余条目照常返回，因为相关性由模型判断。按 `limit` 和 `token_budget`（按 4 字节约等于 1 token 估算）截断，全部放下时 `coverage = complete`，否则 `partial` |
| `inspect` 的 `get` | 返回该条记忆的完整文件内容（frontmatter 加正文） |
| `inspect` 的 `list` | 按 `name` 排序分页返回目录条目，`cursor` 是上一页最后一个 `name` |
| `inspect` 的 `status` | 返回两个目录的条目数 |
| `remember` | 目标目录由 `context.write_scope` 的 namespace 决定。有 `target` 时覆盖该条。否则 `name` 取 `key`，没有 `key` 时由正文第一行生成 slug，冲突时加 4 位十六进制后缀。`description` 取 `metadata.reason`，没有时取正文第一行。`type` 取 `metadata.kind`。返回 `Receipt` |
| `forget` | `item` 目标：删除该文件，重新生成 `MEMORY.md` |
| `lifecycle` | 文件存在时 `state = active`，`revision` 为文件 mtime 的毫秒数（十进制字符串）。文件不存在时 `state = forgotten` |

## 文件操作规则

- 打开文件带 `O_NOFOLLOW`，写入前用 `lstat` 检查，目标或任一父目录是符号链接时拒绝，返回 `rejected`。
- 文件名由 `name` 生成，`name` 已限制为 `[a-z0-9-]`，不会出现 `/` 或 `..`。
- 写入方式：先写同目录下的临时文件，再 `rename` 到目标名。
- `remember` 和 `forget` 在持有 `.markdown-memory.lock` 时执行，锁用 `O_CREAT | O_EXCL` 创建，结束后删除。拿不到锁时最多等 2 s，超时返回 `unavailable`。锁文件存在超过 30 s 视为残留，删除后重试。
- 目录不存在时，`recall`、`inspect`、`lifecycle` 返回空结果，`remember` 创建目录（权限 0700）。

## Otto 侧改动：memory 命令的写权限

当前插件命令以 `WriteScope::Workspace` 运行（`crates/plugin/src/hooks.rs:410`），只能写 workspace 和本会话私有 temp、cache 目录。改动：

- 只有被 `[memory] backend` 选中的包的 `memory` 命令，额外可写 `~/.otto/memory`（含子路径）。同一个包的 hook 和 tool、其他包、Bash 都不变。
- 路径固定为 `$HOME/.otto/memory`，不可配置。Otto 在构建 memory source 时创建该目录（不存在时，权限 0700），并解析出物理路径交给 sandbox，防止它是指向别处的符号链接。如果它是符号链接，memory source 构建失败并给出警告（`required = true` 时 runner 构建失败）。
- 实现方式由实现时决定，可选两种：给 `otto_sandbox::Request` 增加额外可写目录，或增加一个 `WriteScope` 变体。约束是这个权限不能通过配置、插件清单或模型参数打开。
- Linux 下插件命令只有在 sandbox 显式设为 `off` 时才运行，不受此改动影响。

## workspace 级目录的创建

workspace 内的 `.otto` 路径本身在 sandbox 中只读（`crates/workspace/src/identity.rs:19`，由 `crates/sandbox/src/seatbelt/profile/rules.rs:190` 加入）。`.otto` 已存在时插件可以创建 `.otto/memory/`，不存在时创建会被拒绝。见待定事项 1。

## 已决定的原待定事项

1. `.otto` 不存在时：Otto 在执行 `write_scope` 为 workspace 的 `remember` 之前，若 `<workspace>/.otto/memory/` 不存在，由主机进程创建（`.otto` 和 `memory` 两级，权限 0700）。只在实际写 workspace 记忆时创建。创建时用 pinned 文件操作（`otto-fs`），`.otto` 或 `memory` 已存在但是符号链接时不创建，`remember` 返回错误。
2. revision 的取值：`crates/agent/src/memory_retraction.rs:60` 把 revision 解析为 `u64`，只有当前 revision 的数值大于模型先前看到的值时才显示 `Updated` 撤回通知。因此 `recall`、`inspect`、`lifecycle` 返回的 revision 是文件 mtime 的毫秒数。手工编辑或 `remember` 覆盖后 mtime 变大，模型在下一步会看到该记忆已更新的通知。

## 验证计划

- 插件：`bun test`。fixture 使用从 Otto memory 测试中取出的真实请求和响应 JSON，覆盖六个操作、截断、frontmatter 缺失、符号链接拒绝、锁超时、旧存储子目录不被读取。
- Otto：sandbox 单元测试验证 `memory` 命令能写 `~/.otto/memory`，同包 hook、其他包、Bash 不能写。符号链接的 `~/.otto/memory` 使 memory source 构建失败。
- 集成测试：`crates/controller/tests/memory_plugin_source.rs` 增加一个用例，运行编译后的插件（本机没有 bun 时跳过并说明原因）。
- 实际 CLI 检查：运行 `install.sh`，配置 `backend`，新会话中让模型记住一条用户级记忆和一条 workspace 级记忆，退出后重开会话，确认 recall 返回这两条、`memory_search` 能读到正文，再手工编辑一个文件确认下一次 recall 反映修改。
