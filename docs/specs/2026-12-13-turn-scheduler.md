# serve 与 ACP 共用的轮次调度：排队、唤醒和重启恢复

日期：2026-12-13
状态：已实现（阶段 1-4 已合并，2026-12-13）
范围：otto-controller、otto-http-server（`otto serve`）、otto-acp 的本地会话。TUI、REPL 和 ACP attach 模式不在范围内。

## 结论

1. 在 otto-controller 新增模块 `turn_scheduler`，核心类型 `TurnScheduler`。每个打开的会话一个实例，负责：排队输入的接纳、持久化、顺序和取消，唤醒轮次的触发和失败重试，重启后恢复排队输入。
2. `otto serve` 和 ACP 本地会话都改用它。两个前端只保留各自协议的部分：serve 的轮次对象、事件流和 HTTP 错误码，ACP 的 JSON-RPC 请求、`session/update` 和 `session/request_permission`。前端通过一个 port trait `TurnHost` 接入调度器。
3. 现状共 21 条规则，逐条见"规则对照与决定"：
   - 6 条两边已经一致（第 8、10、16-19 条），合并实现，行为不变。
   - 11 条不一致或有缺陷（第 1 条的 ACP 部分，第 2-6、9、11-13、15 条），本文各选定一种规则，其中 9 项改变用户可见行为，列为待审批的决定 D1-D9。
   - 2 条差异由 ACP 协议决定（第 7、14 条），保留为例外。
   - 2 条是前端自己的策略（第 20、21 条），第 1 条的 serve 部分也是，保留在前端。
4. controller 现有的 `Activity`（按步骤接纳）不改。调度器另有一个覆盖整个轮次的占用状态，只有 serve 和 ACP 使用。TUI 和 REPL 不创建调度器，行为不变。
5. 分 4 个阶段实现，每个阶段一个 commit，在审批前不写代码。

## 术语

| 术语 | 含义 |
|---|---|
| 轮次（turn） | 一次 `Controller::run_with_channel` 运行，从输入到回复结束。 |
| 唤醒轮次（wake turn） | 没有用户输入的轮次。会话的通知邮箱（notification mailbox，子代理结果、定时任务等写入的待处理通知）非空时，由 `Controller::prepare_wake`（`crates/controller/src/steering.rs:313-343`）接纳并运行。 |
| 排队输入（queued input） | 会话忙时客户端明确要求排队的输入。serve 是 `POST /v1/sessions/{id}/turns` 带 `queue: true`，ACP 是 `/queue` 命令。 |
| 队列日志（journal） | 文件 `<id>.turns.json`，由 `otto_controller::turn_queue::TurnQueue` 读写，保存尚未运行的排队输入，供重启后恢复。 |
| 恢复项（restored input） | 打开会话时从队列日志读回、尚未运行的排队输入。 |
| 占用（claim） | 前端自己运行的独占操作：serve 直接开始的轮次、ACP 的 `session/prompt`、压缩（compaction）。占用期间调度器不启动其他轮次。 |
| 唤醒检查 | 调度器判断是否运行唤醒轮次的一次检查，即一次 `prepare_wake` 调用及其结果处理。 |

## 背景

两个前端各自实现了同一组规则：

- serve：`crates/http-server/src/turn_runner.rs`（604 行非测试代码，其中唤醒循环 152 行、恢复 82 行、排队启动 72 行）和 `session_activity.rs`（138 行）。
- ACP 本地会话：`crates/acp/src/prompt_slot.rs`（353 行）、`local_session.rs` 中的 `wake_turn`（48 行）、`session_lifecycle.rs` 中的恢复和唤醒循环（99 行）、`dispatcher.rs` 中的 `/queue` 和 `session/cancel`（约 89 行）。

两边共用 controller 的底层操作（`TurnQueue`、`prepare_wake`、`restorable_prompts`、`announce_restored_prompts`），但接纳、顺序、唤醒触发和恢复的规则各写一份，已经出现差异和缺陷，见下一节。仓库规则要求共用行为放在 otto-controller：`crates/http-server/AGENTS.md`（"Behavior shared with other frontends belongs in `otto_controller`"）和 `crates/acp/AGENTS.md`（"Do not reimplement them here"）。

