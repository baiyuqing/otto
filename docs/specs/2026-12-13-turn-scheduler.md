# serve 与 ACP 共用轮次调度的决定与理由

日期：2026-12-13
状态：已实现并批准。实现的规则见 [Turn scheduling contract](../development/contracts.md#turn-scheduling-contract)，代码在 `crates/controller/src/turn_scheduler.rs`。本文只保留 owner 批准的行为变更决定、协议例外和范围决定的理由，不重复规则本身。

## 为什么合并

`otto serve`（`crates/http-server`）和 ACP 本地会话（`crates/acp`）各自实现了排队输入的接纳、持久化、顺序和取消，唤醒轮次的触发和失败处理，以及重启后恢复。两份实现在上限计数、去重顺序、唤醒失败处理和恢复放行条件上不一致，其中几处是缺陷。仓库规则要求共用行为放在 `otto-controller`（`crates/http-server/AGENTS.md`、`crates/acp/AGENTS.md`）。因此每个会话一个 `TurnScheduler`，前端通过 `TurnHost` 接入，只保留各自协议的部分：serve 的轮次对象、事件流和 HTTP 错误码，ACP 的 JSON-RPC 请求、`session/update` 和 `session/request_permission`。

## 已批准的行为变更

这些决定改变了至少一个前端的用户可见行为，由 owner 于 2026-12-13 逐条批准。

| 编号 | 决定 | 理由 | 改变了什么 |
|---|---|---|---|
| D1 | ACP 普通 prompt 在调度器忙时等待，不再报错 | ACP 客户端看不到唤醒轮次和 `/queue` 项的运行状态。原来同一个 prompt 在唤醒轮次期间等待，在两个排队项之间报错 "a prompt is already running"，客户端无法区分 | ACP：两个排队项之间收到的 prompt 等待队列处理完再运行。`session/cancel` 仍取消全部 |
| D2 | 恢复不受上限限制，新输入的上限计入恢复项 | 恢复项是已经接受的输入，不能因上限丢弃。上限限制内存中等待的输入数，恢复项同样占用 | ACP：日志中超过 16 项时全部恢复，原来超出部分只留在日志。serve：有恢复项时新排队输入的余量变小，`GET /v1/status` 的 `queued` 包含恢复项 |
| D3 | 写队列日志的结果不确定（`PROMPT_COMMIT_UNKNOWN`）时，输入仍放入内存 | `TurnQueue::save` 的文档注释写明此时输入留在内存队列。运行后 `forget` 删除日志项，不会重复运行，客户端用同一 `input_id` 重试得到同一项 | 两个前端：仍返回错误，但该输入会在本进程运行。原来它只在重启后运行，或永不运行 |
| D4 | 去重先于容量检查，ACP 改为与 serve 相同 | 重试应当幂等。队列已满时，重试一个已接受的输入不应失败 | ACP：队列满时用已排队的 `input_id` 重试 `/queue`，回复已接受 |
| D5 | 唤醒失败后在 5 s、30 s、120 s 各重试一次，共 3 次 | 网络等瞬时错误不应让通知一直等到用户下次输入。凭据失效等持续错误不应每 5 s 发起一次失败的模型请求 | serve：原来不重试。ACP：原来每 5 s 重试、次数不限 |
| D6 | 第一次唤醒检查结束后，恢复项无论结果都放行 | 恢复项是用户输入，不应被唤醒失败或 token、时间预算限制无限期挡住 | serve：唤醒在开始前出错时，恢复项不再等待下一次检查。ACP：预算阻止唤醒时，恢复项不再无限期等待 |
| D7 | `prepare_wake` 返回 `PROMPT_ACTIVE` 时，1 s 后再检查 | 模型切换、fork 等直接调用 controller 的操作占用它，结束时不通知调度器 | 两个前端：通知恰好在这类操作期间到达时，不再等待下一个触发事件 |
| D8 | 每次占用或轮次结束后都做唤醒检查，包括压缩 | serve 原来在压缩结束后不检查，压缩期间到达的通知要等下一个触发事件 | serve：压缩期间到达的通知在压缩结束后立即处理 |
| D9 | 唤醒轮次是否标为 `recovery`，以 `WakeOperation` 实际是否续跑为准 | 续跑次数用完时，serve 原来仍标为 `recovery`，但该轮次不续跑中断的轮次 | serve：这种唤醒轮次的 `trigger` 从 `recovery` 改为 `task` |

## 协议例外和留在前端的策略

- 取消：serve 按轮次取消（`DELETE .../turns/{id}`），ACP 的 `session/cancel` 只带 session id，不能指定单个排队项，所以清空整个队列。这是由 ACP 协议决定的例外。调度器因此提供 `cancel_item` 和 `cancel_all`，两者都先改日志再改内存。`cancel_all` 在日志失败时仍取消运行中的轮次，因为 `session/cancel` 必须停止当前 prompt。serve 的 `DELETE /v1/sessions/{id}` 用 `cancel_all_or_nothing`，使返回 `503` 的请求没有副作用。
- 唤醒轮次中的审批、事件和回复：serve 把审批发给 HTTP 客户端，事件进入可见轮次的事件流。ACP 的 `session/request_permission` 和 `session/update` 都属于一个 `session/prompt` 请求，唤醒轮次没有对应的请求，所以 ACP 一律拒绝审批并丢弃事件，只发送最终回复。这由 `TurnHost::run_wake` 的实现决定，调度器不处理。
- 审批等待超时（serve 600 s 后按拒绝处理，`APPROVAL_TIMEOUT` 在 `crates/http-server/src/lib.rs`）留在 serve。HTTP 客户端可以断开后不再回来，没有超时时轮次会一直占用会话。ACP 连接断开时轮次随连接取消，不需要超时。
- 状态版本号、`GET /v1/status`、空闲会话回收和结构化日志留在前端。调度器只提供状态快照和变更通知。

## 范围决定

- 调度器的占用覆盖整个轮次，包括审批等待，与两个前端原有的 `SessionActivity::Turn` 和 `PromptActivity` 一致。controller 的 `Activity` 按步骤接纳，审批等待期间释放接纳，不改。不把整个轮次的占用移入 `Activity`，因为这会改变 TUI、REPL 以及所有直接调用 controller 的路径。
- TUI 和 REPL 不使用调度器，它们的内存队列和恢复逻辑不变。ACP attach 模式把输入转发给 `otto serve`，排队由 serve 的调度器处理。
- 不统一审批等待的实现（serve 的 600 s 超时、审批被取代时的轮询与 ACP `approval.rs` 各自的做法），另行设计。
- 队列日志的写入留在调度器锁内，是阻塞文件 I/O，目的是让日志和队列同时变化。不移出锁。

## 风险

- 死锁：serve 在持有会话锁时调用调度器方法，若 `TurnHost::changed` 也获取会话锁，标准库 `Mutex` 不可重入，会死锁。由两条规则防止：调度器持有自己的锁时不调用 `TurnHost`，`TurnHost` 方法不获取前端在调用调度器时可能持有的锁。规则见 contract 的 "Locks" 一节。
- 栈大小：`run_with_channel` 的 future 很大，controller 已经为此装箱。`TurnHost` 方法返回装箱的 future，避免驱动任务的 future 变大。
