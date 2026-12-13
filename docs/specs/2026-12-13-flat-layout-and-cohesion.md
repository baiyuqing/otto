# Crate 平铺布局与职责划分的决策

日期：2026-12-13
状态：已批准并实现。当前的 crate 清单、层级和依赖规则见 [architecture](../development/architecture.md#layers-and-the-dependency-rule)，任务到 crate 的路由见 [code-organization](../code-organization.md)。本文只保留这些页面没有记录的决策理由。

## 目录平铺，包名保留 `otto-` 前缀

`crates/` 下每个 crate 一个目录，目录名不带 `otto-` 前缀，包名和 lib 名保留前缀（`otto-core`、`otto_core`）。包名保留前缀的原因：

- lib 名 `core` 与 Rust 内置的 `core` crate 冲突。serde、thiserror 的 derive 宏展开为 `::core::fmt` 等路径，依赖一个名为 `core` 的 crate 会使这些路径解析失败。
- `Cargo.lock` 中已有外部 crate `log`，workspace 中再有一个 `log` 包会要求同时使用两者的 crate 重命名其中一个。
- `examples/foundation-consumer/Cargo.toml` 按包名依赖 Otto 的 crate，外部 git 依赖方式相同。

不按类别分目录的原因：目录同时按三套标准（技术类别、六边形角色、交付形态）分类时，读者不能从职责推出目录，而且 15 个编号层只是现有依赖的拓扑排序结果，不对应架构概念。层级因此写在 `architecture.md` 中，依赖方向测试 `crate_dependencies.rs` 检查该文档的层表与 `LAYERS` 一致。

## 内聚判定标准

crate 数量不设上限，不接受一个 crate 承担多个职责。判定按 SOLID 在 crate 粒度应用：

- 单一职责：crate 的 README 用一句话说明职责，这句话不能用"和"连接两件可以独立变化的事。判定方法是列出 crate 每个顶层模块的变更原因，存在两个互不相关的变更原因就拆分。
- 开闭：新增 provider、工具、扩展或前端时，新增一个实现 crate，在组装层注册，不修改 `otto-agent` 和 port 所在的 crate。
- 里氏替换：同一 port 的实现可以互换。新增 port 时同时提供它的 conformance 测试。
- 接口隔离：一个 crate 只依赖它实际调用的接口。只需要 `Tool` trait 的 crate 不依赖包含 bash、web 实现的 crate。
- 依赖倒置：`otto-agent` 只依赖 port。存储格式、操作系统沙箱和网络客户端等具体实现不放在 port 所在的 crate。

只有一个 crate 调用的模块放在该 crate 内，不放进共享 crate。

## 评估后不拆分的部分

### `otto-http-server` 不并入 `Controller`

评估结论：`otto-http-server` 没有重复实现 `Controller` 的 turn 生命周期。执行 turn、唤醒准入、steering 和排队输入的持久化都在 `Controller`，http-server 是它外面的 HTTP 层。重复存在于 http-server 与 ACP 两个前端之间（队列、`input_id` 去重、唤醒循环、重启恢复），这部分已由 `otto_controller::turn_scheduler` 统一，见 [turn scheduler](2026-12-13-turn-scheduler.md)。两处完全相同的共享审批检查已合并为 `Controller::resolve_shared_approval`。

### compaction 只拆出自由函数

循环调用 compaction 的入口有三处：主动压缩、上下文溢出和手动压缩 `Agent::compact_with_control`。评估后没有做 `Compactor` + `CompactionHost` 的完整依赖倒置。原因是编排部分（`compact_locked`、`compact_remote`、`execute_summary_request` 等）要用 `Agent` 的字段、hook、turn 预算和 provider 调用记录，host trait 需要约 10 个方法并由 `Agent` 自己实现，与 turn 绑定的状态仍留在 agent，循环并不因此只依赖 trait。

采用的做法是只把不访问 `Agent` 的函数（片段选择、摘要请求构造、摘要校验、引用、预算估算）移入 `otto-compaction`，编排部分留在 `otto-agent`。`otto-agent` 依赖 `otto-compaction`。读取 `Options` 的函数改为接收借用字段的 `CompactionRequestSettings`。

`context_estimate` 单独成 crate `otto-context-estimate`，不放进 `otto-compaction`。原因是循环（`provider_step`、`provider_request`、`context_report`）和 compaction 函数都使用它，放进 `otto-compaction` 会让循环为了估算 token 而依赖整个 compaction crate。