下面的现状描述来自对 main（commit `6b5c5686`）的只读代码检查，行号以该 commit 为准。

## 规则对照与决定

"类别"一列：**一致**表示两边相同，合并实现，**统一**表示本文选定一种规则，**协议**表示由 ACP 协议决定、保留差异，**前端**表示属于前端自己的策略、不进调度器。

### 接纳和排队

| # | 规则 | serve 现状 | ACP 现状 | 类别 | 决定 |
|---|---|---|---|---|---|
| 1 | 忙时收到普通输入 | 返回 `409 turn_active`，客户端可改用 `queue: true`（`turn_runner.rs:463-466`） | 有运行中的轮次时作为引导（steering）送入该轮次。在两个排队项之间的空隙返回错误 "a prompt is already running"（`dispatcher.rs:507-510`），在唤醒轮次期间等待它结束（`dispatcher.rs:486-506`） | 前端 + 统一 | serve 不变。ACP 的普通 prompt 改为等待调度器空闲（没有运行中的轮次，也没有等待项）后运行。见决定 D1 |
| 2 | 队列上限 16 的计数 | 只计 `queue`，不计恢复项（`turn_runner.rs:467`） | 恢复项进入同一队列、被计入，超出 16 的恢复项从内存丢弃、只留在日志（`session_lifecycle.rs:57-64`） | 统一 | 恢复时不设上限，全部读回。新输入的上限检查计入所有等待项，包括恢复项。见决定 D2 |
| 3 | 何时写队列日志 | 只在输入确实要等待时写（`turn_runner.rs:477-491`） | `/queue` 总是写，空闲时也写（`dispatcher.rs:320-339`） | 统一 | 采用 serve 的规则：只在要等待时写。立即开始的输入和直接 prompt 一样，在轮次开始时写入会话记录（transcript），省去一次写入和一次删除 |
| 4 | 写日志结果不确定（`PROMPT_COMMIT_UNKNOWN`） | 返回 `503 input_commit_unknown`，内存中不放入。日志里可能有这一项，重启后才运行 | 返回错误，内存中不放入，同样的问题 | 统一 | 放入内存并照常返回该错误。见决定 D3 |
| 5 | `input_id` 去重 | 最近 256 个 id 映射到同一轮次，重试返回 200 和同一 turn id。会话记录已有该 id 时返回 `409 duplicate_input`（`turn_runner.rs:455-462`） | 会话记录已有时返回 invalid params。`/queue` 只扫描内存队列，重复时回复已接受。先检查容量后去重（测试 `prompt_slot_tests.rs::queue_capacity_and_cancel_count_preserve_the_drain_owner` 固定了这个顺序） | 统一 | 调度器维护一个索引：等待中、运行中和最近结束的 256 项。重复时返回已有项（serve 返回同一轮次，ACP 回复已接受），会话记录已有时返回"已送达"错误。先去重，后检查容量。见决定 D4 |
| 6 | 顺序 | 先进先出，恢复项放在队首（`turn_runner.rs:232-234`） | 先进先出，恢复项排在已有内存项之后 | 统一 | 先进先出，恢复项放在队首并保持日志中的顺序。恢复项早于本进程接受的任何输入 |

### 取消和关闭

| # | 规则 | serve 现状 | ACP 现状 | 类别 | 决定 |
|---|---|---|---|---|---|
| 7 | 取消 | 按轮次取消（`DELETE .../turns/{id}`），先删日志项再删内存项，日志失败时返回 503、轮次保留（`turn_routes.rs:285-347`）。取消运行中的轮次后，下一个排队项照常开始 | `session/cancel` 取消运行中的轮次并清空整个队列，先清日志，日志失败时只取消运行中的轮次、队列保留（`prompt_slot.rs:160-175`） | 协议 | 调度器提供 `cancel_item` 和 `cancel_all` 两个操作，都先改日志再改内存，日志失败时内存不变（`cancel_all` 仍取消运行中的轮次）。serve 用前者，ACP 用后者。serve 的 `DELETE /v1/sessions/{id}` 需要日志失败时不取消运行中的轮次，用 `cancel_all_or_nothing`。ACP 的 `session/cancel` 只带 session id，不能指定单个排队项，所以清空整个队列是协议决定的例外 |
| 8 | 关闭会话 | 拒绝新输入，取消运行中的轮次，等待项以 `canceled` 结束，日志不动（`lib.rs:277-282`） | 连接结束时取消所有令牌，内存队列清空，日志不动（`prompt_slot.rs:232-238`） | 一致 | 合并为 `TurnScheduler::close`。日志保留，下次打开时恢复。serve 的 `DELETE /v1/sessions/{id}` 先调用 `cancel_all_or_nothing` 清除日志，成功后再 `close`，与现在的顺序相同 |

### 唤醒轮次

| # | 规则 | serve 现状 | ACP 现状 | 类别 | 决定 |
|---|---|---|---|---|---|
| 9 | 触发唤醒检查的事件 | 通知邮箱更新、子代理任务更新、用户轮次结束、打开会话（`turn_runner.rs:19-66`）。压缩结束后不检查（`compact.rs:67` 只调用 `start_next`） | 通知邮箱更新、槽位释放（`session_lifecycle.rs:158-197`） | 统一 | 以下事件之后各检查一次：通知邮箱更新、子代理任务更新、任何占用或轮次结束（直接轮次、排队项、唤醒轮次、压缩）、调度器创建、重试定时器到期。见决定 D8 |
| 10 | 唤醒与排队项的优先级 | 有等待项时不唤醒（`busy_for_wake`，`session_activity.rs:115-117`） | 队列处理期间不唤醒（`draining`） | 一致 | 等待项先运行，唤醒轮次在队列空时运行。恢复项例外，见第 15 条 |
| 11 | 唤醒轮次的标签 | 用 `resumes_interrupted_turn()` 判断是否标为 `recovery`（`turn_runner.rs:85-89`），该函数不检查续跑次数是否用完。`WakeOperation` 实际是否续跑用的是 `resumable_interrupted_turn()`（`prompt.rs:305`），会检查 | 不显示标签 | 统一 | `WakeOperation` 新增方法 `resumes_interrupted_turn()`，返回它在运行前已确定的值（`wake.rs:69-70`）。serve 用它设置 `trigger`。见决定 D9 |
| 12 | 唤醒失败 | 不重试，等下一个触发事件（`turn_runner.rs:127-130`） | 每 5 s 重试，次数不限（`session_lifecycle.rs:180-187`）。这 5 s 用来避免 ACP 自己的槽位释放信号引起忙循环（`local_session.rs:8-22`） | 统一 | 失败后在 5 s、30 s、120 s 各重试一次，共 3 次，之后等待下一个外部触发事件。一次成功运行或任何外部触发事件把计数清零。见决定 D5 |
| 13 | 调度器以外的操作占用 controller 时的唤醒检查 | `prepare_wake` 返回 `PROMPT_ACTIVE` 时忽略，若之后没有触发事件，通知一直等待（`turn_runner.rs:111-116`） | 同样忽略（`local_session.rs:41`） | 统一 | 1 s 后再检查一次。这种占用来自模型切换、fork 等直接调用 controller 的操作，持续时间短。见决定 D7 |
| 14 | 唤醒轮次中的审批、事件和回复 | 审批发给 HTTP 客户端，事件进入可见轮次的事件流 | 审批一律拒绝（`local_session.rs:36`），事件丢弃，只通过 wake reply 发送最终回复 | 协议 | 由 `TurnHost::run_wake` 的实现决定，调度器不处理。ACP 的 `session/request_permission` 和 `session/update` 都属于一个 `session/prompt` 请求，唤醒轮次没有对应的请求 |

### 重启恢复

| # | 规则 | serve 现状 | ACP 现状 | 类别 | 决定 |
|---|---|---|---|---|---|
| 15 | 恢复项何时开始运行 | 第一次唤醒检查结束后开始。唤醒在开始前出错时不放行，恢复项等到下一次唤醒检查（`turn_runner.rs:123-130`） | 等到槽位空闲且（通知邮箱为空或发生过一次槽位释放），每 50 ms 轮询。预算阻止唤醒（withheld wake）时不会发生槽位释放，恢复项无限期等待（`session_lifecycle.rs:36-54`） | 统一 | 第一次唤醒检查结束后放行，不论结果：运行完成、没有通知、预算阻止、出错。见决定 D6 |
| 16 | 何时恢复 | 每次打开 controller（`registry.rs:173`） | 只在 `session/load`（`session_lifecycle.rs:145`）。对同一会话重复 `session/load` 会再恢复一次，靠去重避免重复运行 | 一致（效果） | 调度器创建时恢复，每个 controller 创建一个调度器。ACP 的 `session/new` 日志为空，结果与现在相同。重复 `session/load` 复用已有调度器，不再恢复 |
| 17 | 恢复通知 | 放入队列后调用 `announce_restored_prompts`，再开始第一项 | 相同 | 一致 | 合并实现，顺序不变 |

### 其他

| # | 规则 | serve 现状 | ACP 现状 | 类别 | 决定 |
|---|---|---|---|---|---|
| 18 | 压缩 | 有运行中的轮次或等待项时返回 `409 turn_active`（`compact.rs:45-47`） | `/compact` 在 prompt 中运行，需要占用槽位 | 一致 | 压缩是一种占用，有运行中的轮次或等待项时失败 |
| 19 | 运行前后设置 input id 和来源（provenance） | 运行前 `set_next_input_id`、`set_next_input_provenance`，运行后清除 input id | 相同 | 一致 | 排队项由调度器设置。直接占用由前端设置，不变 |
| 20 | 审批等待超时 | 600 s 后按拒绝处理（`turn_runner.rs:381`） | 无超时 | 前端 | 保留在 serve。HTTP 客户端可以断开后不再回来，没有超时时轮次会一直占用会话。ACP 连接断开时轮次随连接取消，不需要超时 |
| 21 | 状态、空闲回收和日志字段 | 状态版本号、`GET /v1/status`、空闲会话回收、结构化日志 | 只有 stderr | 前端 | 调度器提供状态快照和变更通知，前端据此更新状态、判断空闲、写日志 |

## 待审批的决定

以下决定改变用户可见行为，需要 owner 逐条确认。

| 编号 | 决定 | 理由 | 改变什么 |
|---|---|---|---|
| D1 | ACP 普通 prompt 在调度器忙时等待，不再报错 | ACP 客户端看不到唤醒轮次和 `/queue` 项的运行状态。现在同一个 prompt 在唤醒轮次期间会等待，在两个排队项之间却报错，客户端无法区分这两种情况 | ACP：两个排队项之间收到的 prompt 等待队列处理完再运行。`session/cancel` 仍取消全部 |
| D2 | 恢复不受上限限制，新输入的上限计入恢复项 | 恢复项是已经接受的输入，不能因上限丢弃。上限限制的是内存中等待的输入数，恢复项同样占用 | ACP：日志中超过 16 项时全部恢复。serve：有恢复项时新排队输入的余量变小，`GET /v1/status` 的 `queued` 包含恢复项 |
| D3 | 写日志结果不确定时，输入仍放入内存 | `TurnQueue::save` 的文档注释（`turn_queue.rs:28-31`）写明此时输入 "remains queued in memory"，现在两个前端都不这样做。放入内存后，输入在本进程运行，运行后 `forget` 删除日志项，不会重复运行。客户端用同一 `input_id` 重试时得到同一项 | 两边：返回同样的错误，但该输入会运行。现在它要等到重启后才运行，或者永不运行 |
| D4 | 去重先于容量检查，ACP 改为与 serve 相同 | 重试应当幂等。队列已满时，重试一个已经接受的输入不应失败 | ACP：队列满时用已排队的 `input_id` 重试 `/queue`，回复已接受，不再报队列已满 |
| D5 | 唤醒失败后在 5 s、30 s、120 s 各重试一次 | 网络等瞬时错误不应让通知一直等到用户下次输入。凭据失效等持续错误不应每 5 s 发起一次失败的模型请求。serve 每次失败会产生一个状态为 `error` 的可见轮次，重试上限为 3 次 | serve：失败后自动重试，此前不重试。ACP：重试从每 5 s 一次、不限次数改为 3 次 |
| D6 | 第一次唤醒检查结束后，恢复项无论结果都开始运行 | 恢复项是用户输入，不应被唤醒失败或预算限制无限期挡住 | serve：唤醒在开始前出错时，恢复项不再等待下一次唤醒检查。ACP：预算阻止唤醒时，恢复项不再无限期等待 |
| D7 | `prepare_wake` 返回 `PROMPT_ACTIVE` 时，1 s 后再检查一次 | 模型切换、fork 等操作直接占用 controller，结束时不通知调度器 | 两边：通知恰好在这类操作期间到达时，不再等待下一个触发事件 |
| D8 | 每次占用或轮次结束后都做唤醒检查，包括压缩 | 现在 serve 在压缩结束后不检查，压缩期间到达的通知要等下一个触发事件 | serve：压缩期间到达的通知在压缩结束后立即处理 |
| D9 | 唤醒轮次是否标为 `recovery` 以 `WakeOperation` 实际是否续跑为准 | 续跑次数用完时，serve 现在仍标为 `recovery`，但该轮次不续跑中断的轮次 | serve：这种唤醒轮次的 `trigger` 从 `recovery` 改为 `task` |

## 覆盖整个轮次的占用状态

controller 的 `Activity`（`crates/controller/src/lifecycle.rs:6-10`，取值 `Idle`、`WakeReserved`、`Active`）按步骤接纳：等待审批决定时，controller 释放接纳（`approval.rs:486-497`），决定之后重新接纳，此时若已被其他操作接纳则返回 `PROMPT_ACTIVE`。serve 的 `SessionActivity::Turn` 和 ACP 的 `PromptActivity` 都覆盖整个轮次，包括审批等待，以此保证一个会话同一时间只有一个轮次。

调度器沿用这个做法：

- 调度器的占用状态覆盖整个轮次，包括审批等待。经过调度器的操作（直接轮次、排队项、唤醒轮次、压缩）在这段时间互斥。这与两个前端现在的行为相同。
- controller 的 `Activity` 不改。直接调用 controller 的操作（模型切换、fork、引导输入）仍按步骤接纳，与现在相同。
- TUI 和 REPL 不创建调度器。它们的内存队列（`crates/tui/src/tui/app/queued_input.rs`、`crates/tui/src/cli/repl.rs` 中的 `approval_queue`）和 TUI 的恢复逻辑（`crates/tui/src/tui/turns.rs:221-262`）不变。

不把整个轮次的占用移入 controller 的 `Activity`，原因是这会改变 TUI、REPL 以及所有直接调用 controller 的路径，超出本次范围。

## 接口

下面是接口草图，名称在实现时可能调整，行为以上表为准。

```rust
// crates/controller/src/turn_scheduler.rs

/// Implemented by a frontend (serve, ACP). The scheduler never calls these
/// methods while it holds its own lock.
pub trait TurnHost: Send + Sync + 'static {
    /// Frontend data kept with each item: serve's `Arc<Turn>`, ACP's `()`.
    type Handle: Clone + Send + Sync + 'static;

    /// Builds the handle for an input read back from the journal.
    fn restored(&self, prompt: &QueuedPrompt) -> Self::Handle;
    /// Runs one queued input to completion on the scheduler's task.
    fn run_queued(&self, item: Queued<Self::Handle>, cancel: CancellationToken)
        -> BoxFuture<'_, RunResult>;
    /// Runs a wake turn admitted by `Controller::prepare_wake`.
    fn run_wake(&self, wake: WakeOperation, cancel: CancellationToken)
        -> BoxFuture<'_, RunResult>;
    /// An item ends without running: cancelled or the session closed.
    fn discarded(&self, handle: Self::Handle, reason: Discard);
    /// Scheduler state changed (serve bumps its status version).
    fn changed(&self);
    /// A wake check or wake turn failed (serve logs `wake_turn_error` unless the turn already logged `turn_error`).
    fn wake_failed(&self, error: &str);
}

pub struct TurnScheduler<H: TurnHost> { /* state, driver task */ }

impl<H: TurnHost> TurnScheduler<H> {
    /// Restores journal inputs and starts the driver task.
    pub fn open(controller: Arc<Controller>, host: Arc<H>, stop: CancellationToken) -> Arc<Self>;
    /// Queues an input, or starts it at once when nothing runs or waits.
    pub fn enqueue(&self, input: QueueRequest<H::Handle>)
        -> Result<Enqueued<H::Handle>, ScheduleError<H::Handle>>;
    /// Claims the session for a turn or compaction the frontend runs itself.
    pub fn claim(&self, request: ClaimRequest<H::Handle>)
        -> Result<Claim<H>, ScheduleError<H::Handle>>;
    /// Waits until nothing runs or waits, then claims (ACP `session/prompt`).
    pub async fn claim_when_idle(&self, request: ClaimRequest<H::Handle>, cancel: &CancellationToken)
        -> Result<Claim<H>, ScheduleError<H::Handle>>;
    pub fn cancel_item(&self, key: &str) -> Result<Option<H::Handle>, JournalError>;
    pub fn cancel_all(&self) -> Result<usize, JournalError>;
    /// Like `cancel_all`, but a journal failure cancels nothing (serve DELETE).
    pub fn cancel_all_or_nothing(&self) -> Result<usize, JournalError>;
    pub fn close(&self);
    pub fn snapshot(&self) -> Snapshot<H::Handle>;
    pub fn changes(&self) -> watch::Receiver<u64>;
    /// Resolves when the driver task has ended (serve's `Server::close` awaits it).
    pub async fn stopped(&self);
}

pub enum ScheduleError<H> {
    Closed,
    Busy,
    QueueFull,
    /// The same input id is waiting, running or finished recently.
    Tracked(H),
    /// The session transcript already holds this input id.
    Delivered,
    /// The journal save failed, so nothing was queued.
    NotPersisted,
    /// The journal outcome is unknown, and the input is queued in memory (D3).
    CommitUnknown(H),
}
```

`Claim<H>` 是 RAII guard，drop 时释放占用并触发一次检查（第 9 条）。`ScheduleError` 取代现在两边对字符串常量 `PROMPT_ACTIVE`、`CLOSED` 的比较（`turn_runner.rs:111-113`、`compact.rs:101`、`local_session.rs:41`）。

### 驱动任务

`TurnScheduler::open` 为每个会话启动一个 tokio 任务。该任务等待第 9 条列出的事件，每次事件后按下面的顺序检查一次：

1. 已关闭：结束任务。
2. 有占用或运行中的轮次：不做任何事。
3. 有恢复项且还没做过第一次唤醒检查：做唤醒检查（第 15 条）。
4. 有等待项：取出队首，在本任务中调用 `TurnHost::run_queued` 运行到结束。
5. 否则：做唤醒检查。`prepare_wake` 返回 `Some(wake)` 时调用 `TurnHost::run_wake` 运行到结束。

排队项和唤醒轮次在驱动任务中依次运行，同一时间最多一个。直接占用在前端自己的任务中运行，驱动任务在占用期间不启动其他轮次。

### 锁规则

- 调度器持有自己的锁时不调用任何 `TurnHost` 方法：先在锁内记下要做的事，释放锁后再调用。
- `TurnHost` 方法不获取前端在调用调度器方法时可能持有的锁。serve 的 `changed` 只更新 `status_changed` 版本号，不获取会话锁。
- 队列日志的写入（`save`、`forget`、`clear`）在调度器锁内进行，与两边现在相同（serve 在会话锁内，`turn_runner.rs:481`，ACP 在槽位锁内，`prompt_slot.rs:166`）。这是阻塞文件 I/O，本次不改，见"不做的事"。

## 迁移后各部分的位置

| 部分 | 迁移后 |
|---|---|
| serve 唤醒循环、`wake_turn`、恢复和 `release_restored`、`start_next`、`spawn_user_turn` | 删除，由调度器和 serve 的 `TurnHost` 实现取代 |
| serve `SessionState` 的 `queue`、`restored`、`inputs` 字段和 `busy`、`busy_for_wake`、`cancel_queue` | 删除。`admission`、`last_turn`、`waiting`、`decided` 保留 |
| serve `SessionActivity::Compacting` | 改为一次占用 |
| serve 的 `Turn`、事件流、SSE、`run_turn`、`wait_for_approval`（含 600 s 超时）、HTTP 错误码、状态、空闲回收、会话删除和归档 | 保留 |
| ACP 本地会话的 `PromptSlot` 用法（队列、`draining`、`waiting`、唤醒占用）、唤醒循环、`wake_turn`、恢复任务 | 删除，由调度器和 ACP 的 `TurnHost` 实现取代 |
| ACP attach 模式的 follow-up 接纳（`prompt_slot.rs:300-352`） | 保留。attach 模式把输入转发给 serve，排队由 serve 的调度器处理。`prompt_slot.rs` 缩减为 attach 模式使用的部分 |
| ACP 的 JSON-RPC、`session/update` 映射、`session/request_permission`、wake reply 监听 | 保留 |

估计代码量：serve 删除约 300 行，ACP 删除约 350 行，controller 新增约 500 行非测试代码和约 600 行测试代码。实际数字在每个阶段的 commit 中记录。

## 实现阶段

每个阶段在本地分支上一个 commit，完成后合并到本地 main。代码由子代理按精确说明编写，主会话审查 diff。

1. **controller 模块。** 新增 `turn_scheduler` 和 `WakeOperation::resumes_interrupted_turn`，用一个测试用 `TurnHost` 实现做单元测试。不改前端。
2. **serve 迁移。** 改 `turn_runner.rs`、`session_activity.rs`、`compact.rs`、`turn_routes.rs`、`registry.rs`、`status.rs`、`middleware.rs`、`lib.rs`。
3. **ACP 本地会话迁移。** 改 `prompt_slot.rs`、`local_session.rs`、`session_lifecycle.rs`、`dispatcher.rs`、`prompt_turns.rs`、`lib.rs`。
4. **文档和 CHANGELOG。** 见下面两节。

阶段 2 和 3 改不同 crate，可以在两个 worktree 中并行，阶段 1 合并后开始。

## 测试计划

### 阶段 1：调度器单元测试

用测试用 `TurnHost` 记录调用顺序，用 tokio 的暂停时钟（`tokio::time::pause`）测重试时间，用 `Inbox::set_persist`（`crates/core/src/inbox.rs:263`）注入日志写入失败和结果不确定。每条"统一"和"一致"规则至少一个测试：

- 先进先出，恢复项在队首且保持日志顺序。
- 上限计入恢复项，恢复本身不受上限限制（日志中 20 项全部恢复）。
- 空闲时排队的输入立即开始且不写日志。
- 日志写入失败时不排队，结果不确定时排队并返回 `CommitUnknown`。
- 重复 `input_id` 返回已有项，队列满时也是。会话记录已有时返回 `Delivered`。
- `cancel_item` 和 `cancel_all` 在日志失败时内存不变，`cancel_all` 仍取消运行中的轮次。
- `close` 后日志保留，等待项以 `Discard::Closed` 结束。
- 每种占用结束后都做唤醒检查，包括压缩。
- 唤醒失败后在 5 s、30 s、120 s 重试，第 4 次不重试，外部触发后计数清零。
- `PROMPT_ACTIVE` 后 1 s 再检查。
- 恢复项在第一次唤醒检查后放行：唤醒运行完成、没有通知、预算阻止、开始前出错四种情况各一个测试。
- `claim_when_idle` 等待等待项和唤醒轮次结束，取消时返回。
- `resumes_interrupted_turn` 在续跑次数用完时返回 false。

### 阶段 2：serve

- 现有测试全部通过：`crates/http-server/src/tests/` 下的 `queue_cases.rs`、`wake_cases.rs`、`sessions_cases.rs`、`session_activity_cases.rs`、`queue_provenance_cases.rs`、`permanent_delete_cases.rs`、`approval_cases.rs`、`status_cases.rs`。因 D2 改变预期的测试逐个列在 commit 说明中。
- 新增：压缩结束后处理压缩期间到达的通知（D8），唤醒开始前出错时恢复项照常运行（D6），唤醒失败后的重试（D5），续跑次数用完时 `trigger` 不是 `recovery`（第 11 条），写日志结果不确定时轮次运行（D3）。

### 阶段 3：ACP

现在 ACP 没有以下测试，本阶段补上：

- `session/load` 恢复排队输入并按顺序运行。
- 预算阻止唤醒时恢复项照常运行（D6）。
- 日志中超过 16 项时全部恢复（D2）。
- `session/cancel` 在日志清除失败时保留队列。
- 唤醒轮次中的审批被拒绝。
- 两个排队项按顺序运行。
- 两个排队项之间收到的 prompt 等待后运行（D1）。
- 队列满时重复 `input_id` 回复已接受（D4）。

`prompt_slot_tests.rs` 中只测试本地会话队列的用例移到调度器测试，attach 模式的用例保留。

### 合并后

- 每个阶段记录迁移前后各 crate 的测试数，删除的测试必须在调度器测试中有对应项。
- 在合并后的 main 上跑一次全量测试（`cargo test --workspace --all-features`）和 clippy（现有 6 处警告，不得新增）。

## CHANGELOG（`Unreleased`）草稿

- `otto serve`：`GET /v1/status` 的 `queued` 包含重启后恢复、尚未运行的排队轮次。有恢复项时，新排队轮次的上限 16 也计入它们。
- `otto serve`：唤醒轮次失败后在 5 s、30 s、120 s 各自动重试一次。此前只在下一个通知或用户轮次结束时重试。
- `otto serve`：压缩期间到达的子代理通知在压缩结束后立即处理。
- `otto serve`：恢复的排队轮次不再因唤醒轮次在开始前出错而继续等待。
- `otto serve`：只有确实续跑中断轮次的唤醒轮次标为 `recovery`。
- ACP：恢复的排队 prompt 在唤醒被 token 预算阻止时照常运行。此前它们一直等待。
- ACP：日志中超过 16 个排队 prompt 时全部恢复。此前超出部分只在日志中保留、不运行。
- ACP：唤醒轮次失败后最多重试 3 次（5 s、30 s、120 s）。此前每 5 s 重试一次、不限次数。
- ACP：在两个排队 prompt 之间发送的 prompt 等待队列处理完后运行。此前返回 "a prompt is already running"。
- ACP：队列已满时，用已排队的 `input_id` 重试 `/queue` 回复已接受。
- serve 和 ACP：排队输入写入日志的结果不确定时，输入仍在本进程运行，仍返回原来的错误。此前它只在重启后运行，或者不运行。

## 要更新的文档

- `docs/manual/servers-and-connectors.md` 的 "Turn queue"：上限计数、恢复、重试。
- `docs/manual/http-api.md`：`GET /v1/status` 的 `queued`。
- `docs/manual/acp.md` 第 76-90 行（`/queue`、取消）和第 136-152 行（唤醒轮次）。
- `docs/manual/sessions.md` 的 "Queued prompts"。
- `docs/manual/limits.md` 中与唤醒轮次重试相关的部分。
- `docs/development/architecture.md` 的 "Lifecycle and frontend contracts"：加入调度器，并改正 `Compacting(token)` 与代码 `Compacting{generation, cancel}` 不符之处（迁移后该状态删除）。
- `docs/development/contracts.md`：新增 "Turn scheduling contract" 一节，写明本文的规则。
- `docs/code-organization.md`：otto-controller 拥有 `turn_scheduler`。
- `crates/controller/README.md`、`crates/http-server/README.md`、`crates/acp/README.md`。

## 风险

1. **死锁。** serve 在持有会话锁时调用调度器方法，若 `TurnHost::changed` 也获取会话锁，标准库 `Mutex` 不可重入，会死锁。由"锁规则"一节的两条规则防止，阶段 2 的审查逐个检查 `TurnHost` 方法。
2. **事件顺序。** serve 现在为每个用户轮次启动一个任务（`turn_runner.rs:604`），并在结束时通知唤醒循环（`turn_runner.rs:624`）。迁移后排队轮次在驱动任务中运行，依赖 `turn_started`、`turn_finished` 日志和 SSE 帧顺序的测试可能需要调整。
3. **栈大小。** `run_with_channel` 的 future 很大，controller 已经为此装箱（`approval.rs:459-463`，测试栈从 2.2 MB 降到 1.03 MB）。驱动任务内联运行轮次时，`TurnHost` 方法返回装箱的 future，避免驱动任务的 future 变大。
4. **ACP 本地和 attach 分开。** 迁移后本地会话用调度器，attach 模式用缩减后的 `PromptSlot`，两套接纳逻辑并存于 otto-acp。attach 模式的排队由 serve 的调度器处理，所以两套逻辑的规则仍一致。

## 不做的事

- TUI 和 REPL 迁移到调度器。
- 审批等待的统一（600 s 超时、审批被取代时的 200 ms 轮询，serve `turn_runner.rs:366-379`，ACP `approval.rs:21-117`）。另行设计。
- 把覆盖整个轮次的占用移入 controller 的 `Activity`。
- 把队列日志的写入移出锁。
