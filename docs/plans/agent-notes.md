# 计划：留言（Agent 发来的、不需要回答的消息）

> 需求：`docs/specs/agent-notes.md`（决策编号 D1–D23、E1–E8、N1–N16 均指其 §3；本计划的 P1–P4 对应需求 §8 的 ①–④，P1 再分 a / b / c，与需求里的编号无关）。状态：2026-11-28 起草；需求设计已由用户通过（需求 §10 第 5 轮），评审计划时又定了静音、回复模式、关窗＝已读、字段名 `async`（第 6、7 轮），计划本身第 8 轮通过。委派出去的实现任务每次派发前先问用户。
> 工作方式：主工作树（`main`），每一期单独验收、单独提交（D23）。
> 文件名、函数名是起草时读代码得出的；开工时以代码为准，差异记在文末「实施记录」。

## 1. 方案摘要（脱离需求文档也能读懂）

### 1.1 做什么

Agent 用 `AskHuman --async "<message>"`（MCP：`ask` 带 `async: true`）发一条**留言**：Daemon 把它持久保存、立刻给 Agent 一个回执，Agent 接着干活；弹窗和手机上出现一张标着「留言 · 无需回复」的卡。用户点「已收到」就收起；有疑问就在卡里回复（也可以选字加附注、加图片和文件），回复作为**插话**送到 Agent。IM 渠道只有「已收到」。Cursor 的待阅汇报在第四期并入留言。

### 1.2 一条留言走完的路

| 步骤 | 发生什么 | 落点 |
|---|---|---|
| 发出 | CLI / MCP 发一个带 `async` 的请求。线上形态是回退形态：一个题干为空的问题 + 唯一选项「已收到」+ `select_only` + `single`，所以旧 Daemon 把它当普通的单选项提问（E2、E3） | `cli/args.rs`、`cli/mod.rs`、`mcp/ask.rs`、`ipc/mod.rs`、`models.rs` |
| 接收 | Daemon 在离开 / 静音的判断（`away::judge_task`）之后接收：离开模式放行（N2），静音仍然拦下（§1.5）；存成 owned 请求 `note/<id>`，立刻回执 `[async_message_delivered]`；不进 `ask_dedup`（N12） | 新 `daemon/runtime/notes.rs`（由 `cursor_reports.rs` 泛化）；接收点在 `daemon/runtime/mod.rs` 的 `handle_submit_recoverable`，紧挨着现在 `cursor_reports::intercept` 的位置 |
| 呈现 | 受理保存时预留登记序号（记在留言的持久记录里，重试与重启后不变，回执随后才返回），并马上把留言作为一个普通请求交给弹窗、手机、IM；维护循环（每 2 秒）补做失败的与重启后的；弹窗与手机认识 `async`，画成留言卡 | `notes::intercept`、`RequestRegistry::reserve_sequence`、`live_update::present_owned`、`notes::maintain`、`daemon/request.rs`、各渠道 |
| 处理 | 没有内容 = 「已收到」（点按钮，或关窗，§5.4）：决定记为已确认，Agent 什么都收不到。有内容 = 回复：先投递（§1.3），投递成功才记决定；投递被拒绝，卡片留着，用户可以重试 | 新 `notes::route_reply`，弹窗与 iOS 网关的提交入口调用 |
| 收尾 | 决定落库 → 历史条目（带「留言」标签与送达方式，N3）→ owned 记录完成 | `Coordinator::try_submit_inner`、`record_history`、`maintain()` |

### 1.3 回复的四条路（D17–D21、N8–N13）

| 会话此刻 | 路 | Agent 读到的 | 落点 |
|---|---|---|---|
| 在工作 | 追加进插话队列，下一次调用工具前送达 | `[USER INTERJECTION]` 包装；每条回复一组 `<in_reply_to>` / `<user_message>` / `<user_annotations>` / `<attachments>` | `InterjectStore::append`（已有）、`prompts::interject_text` |
| 正卡在另一个 AskHuman 请求上（含 What's next） | 同样先追加进队列；那个请求被回答时队列被取走、并进它的答案，不再等下一次调用工具（D19，对**所有来源的插话**生效） | 答案里的 `[user_interjection]` 区块；JSON 的 `user_interjections` | 新的 Coordinator 钩子（§3）、`output::aggregate_output` / `render_json` |
| 已空闲 / 已结束，有续聊通道 | 客户端先弹唤醒确认；确认后经原生通道发出、开启新的一轮；Daemon 发送时再核对（D21） | 原生通道各自的包装，内容是同一组标签 | `agent_control::send_with`（控制台与手机给空闲会话发消息用的那条）；没有 `wake` 标志时拒绝 `needsWake` |
| 已结束 / 没有通道 | 回复框、附注与附件入口停用（D8）；Daemon 兜底拒绝 | — | `agent_control::can_send_with` |

没有第五条路：不在用户没确认的情况下开启新的一轮（D17）。

### 1.4 协议与兼容

- 新增的线上字段都是带默认值的可选字段，不 +1：`TaskRequest.async`、`AskRequest.async`、`ChannelResult.interjections`、弹窗载荷与手机 `AskView` 的 `async` 与回复模式、历史条目的 `async` 与送达方式、`Caps.notes`、弹窗 `ClientMsg::Answer` 与手机 `AnswerSubmit` 上的 `wake`。Rust 里 `async` 是关键字，这个字段写成 `r#async`，serde 序列化出来仍是 `async`（开工时用一个序列化往返的测试钉住）；只在 Rust 内部流转、不上线的结构（`AskArgs`、`AskFacts`）用 `is_async`。`PROTOCOL_VERSION` 与 iOS `PROTO` 不动（E3）。**不新增任何 `ClientMsg` / `ServerMsg` 变体**；碰到非加不可的地方停下来问用户（那要 +1）。
- 恢复存储：不改 SQLite 结构、不动 `SCHEMA_VERSION`（E4）。`async = false` 时 `TaskRequest` 的序列化逐字节不变，`recovery/fixtures/` 不动。要新增列或表就停下来问用户。
- 结果文本由 Daemon 渲染，CLI 原样打印（`app::render_result` → `ServerMsg::Final`），所以并进答案不需要新的 CLI 能力位，旧 CLI 也读得到 `[user_interjection]`。

### 1.5 需求没写、计划阶段补的默认（都已由用户确认）

- **字段名**（用户定，N16）：线上与 Rust 里叫 `async`，和 `--async`、MCP 的 `async: true` 同名；不叫早稿的 `note`（`note` 已经是附注正文的字段名，`annotations.rs`、iOS 的 `NotesPage`）。前端列表里的类型名与界面文案仍叫「note / 留言」。Swift 里若编译器不接受裸的 `async`，写成带反引号的 `` `async` ``，线上名不变。
- **静音**（用户定，N14）：需求只写了离开模式放行（N2）。「本会话不再使用」仍然拦下留言，Agent 收到静音回复——静音胜过离开与一切（`special-replies.md` N1）。
- **回复模式的新鲜度**（用户定，E7）：模式随请求给出，用户激活这张卡时重算，提交时 Daemon 再核对（D21）；不新增 IPC 变体来主动推送（E6 的「变化时更新」改成这个）。做法见 §5.3。
- **关窗就算已读**（用户定，N5）：关掉弹窗窗口，窗口里的留言都算点过「已收到」。因此留言不需要「收起」标记，也不碰 `owned()` 的重新呈现。落地细节见 §5.4（N15）。
- **关窗的落地细节**（用户定，N15）：窗口里所有留言（含没点开的）一并算已读；只有留言、没有写了一半的回复时不弹对话框；有别的请求或有草稿时沿用现有的关闭对话框；手机仍然点「已收到」才算。
- **「已收到」与回复的区分**（用户定，E8）看内容、不比对选项文字：没有文字、图片、文件、附注就是确认。选项文字随语言变，比对它会出错。

## 2. 阶段

| 阶段 | 内容 | 验证 |
|---|---|---|
| P1a | 统一插话（D19、D20、N9）：并进答案的钩子、结果与渲染、回看；队列条目多一个可选的回复上下文 | `cargo test`、`cargo clippy`、`cargo fmt --check` |
| P1b | 留言的 Rust 通路：`async` 数据、CLI 开关、接收与持久、呈现与豁免、回复模式、回复路由与投递、历史（`--agent-help` 与 MCP 暂不公开，见 §4.2） | 同上；安装后手动 `AskHuman --async` 在真实弹窗里以回退形态出现、能点掉 |
| P1c | 弹窗：列表、标题计数、小窗、留言卡、主按钮三态、唤醒确认、附注、关窗、中英文案；最后一步把 `--agent-help`、`--help` 与 MCP `async` 对 Agent 公开（§5.7） | `vitest`、`vue-tsc`、浏览器里点真实组件、安装后在真实弹窗里点 |
| P2 | iOS：网关与 `Caps.notes`、Swift 协议与引擎、收件箱行、留言页、底栏、唤醒提示框 | `cargo test`（`ios::`）、`swift test`、`xcodebuild test`（英文与 zh-Hans）、真实 daemon 端到端、iPhone SE 宽度 |
| P3 | IM：四个渠道的卡片在空题干 + 单选项下显示正常，标题与「已收到」措辞整理 | 各渠道现有测试 + 新增卡片测试；真实渠道发一条要用户同意 |
| P4 | Cursor 待阅汇报迁到留言（D22）；`away-completion-guidance.md` §9 改写 | `cargo test`；旧汇报仍能读 |

顺序 P1a → P1b → P1c → P2 / P3 → P4；P2 与 P3 互不依赖。P1a 不依赖留言，也会改变今天所有插话的行为（见 §3），所以单独提交、单独说明。

## 3. P1a：统一插话（D19、D20、N8、N9、N13）

目标：队列里有插话、而 Agent 正等着一个 AskHuman 请求（提问或 What's next）的答案时，插话随这个答案送达并从队列拿掉，不再等它下一次调用工具。对所有来源的插话一样（弹窗 composer、手机、IM、快捷插话）。

### 3.1 钩子与结果

- `Coordinator`（`app/coordinator.rs`）里没有 `ServerState.interject`，所以由 Daemon 注入一个「待并入插话来源」（trait object，写法同 `set_directive`）。`RequestRegistry::create_ask` 拿不到 `ServerState`，不在那里注；在 `daemon/runtime/` 里创建请求的调用处注入（`daemon/runtime/mod.rs` 约 L3299 的 `create_recoverable`）。**只给走恢复的请求注入**（`ClientMsg::Recover` 通道，新版 CLI 与 MCP 的提问；Daemon 重启后重放的决定靠它按 id 移除队列条目），**不给 `create_escalated` 注**：没有存盘决定的请求（旧版 CLI 经 `ClientMsg::Submit`、恢复通道用不了时、`--development` 中继提问、失败卡）里，先取走插话再把答案写给调用方，卡在中间崩溃或调用方断开就会丢话，所以这一类照旧留队，等下一次 hook 轮询（今天的行为）。2026-11-29 实施中 Worker 发现这一缺口，用户同意这样处理。只给 **AskHuman 提问与 What's next** 设置；权限确认、Stop 确认、带 `native_request_id` 的原生请求、带 `askUserQuestion` 的 Claude 接管请求、留言本身都不设（N9：这些答案是交给 hook 或原生通道的决定，不读文字）。
- `try_submit_inner` 里，仅对 `ChannelAction::Send`、`request.recovery` 有值且 `!persisted`：**先取快照、不取走** → 写进 `result.interjections` → 随决定落库（`decide_with_receipt`；`decision.answer` 已经带着，`restore_answer` 重放时 `persisted = true`，直接用落库的那份）→ `terminal.try_set` 成功后，按条目 id 从队列移除并持久化。重放时也按 id 移除，且幂等。结果：崩溃发生在任何两步之间，一条插话要么并进了答案、要么还留在队列里，不会两处都没有（丢话）；极窄窗口里的重复（崩溃落在「决定落库」与「按 id 移除」之间，或同一会话的另一个 hook 恰好在取快照与移除之间把条目取走了）若无法排除，写进实施记录。
- **移除之后的副作用与 hook 消费一致**（`daemon/runtime/mod.rs::answer_interject_poll` 的 `PollOutcome::Message` 分支）：`state.interject.persist()`、`broadcast_agents_state`（`pendingInterject` 徽标）、`spawn_read_receipts`（`daemon/runtime/inbound.rs`：给 IM `/msg` 的来源渠道回「已阅读」，手机走 `interject_consumed`）。这些在 Daemon 一侧的来源实现里做（它拿得到 `ServerState`），不放进 `app/` 的 Coordinator。`receipt_channels` 是按会话的一张表，不按条目；队列被取空时整张取走，只取走一部分（取快照之后又有新条目追加）时留着，等剩下的被消费。
- `ChannelResult` 加 `interjections: Vec<Interjection>`（`#[serde(default, skip_serializing_if = "Vec::is_empty")]`）；`Interjection { in_reply_to, message, annotations, attachments }`，`in_reply_to` 对普通插话为空。

### 3.2 队列

`agents/interject.rs`：`InterjectEntry` 加 `id`、可选的 `reply`（`in_reply_to` + 附注）；`Persisted`（`interject.json`）按现有的「与 `sessions` 按下标对齐」的写法多存 `ids` 与 `replies`，都带 `#[serde(default)]`，旧文件读得进来；旧条目没有 id，读入时补一个，这样并进答案之后按 id 移除对它们同样有效。`append` 已存在（N8 用它）。`submit`（弹窗 composer 的整体覆盖）只替换普通条目、留着回复条目（N8 的目的就是不丢话）；`clear`（撤回）清空全部；composer 预填只含普通条目。开工前先读 `agent-interject.md` 与 composer 的现有行为确认这三条没有冲突，有冲突记实施记录并回来商量。

### 3.3 排版与输出

- `prompts::interject_text` 改成接受条目列表：每条一组标签，普通条目沿用今天的 `<user_message>`（+ `<attachments>`），回复条目前面加 `<in_reply_to>`、后面加 `<user_annotations>`；包装的首句与末句只写一次。`interject_deny_reason`（拦截工具调用）与 `interject_injection`（Antigravity `PreInvocation`）共用。文案以需求 §4.4 为准；Agent 读到的最终措辞落到代码前先给复核者过目。
- `cli/output.rs` 的 `aggregate_output` 加 `interjections` 参数，`render_json` 加顶层 `user_interjections`（没有时不出现）；`[user_interjection]` 区块写在答案正文与附注之后，被回复留言的开头放在区块第一行的 `>` 引用里（N10、N11、N13）；离开 / 静音指令带来的 `[status]` 说明仍在最后，和它跟在 `[user_annotations]` 之后的顺序一样。同文件的 `whats_next_reply` 同样把并入的插话接在回复文本后；选了「结束」又带着并入的插话：不批准结束，只把话交给 Agent——它对附注已经有这个判断（`End` 带附注变 `NotesOnly`，`message-annotations.md` D5），插话走同一处。
- 引用的取法（N11）：留言正文前 200 个字符，换行与连续空白压成一个空格，超出处用「…」。写成一个函数，P1b 的投递也用它。
- 附注沿用 `annotations.rs` 的清洗与 300 字缩短规则（N13）。

### 3.4 回看

`agents/transcript_full.rs::parse_askhuman_answer` 认识 `[user_interjection]`，否则它的文字会被算进前一个区块；`export/transcript_md.rs`、`transcript_html.rs` 与控制台对话记录里答案区块的渲染，先看 `[user_annotations]` 在这些地方怎么处理，照做。

### 3.5 测试

钩子只对提问与 What's next 生效、对权限 / Stop / 原生请求 / 留言不生效；没有恢复上下文（没有存盘决定）的请求不取快照、不移除、结果里没有 `interjections`；并进后队列清空、没并进时队列原样；移除之后的副作用（落盘、徽标广播、「已阅读」回执）；崩溃重放不丢不重（落库后、移除前中断）；旧 `interject.json`（没有 `ids`）读入后条目有 id；`submit` 不冲掉回复条目；文本与 JSON 两种输出（含只有附注、没有文字的条目）；What's next「结束」+ 插话不批准结束；`transcript_full` 的区块切分；旧 `interject.json` 能读。

## 4. P1b：留言的 Rust 通路

### 4.1 数据

`ipc/mod.rs::TaskRequest`、`models.rs::AskRequest` 加 `r#async: bool`（`#[serde(default, skip_serializing_if = "std::ops::Not::not")]`，线上名 `async`；测试里断言序列化出来的键是 `async`、为 false 时不出现）。动 `ipc/mod.rs` 之前先读 `docs/overview.md`「IPC 协议号」。`ClientMsg::Answer`（弹窗 → Daemon）与手机的 `AnswerSubmit` 加可选 `wake: bool`（用户确认唤醒后置位）。历史条目加 `async` 与送达方式（插话 / 并进答案 / 唤醒 / 无），都是可选字段。

### 4.2 CLI 与 MCP

- `cli/args.rs::parse_ask`：`AskArgs` 加 `is_async`；消息来自位置参数或 `--stdin`，可带 `-f`；与 `-q`、`-o`、`--select-only`、`--single`、`--output`、`--whats-next`、`--escalate` 同用时报错（写法同 `--whats-next` 的 `cli.whatsNextConflict`，加一条中英文案 `cli.asyncConflict`）。`cli/mod.rs` 约 L764 组装 `TaskRequest` 的地方按回退形态组装（题干为空 + 唯一选项「已收到」+ `select_only` + `single` + `async`），收到回执就退出 0 并打印。
- `prompts.rs`：回执常量 `[async_message_delivered]` 与文本（N1，英文）。
- **不在 P1b 对 Agent 公开**：`--agent-help` 的小节、`--help` 里的一行、MCP `ask` 的 `async` 参数与描述都放到 P1c 的最后一步（§5.7）。它们一露面，各处的 Agent 就会开始发留言，而 P1b 装机后弹窗里的留言还只是回退形态的单选项卡。P1b 里 `--async` 只是个没有文档的开关，供测试与手动验证用。（2026-11-29 已公开，见 §5.7 与 §14「公开前的收尾」。）

### 4.3 接收与持久

新 `daemon/runtime/notes.rs`，把 `cursor_reports.rs` 的「接收 → owned 持久 → 维护循环呈现」泛化：`PREFIX = "note/"`、`is_note(id)`、`intercept`（`task.r#async` 且 `native_request_id` 为空；先 `store.owned(key, task)` 落盘再回执，回执里的 id 取 `context.id`，CLI 重连或恢复拿到的是同一个回执）、`maintain()`（`daemon/runtime/mod.rs` 约 L1226 的维护循环里照 `cursor_reports::maintain` 的位置加一行）、`saved_receipt` 的对应物（恢复时直接回执，不重复建卡）。呈现用的任务带 `native_request_id = "note/<id>"`，所以它不会再被 `intercept` 拦、也不算 `is_agent_ask`。

**回执的写法**：不用 `finish_auto_reply`——它会记一条 away / mute 的自动回复历史、动离开模式的计数，`auto_reply_output` 还会套一层 `[status]`，三样对留言都不对。接收点另写一个只发 `Accepted` + `Final { stdout: <回执原文>, exit_code: 0 }` 的小函数；回执原文就是需求 §4.4 的那段（以 `[async_message_delivered]` 开头），不套 `[status]`、没有 JSON 形态（`--async` 与 `--output` 互斥）；接收时不记历史——留言的历史条目在它被处理完成时由 `Coordinator::record_history` 记（§4.6、N3）。静音下的 `Reply` 才是真的自动回复，仍走 `finish_auto_reply`。

离开模式与静音：`daemon/away.rs` 的 `judge`（`AskFacts` 加 `is_async`）里，留言在离开模式一律 `Deliver`（不计数、不装饰升级理由），在静音下照常 `Reply` 静音回复。

### 4.4 呈现与豁免（容易漏的一类，逐处核对）

留言卡是 Daemon 替 Agent 持有的请求，Agent 并没有在等它。下面每一处都按 `failure::is_card_id` / `cursor_reports::is_report` 现有的排除点逐个看，需要就把留言排除：

- `marks_session_working` 与 `handle_submit_recoverable` 里刷新会话的 `match`（约 L3018、L3135）：留言卡不能把会话标成「工作中」或刷新活动。**接收那一次** `--async` 调用本身照常算活动（Agent 刚刚调用过工具）。
- `daemon/request.rs` 的 `RequestEntry::held`（Daemon 替用户持有、没有调用方在等的卡片，今天只有 Agent 失败卡用）：留言卡也登记成 `held`，否则它每挂一天，排空与换新就多等一天（`active_count`），还会给会话套上「工作中兜底超时」的豁免（`in_flight_agent_pids` / `in_flight_agent_session_ids`）。核对 `active_count`、`escalated_waiting` 与这两个 `in_flight_*` 对 `held` 的现有排除对留言都成立。
- `daemon/request.rs` 的 `RequestRegistry::waiting_for_session`、`in_flight_agent_requests`（`waitingRequestId` / `waitingPreview`）以及其它读 `entry.agent_session_id` 的地方。这几处**不按 `held` 排除**（失败卡就是要让会话显示「等你」），所以要单独把留言排除。**不排除，留言会挡住自己的唤醒**：`agent_control::send_with` 在 `waiting_for_session` 为真时拒绝 `stateChanged`；控制台与手机也会把 Agent 显示成「等你回答」（`ios_agents` 里的 `waiting` 状态）。D19 找「卡在别的请求上」时也不能把留言算进去。
- `ask_dedup`（N12）：接收在它之前，呈现用的任务带 `native_request_id`，核对它确实不进去。
- `daemon/request.rs::create_ask`（约 L568–590）：`quick_reply = away::is_agent_ask(&task)` 对呈现用的留言任务是假的（它带 `native_request_id`），`annotatable = quick_reply && !select_only` 因此也是假，快捷回复（`quick_replies_for`）也为空。留言的 `annotatable` 原先单列为「回复模式不是停用时为真」，2026-11-29 改为一律不标（§14「公开前的收尾」）：回退形态上标着它，旧弹窗、旧手机会在上面写附注。
- 关窗（§1.5、§5.4）：关窗是**提交「已收到」**，不是取消，所以 Daemon 这一侧没有特殊处理，也**不要改 `owned()`**：`owned()` 对「Waiting 且调用已被取消」会换一个新调用，今天待阅汇报被取消后两秒内重新呈现就是它；窗口崩溃或被强行结束而没来得及提交的留言，照这个行为重新呈现是对的。

### 4.5 回复模式

`notes::reply_mode(state, request) -> ReplyMode { Interject, Wake, Off }`：找不到会话 → `Off`；会话在工作或正卡在别的请求上，且 `agent_control::can_send_with(..).ok` → `Interject`；会话空闲 / 已结束且 `can_send_with(..).ok` → `Wake`；其余 → `Off`（附注、附件入口一并停用，D8）。随请求发给客户端（弹窗载荷、手机 `AskView` 的可选字段），客户端只负责画。

### 4.6 回复路由与投递

`notes::route_reply(state, request, &result, wake) -> Result<Route, Reject>`，异步，在提交入口调用 `try_submit_*` **之前**调用：弹窗是 `daemon/runtime/inbox.rs` 处理 `ClientMsg::Answer` 的地方（约 L957，`Answer` 加可选 `wake: bool`）；手机是 `ios/gateway/requests.rs::on_answer_submit`（约 L918，在 `try_answer` 之前）。IM 渠道（`channels/conversation.rs` 等）只会选「已收到」，不经过它：

1. 没有内容 → `Route::Ack`，不投递。
2. 有内容：按 §4.5 取当下模式。`Interject`：`InterjectStore::append`（条目带 `reply`）→ `Route::Queued`；`Wake`：必须 `wake` 为真，否则 `Reject::NeedsWake`；有 `wake` 就用 `agent_control::send_with` 发出（首次使用 `note-reply/<request_id>`，原生通道明确拒绝后再次确认才使用下一尝试的键；文字是一组 `<in_reply_to>` / `<user_message>` / `<user_annotations>` / `<attachments>` 加各通道现有的包装）→ `Route::Woken`；`Off` → `Reject::Unavailable`。
3. 竞态（D21）：客户端以为「唤醒」、实际 Agent 已在工作 → 按 `Interject` 送达，不开新一轮；客户端以为「插话」、实际已空闲 → `NeedsWake`，客户端补确认。
4. 发送被原生通道拒绝或结果未知 → 拒绝，卡片留着；错误文字复用 `agent_control::message_refusal` / `message_unknown`（已有的中英文案）。

`Ok` 才去 `try_submit_*` 记决定，历史里记下 `Route`；`Err` 经弹窗的 `PopupSubmissionAck.error`（字符串，约定码 `needsWake`、`unavailable`，其余是人读的文字）与手机的回答拒绝回到客户端，不新增变体。已知窗口：投递之后、记决定之前崩溃，用户可能再回复一次（重复，不丢）；唤醒靠 `message_id` 幂等。

### 4.7 测试

`--async` 解析与互斥；回执文本；接收后 Daemon 重启仍能呈现、恢复时回执不变；静音拦下、离开放行；会话刷新与 `waiting_for_session` 对留言的豁免（含「留言挂着时唤醒仍能发出」）；`held` 对排空与兜底超时的效果；回复模式在各种会话状态下的取值；四条路各自的排版与队列结果；`NeedsWake` 竞态两个方向；`async=false` 时序列化与恢复夹具逐字节不变，`async=true` 序列化出来的键是 `async`。

### 4.8 线上约定（Rust 一侧与前端并行实现时共用）

弹窗前端（P1c）可以和 Rust 通路（P1b）同时做，靠这一节对齐；两边都按它写测试，字段名与取值不得各自发挥：

- 弹窗拿到的请求（`models::AskRequest` → 前端 `src/lib/types.ts` 的同名类型）：`async: boolean`（线上名就是 `async`，为 false 时不出现）、`replyMode: "interject" | "wake" | "off"`（只有 `async` 为真的请求才带；老 Daemon 既不带 `async` 也不带它，弹窗里就是一张普通的单选项提问，不用特殊处理；`async` 为真而没有 `replyMode` 时前端按 `off` 处理）。
- 回复模式的刷新：`ServerMsg::AgentResolved` 加可选字段 `replyMode`（取值同上，只对留言请求出现）；前端经现有的 `popupAgentResolved(requestId)` 与 `agent-resolved` 事件拿到，用户激活这张卡时 Daemon 重算后重发。
- 回答：`ClientMsg::Answer` 加 `wake: boolean`（缺省 false）；弹窗宿主的 Tauri 命令 `submit_popup` 与 `lib/ipc.ts::submitPopup` 加可选参数 `wake`，只有用户在唤醒确认框里确认后才为真。
- 拒绝：`PopupSubmissionAck.error` 里的约定码 `needsWake`（回复模式已变成需要唤醒，前端补确认框）与 `unavailable`（现在没法回复，卡片留着），其余是人读的文字；前端按这两个字符串精确匹配。
- 留言的「已收到」：提交时选中唯一选项、没有文字——与今天任何单选项提问的提交一样，Daemon 一侧靠「没有内容」认出它（§1.5）。

## 5. P1c：弹窗

### 5.1 列表、计数与小窗（D15、D16、N6）

`src/views/popup/inboxQueue.ts` 的 `inboxKind` 在 `async` 为真时给出「note」；`InboxSidebar.vue` 的行标签（和「权限」「结束确认」同一位置）、没有「稍后」标记、标题「待答 N · 留言 M」（只有留言时「留言 M」）；小窗的圆点数字只数待答，只剩留言时标题叫「留言」、数字是留言条数。托盘 / Dock 角标的计数在 Rust 一侧（`app/tray_menu.rs`、`popup_inbox.rs`），核对它数的是请求而不是类型，留言默认已算进去（N6），不要改成只数待答。

### 5.2 留言卡（D14、D6–D8、N4、N7）

`usePopupCore.ts` 的留言模式：隐藏题干与唯一选项、放开回复框与附件、页脚只有一个主按钮（有附注时多一个「附注 N」，位置按 `replyMenu.css` 的 `order` 排，原型里 `.an-anchor { order: 3 }` 就是这么解决的）。主按钮三态：空 →「已收到」（提交时选中唯一选项，兼容旧 Daemon）；有文字 / 图片 / 文件 / 附注 →「插话」；回复模式是 `Wake` 且有内容 →「唤醒」，点它先弹确认（标题「重新唤醒 Agent？」、正文「它这一轮已经结束了。发送后会开启新的一轮。」、按钮 [取消] [唤醒并发送]），确认后带 `wake` 提交；提交被拒 `needsWake` 时也走这条确认。回复模式 `Off`：回复框、附注、附件入口置灰，按钮仍是「已收到」，不写原因。附注入口沿用现有的 `annotatable` 机制，不另写。**界面细节对着 `docs/assets/agent-notes/popup-card.jpg` 与 `src/prototype/` 里的原型核对；不要加原型里没有的说明文字。**

### 5.3 回复模式的新鲜度

载荷里带初始模式。用户激活这张卡时（现有的 `PopupFocused` 一类信号）Daemon 重算，经现有的 `AgentResolved` 帧补一个可选字段推给弹窗；提交时 Daemon 再核对（§4.6）。不新增 `ServerMsg` 变体。如果读代码发现做不到，或会变成补丁，停下来问用户（走新变体要 +1）。

### 5.4 关窗就算已读（N5、N15）

窗口的关闭请求走 `app/mod.rs` 的 `CloseRequested` → 事件 `popup-inbox-close` → `PopupInboxView.vue::openClose`（今天它总是弹「如何处理等待回答的请求？」，选了取消才取消）。没有 `Inbox` 状态时的旧路径（`popup-close-requested`）收不到留言，不改；开工时核对一遍这个判断。

- 窗口里只有留言，且没有哪条写了一半的回复（`drafts` 里没有）：不弹对话框；对每条留言提交与点「已收到」同样的内容（`lib/ipc.ts` 的 `submitPopup`，选中唯一选项、没有文字），全部成功后窗口随列表清空而收起（`finishRound`）；某条提交失败就留着，错误提示沿用现在取消失败的那一处。
- 窗口里还有别的请求，或有留言写了一半的回复：照旧弹对话框。后果那一行（`consequences()`，`popup.inbox.consequence`）加一项「N 条留言将标为已读」；「取消全部」对留言提交「已收到」、对其余照旧取消（`cancelSnapshot`）；「取消当前请求」只处理当前这一条，当前是留言就提交「已收到」；「继续回答」什么都不动。草稿提示行照旧，留言里写了一半的回复算草稿。
- 对话框打开之后才到的留言与其它请求一样，不在这次关窗的范围内（现有的 `newAfterModal` 规则）。
- 手机没有关窗这回事，仍然点「已收到」才算。
- 这是**提交**不是取消：留言记为已确认、进历史；Agent 什么都收不到。Daemon 一侧没有对应的新代码（§4.4）。

### 5.5 文案（中英）

| 位置 | 中文 | English |
|---|---|---|
| 留言标签 | 留言 · 无需回复 | Note · no reply needed |
| 列表行标签（`popup.inbox.kind.note`） | 留言 | Note |
| 列表标题 | 待答 N · 留言 M；只有留言时：留言 M | Waiting for answers N · Notes M；only notes: Notes M |
| 回复框占位 | 回复这条留言 | Reply to this note |
| 主按钮 | 已收到 / 插话 / 唤醒 | Received / Interject / Wake |
| 唤醒确认 | 重新唤醒 Agent？ / 它这一轮已经结束了。发送后会开启新的一轮。 / 取消 · 唤醒并发送 | Wake the Agent? / Its turn has ended. Sending starts a new one. / Cancel · Wake and send |
| 关窗对话框的后果项（`popup.inbox.consequence.note`） | {n} 条留言将标为已读 | {n} note will be marked as read \| {n} notes will be marked as read |

英文是起草稿，P1c 开工时过目；中文以需求为准，不改。

### 5.6 测试与验证

`inboxQueue` 的类型与排序；标题计数（含只剩留言）；三态主按钮与唤醒确认（只有附注、没有文字也是「插话」）；`Off` 时入口停用；页脚只有主按钮与「附注 N」；`needsWake` 之后的确认；关窗（§5.4）：只有留言时不弹对话框、每条留言提交为「已收到」；有别的请求或草稿时对话框的后果行含留言，「取消全部」「取消当前请求」「继续回答」各自的效果；提交失败时留言留着。浏览器里点真实组件（`src/prototype/` 的 mock 方式）；安装后在真实弹窗里点。Windows / Linux 本机无法实点，逻辑靠 vitest，实点待验项记进 `docs/PROGRESS.md`。

### 5.7 对 Agent 公开（P1c 的最后一步）

（2026-11-29 完成，见 §14「公开前的收尾」。）弹窗里的留言卡验完、装到日常环境之后再做：`cli/help.rs` 的 `--agent-help` 新增「Non-blocking message (--async)」一节，中英各一份，文字见需求 §4.4（D3、D13：只说用途，不列禁止项），`--help` 列一行；`mcp/ask.rs` 的 `AskParams` 加 `r#async`（schemars 生成的属性名必须是 `async`，测试里断言；若它不去掉 `r#`，改用普通字段名加 `#[serde(rename = "async")]`），与问题、选项等同用时返回错误，翻译成 `--async` argv，`ask` 的描述多一句（需求 §4.4）。测试：help 与 MCP 描述 / schema 的现有快照与断言一起更新；MCP 带 `async` 的调用得到回执。

## 6. P2：iOS

### 6.1 Mac 一侧（`src-tauri/src/ios/`）

`wire.rs`：`Caps.notes`、`AskView.r#async` 与回复模式、`AnswerSubmit.wake`，都是可选字段，命名跟该文件现有字段同风格（线上名 `async`）；`views.rs` 填充；`gateway/requests.rs` 的回答入口对 `async` 请求调用 `notes::route_reply`，拒绝时把 `needsWake` / `unavailable` 带回手机；历史视图（`history_view.rs`、`gateway/history.rs`）显示「留言」标签与回复。没有 `Caps.notes` 的手机只会看到回退形态（D10）。**手机没有新的「更新」消息**：回复模式随 `request.new` / `request.full` 带出，用户打开请求页时取到的是最新的，发送时 Daemon 再核对。如果需要新增消息种类（要抬 `PROTO`），停下来问用户。

### 6.2 Swift 一侧（`ios/Packages/AskHumanKit`、`ios/AskHuman`）

协议与解码（`AHProtocol`）、回答的组装（`AnswerComposer` 带 `wake`）、`AHMock` 的留言场景（含只剩留言、不可回复、可唤醒）；收件箱行的「留言」标签；`Views/Request` 里的留言页（淡青色卡、角上标签、回复框、底栏通栏按钮三态，附注沿用回答页的紫色圆钮与长按选字）；唤醒用系统提示框（两个按钮并排）；本地化（`Localizable.xcstrings` 与 `make-catalog.py`，中英）。界面对着 `docs/assets/agent-notes/ios-flow.jpg`、`ios-more.jpg`。

### 6.3 测试

`swift test`：解码与旧 App 回退、`wake` 的编码、引擎对 `needsWake` 的处理；`xcodebuild test`（英文与 zh-Hans）：收件箱行、留言页三态、唤醒提示框、iPhone SE 宽度（375 pt）的底栏；真实 daemon 端到端（`AHE2ETests`，需要已安装的 AskHuman）。不发 TestFlight（P2 做完后问用户要不要发内部构建，走项目技能 `ios-testflight`）。

## 7. P3：IM

读四个渠道的卡片构造（`telegram`、`feishu/card.rs`、`dingtalk`、`slack/select.rs` 及各自的消息格式化）在「题干为空 + 唯一选项」下的实际输出，必要处整理：不留空的题干段、卡片顶部一行「留言 · 无需回复」、按钮写「已收到」；点按钮 = 选唯一选项 = 确认（§1.5 的内容判断）。用各渠道现有的测试夹具与确定性 mock IM 补卡片测试。真实渠道发一条会往用户自己的聊天里发消息，要用户同意，且只发给他自己的会话。

## 8. P4：Cursor 待阅汇报迁移（D22）

`cursor_reports.rs::report_task` 改成产出留言：正文是 Agent 的 Message 与附件，原提问与选项接在最后、不加小标题；去掉「待阅汇报」标题、说明句与升级理由，以及只为它们存在的 i18n 字符串；任务带 `async`，`native_request_id` 的前缀 `cursor-away-report/` 与回执 `[cursor_away_report_saved]` 的文字都不变。已经存下来的旧汇报仍按旧形态显示、能点「已阅」掉（不迁移存量）。`is_report` 与 `is_note` 的各个豁免点合并成一个判断。改写 `docs/specs/away-completion-guidance.md` §9。

测试：新汇报的内容与形态；旧汇报恢复后仍能读；回执文本不变；Stop 之后仍保留（`a_saved_report_survives_stop…` 一类既有用例）。

## 9. 文档同步

- `docs/specs/agent-interject.md`：D6 加修订说明，指向需求 D19 / D20（P1a）。
- `docs/overview-popup-ui.md`：新增「留言」一节（P1c）；`docs/overview-ios.md`：留言、`Caps.notes`、`AskView.async`、回复模式（P2）。
- `docs/specs/away-completion-guidance.md` §9（P4）。
- `docs/specs/mcp.md`：`ask` 的 `async` 参数（P1c 的 §5.7）。
- `docs/wiki/` 里讲弹窗与 iOS 回答页的页面，若有对应位置各补一句（P1c、P2，中英文）；没有合适位置就不加。
- `docs/overview.md`：只有「请求」这一层的全局结构变了才改；四期做完后核对一次。
- `docs/PROGRESS.md`：每期做完删掉对应部分；真机、Windows / Linux、真实 Agent 端到端这些没验的项记在里面。
- 需求 `docs/specs/agent-notes.md`：与实现不一致的地方改需求。

## 10. 验证清单

- **Rust**：`cargo test --manifest-path src-tauri/Cargo.toml`、`cargo clippy --manifest-path src-tauri/Cargo.toml --jobs 2 --all-targets -- -D warnings`、`cargo fmt --manifest-path src-tauri/Cargo.toml --check`。
- **前端**：`pnpm run typecheck`、`pnpm test`（`vitest run` 加 `scripts/*.node-test.mjs`）。
- **Swift**：`cd ios/Packages/AskHumanKit && swift test`；`xcodebuild test`（`docs/overview-ios.md` 的写法，必须前台跑，英文与 zh-Hans 各一遍）；真实 daemon 端到端。
- **安装与实点**：`./scripts/install.sh` 装到日常环境，之后用新装的 AskHuman 在真实弹窗里点：`AskHuman --async` 出现留言卡、点「已收到」收起；写回复发出后，在当前这个会话里确认收到 `[USER INTERJECTION]`（不调用任何额外模型）；关窗后留言算已读、不再出现；窗口里还有提问时，关窗对话框的后果行含留言。实点会在用户的屏幕上弹窗：先告诉用户、请他在场或约好时间，不在他工作时突然弹出。
- **真实 Agent 端到端**（Claude Code、Codex、Cursor 各一轮，含「唤醒」）会真的调用模型：只在用户授权后做；没做就在实施记录里写明。
- 每次 `./scripts/install.sh`、`cargo test`、`cargo clippy`、`xcodebuild` 之前先跑 `node scripts/machine-health.mjs`；退出码是 2 就通过 AskHuman 把报告告诉用户并请他腾内存，任务放后台、分短段轮询，说明在等什么，不静默等待。

## 11. 提交

显式路径，Conventional Commits，英文、祈使句、小写开头、不超过 72 字符，带 `Co-authored-by: Cursor <cursoragent@cursor.com>`。只有 `feat` / `fix` 等类型会进用户可见的发布说明，所以只给「用户第一次能用上」的提交写面向用户的主题，其余加 `Release-Note: skip`。

- P1a：`feat(daemon): deliver queued interjections with the answer to a pending question`（面向用户：这改变了今天所有插话的送达时机）。
- P1b：`feat(daemon,cli): add non-blocking notes with --async`，`Release-Note: skip`。
- P1c：`feat(popup): show agent notes as a card that needs no reply`（面向用户）。
- P2：`feat(ios): …` 分协议 / 引擎与界面两个提交，前者 `Release-Note: skip`，后者面向用户。
- P3：`feat(channels): show agent notes in IM with an acknowledge button`，`Release-Note: skip`。
- P4：`feat(cursor): send away reports as notes`（面向用户）。
- 文档：`docs(notes): …`，每期一个。
- 不推送远端（用户没有要求）。主工作树里有别的会话的未提交改动与 `.agents/skills/` 下的未跟踪文件：一律列显式路径，不用 `git add -A` / `git add -u`，不 `git stash`。

## 12. 风险

- **P1a 改的是今天所有插话**：并进答案的判断范围（只提问与 What's next，且只限走恢复、答案先存盘的请求）与「不丢不重」靠 §3.1 的顺序和测试保证；回归面是弹窗 composer、手机插话、IM 插话、快捷插话四个入口。旧版 CLI、恢复通道不可用时的提问不并入，插话照旧留队等下一次 hook 轮询。
- **留言挡住自己的唤醒**（§4.4）：`waiting_for_session` 是这个功能最容易踩的坑，测试里要有「留言挂着时唤醒仍能发出」。
- **关窗就算已读会带走没点开的留言**（§5.4，N15，用户已确认）：窗口里所有留言一并标为已读，包括没点开过的；这是「关窗就相当于已读」最直接的读法，也是窗口里还剩留言时能关得掉的唯一做法。P4 之后 Cursor 的待阅汇报也是这个行为（今天关窗是取消，两秒内会重新弹出）。
- **回复模式过期**：靠激活时重算与提交时核对；窗口期里最坏的结果是多一次唤醒确认，不会在没确认时唤醒（D7）。
- **新旧混用**（E3）：新 CLI 遇旧 Daemon，留言会退成要点「已收到」才返回的单选项提问，只出现在换代窗口里，已接受。
- **回退形态的题干为空**：旧弹窗、旧 App 与 IM 看到的是一个没有题干的单选项请求，是否留出一行空白、会不会被某处校验拒绝（今天待阅汇报的题干是「待阅汇报」，不是空的），要实测。P1b 用 `src/prototype/` 的 mock 把回退形态喂给当前的 `PopupView`，P2 对 iOS 的 mock 做同样的事，P3 看四个 IM 渠道；不好看或被拒绝就回来商量，不自作主张给它塞占位文字。
- **iOS 没有「更新」消息**：回复模式只在打开请求页与发送时核对；要新增消息种类就要抬 `PROTO`，停下来问用户。
- **投递的恰好一次**：§4.6 的已知窗口（投递后、记决定前崩溃会重复一次回复，不丢）；若发现必须改 SQLite 才能消除，停下来问用户（`SCHEMA_VERSION`）。
- **主工作树里别的会话的改动**：`xcodebuild` 与 `swift test` 会把别人未提交的 iOS 改动一起编进来；编不过时先看是不是它的问题，不是我的就停下问用户。`Localizable.xcstrings` 与 `make-catalog.py` 若有别人的未提交改动，重新生成目录会把它们的字符串一起带进文件，提交前先问用户怎么拆。
- **Windows / Linux 无法在本机实点**：只有 macOS；逻辑靠 vitest 与 Rust 测试，实点待验项记进 `docs/PROGRESS.md`。

## 13. 开工前定下的事

1. **工作树**：用户选了**在主工作树做**（需求 §10 第 1 轮 Q7）。主工作树没有启用 Dev Instance，沿用它现有的安装与验收：`./scripts/install.sh` 装到日常环境，之后用新装的 AskHuman；日常讨论、审批与交接仍走正常的 AskHuman 连接。
2. **默认**（§1.5）：静音仍拦下留言（N14）、回复模式的新鲜度（E7）、关窗就算已读（N5）与落地细节（N15）、字段名 `async`（N16）、「已收到」与回复按内容区分（E8）都已由用户确认（需求 §10 第 6–8 轮）。
3. **委派**：实现任务若委派给别的 Agent，每个任务派发前先问用户（模型、强度、工作目录、沙箱与写权限）；每一期做完由复核者自己核对 `git diff` 与测试再提交。**一期之内 Worker 的提问由指挥者自己定、立刻回，不等用户**（2026-11-29 用户明确要求）：计划没说的细节按「不丢用户的话 → 范围之外保持今天的行为 → 改动最小」取舍，事后在汇报里告诉用户；只有拿不准、或会改用户看得见的行为 / 线上形态 / 存储结构时才问。
4. **提交与推送**：显式路径提交，不推送。

## 14. 实施记录

按期填写：日期、提交、与计划的差异、没验的项。

### P1a：统一插话（2026-11-29，`0324d42e`）

- 按计划做的：只给 `create_recoverable` 注入；快照 → 随决定落库 → 答案渲染成功后按 id 移除；composer 只改普通条目、撤回清全部；`InterjectState.entries` 对 composer 只数普通条目，IM 回显、手机与 Agent 控制台仍看全部。
- 与计划的差异（指挥者当场定的）：
  - 钩子帧 `ServerMsg::InterjectDecision` 加了可选的 `interjections`。原帧只有拍平后的 `text` / `attachments`，hook 拿不到条目边界、回复引用与附注，按条排版做不了。它是带默认值的可选字段：不抬 `PROTOCOL_VERSION`，`text` / `attachments` 照旧填充，旧 hook 读得懂；新 hook 遇旧 Daemon 回退到旧字段。只有普通条目时 hook 输出与今天逐字节相同（有金标准测试），有条目带回复上下文时才按条分组。
  - 离开 / 静音指令的 `[status]` 说明排在 `[user_interjection]` 区块之后（见 §3.3），没有为这个顺序另设机制。
  - `interject.json` 的写入加了串行锁（两个持久化调用方并发时旧快照不会盖掉新快照），写失败改为打日志（原先静默）；旧文件里没有 id 的条目，id 由内容确定性生成（`legacy-…`），重启后仍对得上已存盘决定里记的 id。
- 已接受的重复窗口：崩溃落在「决定落库」与「按 id 移除」之间，或同一会话的 hook 恰好在取快照与移除之间把条目取走，一条插话会送达两次，不会丢；取快照之后追加的条目不受影响。
- 验证：全量 `cargo test` 3701 通过、0 失败，`cargo clippy --all-targets -D warnings` 与 `rustfmt --check` 干净。没验：真实 Agent 里的送达、IM 与手机上的已读回执。

### P1c 前端：弹窗（2026-11-29，`bbf5bfd5`）

- 按计划做的：§5.1 至 §5.6（列表与小窗、留言卡、回复模式、关窗算已读、文案、测试），线上约定按 §4.8；§5.7（对 Agent 公开）没做，留到真实弹窗验过之后。
- 与计划的差异：
  - 提交带 `Release-Note: skip`。这一提交之后还没有任何东西会发出留言，面向用户的提交改由「对 Agent 公开」那一步（§5.7）承担。
  - `unavailable` 被拒绝时，用本地化文案 `popup.note.unavailable` 显示在提交错误区；卡片与草稿留着，按钮回到「已收到」，直到新的回复模式到来。
  - 关窗一次提交多条「已收到」时，某一条失败不拦着其余的：失败的那条留着，关窗对话框保持打开并显示原因。
  - 「添加待办」在所有回复模式下都在（设计图里它就在）。
- 验证：`vitest` 全量 150 个文件、2275 条通过，`vue-tsc` 干净；在浏览器里用真实的 `PopupView` 与 `InboxSidebar` 加 mock IPC，逐态对照设计图（已收到、插话、唤醒确认、停用与深色、合并窗口、只剩留言的小窗），与图一致。没验：真实弹窗窗口里的原生缩放、标题栏关闭与 ⌘W、真实的回复模式刷新；Windows 与 Linux。

### P1b-1 Rust 通路：接收与呈现（2026-11-29，`f2b2c841`）

- 按计划做的：§4.1 至 §4.4 与对应的 §4.7 测试（隐藏的 `--async`、回执、`notes.rs` 的接收 / 持久 / 维护循环 / 恢复回执、离开与静音、各处豁免与 `held`）；回复模式、回复路由与历史留给 P1b-2。
- 与计划的差异（指挥者定）：
  - 没有恢复存储时，`--async` 返回错误（一条警告加退出码 1，不给回执），不退化成会阻塞 Agent 的普通提问；Agent 不会以为留言已送达。
  - `ask-received` 钩子对留言照常触发（D4：到达方式与普通提问一致）。Worker 原先把它排除了，指挥者改回。
  - `cursor_reports::maintain` 的循环抽成 `live_update::maintain_owned_asks(state, prefix)`，待阅汇报与留言共用，逻辑没改。
  - `ask_dedup::session_key` 对留言返回空（留言不参与收敛）；离开引擎原先借它取会话键，现在 `away::session_key_of` 自带实现，行为不变，静音仍按会话拦下留言。
- 验证：Worker 跑了聚焦测试 887 条，指挥者复跑聚焦 310 条，全部通过；`clippy`、`rustfmt` 干净。全量 `cargo test` 在 P1b-2 之后统一跑。没验：真实弹窗里的回退单选项卡、真实 Daemon 重启后重现。

### P1b-2 Rust 通路：回复模式、回复路由与历史（2026-11-29）

- 按计划做的：§4.5（`notes::reply_mode`，找不到会话 / 无原生通道 / 不支持的 Agent 为 `Off`，工作中或卡在别的请求上为 `Interject`，空闲或已结束为 `Wake`）、§4.6（`notes::route_reply`：没有内容 → `Ack`；`Interject` 入队；`Wake` 必须带 `wake`，否则 `needsWake`；`Off` → `unavailable`；两个方向的竞态）、§4.8 弹窗部分（`ReplyMode`、`AskRequest.replyMode`、`AgentResolved.replyMode`、`ClientMsg::Answer.wake`、Tauri `submit_popup` 的 `wake`），以及需求 N3 的留言历史。都是可选字段，不抬 `PROTOCOL_VERSION`；`wake` 缺省时 `Answer` 的字节与今天逐字节相同。
- 与计划的差异：
  - 回复进队列是同步检查点：`InterjectStore::append_with_reply` 返回 `Result`，存盘失败就不入队、卡片留着（不会出现「留言已处理、回复却丢了」）；`InterjectReply` 多一个可选的 `note_id`，旧存盘文件照常读。投递给等待中的 hook 之前先存盘，成功交给 hook 后再存一次把条目去掉。
  - 回复的原因与「已收到」在同一个决定里落库：`Coordinator::try_submit_note` 把路由结果（`note_reply`）写进恢复库的决定，重启后接着走，历史条目也由它记。
  - 唤醒靠 `note-reply/<request_id>` 幂等：已送达的原生回执直接复用；明确被拒后，Agent 仍空闲时再次确认会使用新的原生操作 ID，回到工作态时则按插话送达；结果未知则卡片留着、不发第二次。预检被拒（`stateChanged`）且 Agent 已在工作时，退为插话（D21 的第一个方向）。
  - 历史条目新增可选的 `async` 与 `noteReply`（`delivery`、`text`、`attachments`、`annotations`）。`delivery` 记提交那一刻用的路线，之后即使被并进答案也不回头改；取消的留言不进历史；`recent_sends` 与 `count_sends_after` 不计留言；`--show-last` 不显示。
  - `prompts::interjection_entry_body` 从 hook 的排版里抽出来，hook 与原生唤醒共用，满足 N13（同一组 `<in_reply_to>` / `<user_message>` / `<user_annotations>` / 附件）。
  - 共享弹窗的 `Inbox::activate` 对留言补发 `PopupFocused`，Daemon 因此在用户切到这张卡时重算并重发回复模式（独立弹窗本来就有）。
  - `annotatable` 对所有留言为真，由回复模式在客户端决定能不能用。（2026-11-29 改为一律不标，见 §14「公开前的收尾」。）
- 指挥者复核时去掉了 Worker 为「P1b-1 之前存下的留言」加的 `annotatable` 补写（留言从没发布过，没有这样的存量）。
- 已接受的重复窗口：队列已写入、决定尚未落库时崩溃，重试会再入队一次回复，不会丢（计划 §4.6）。另一个界面在原生唤醒过程中先确认了同一条留言时，由先接受的决定记历史。
- 验证：全量 `cargo test` 3723 通过、0 失败、12 忽略（另一个测试二进制 15 通过），`clippy --all-targets -D warnings`、`cargo fmt --check` 干净。没验：真实弹窗里的回复模式刷新与提交、真实 Agent 里的唤醒送达、重复窗口。手机一侧（`ios/**`）没动，属于 P2。

### Mac 历史窗口：留言条目（2026-11-29）

- 按计划做的：需求 N3 的显示一侧。`HistoryDetail.vue` 对 `async` 条目不画那个空题与「已收到」选项，meta 行带「留言」标签，状态条写「由 … 处理」；只确认过的显示「已收到」小标，回复过的显示「回复」块（送达方式 `插话` / `唤醒`、文字、附件、附注，「复制为文本」同样只带这些）。列表行带「留言」小标签，搜索认「留言」、送达方式与回复的文字。
- 与计划的差异（指挥者定）：
  - 回复的附件接在 Agent 的附件之后编号（`useHistoryPreview.attachments`），与后端 `AttachmentIndex` 的顺序一致，预览、筛选与计数都按这个顺序。
  - 附件小方块从 `HistoryDetail.vue` 抽成 `HistoryAttachments.vue`，Agent 的附件与回复的附件共用，逻辑与样式没改（只把对 `images.urls` 的取用改成由父级传入）。
  - 送达方式只有 `插话` 与 `唤醒`：规格 N3 里写的「并进答案」记的是回复那一刻的走法，后来被并进答案也不回头改（见 P1b-2），所以界面上没有第三种。
- 验证：`vitest` 全量 151 个文件、2284 条通过（新增详情、列表徽标与搜索、附件事实各一组），`vue-tsc` 干净；在浏览器里用真实的 `HistoryView` 加 mock IPC 看了只确认、插话、带附件与附注的唤醒三种条目（中英、浅深色）。没验：真实历史窗口里的原生渲染、回复附件的预览面板与右键菜单、Windows 与 Linux。

### P2-Rust 手机一侧的 Rust 通路（2026-11-29）

- 按计划做的：§6.1。`Caps.notes`、`AskView.async` 与 `replyMode`、`AnswerSubmit.wake`，都是可选字段，缺省时线上字节与今天相同；手机的回答入口对留言先走 `notes::route_reply`（与弹窗同一个路由），再提交决定与回执；被拒绝时回 `invalid` 加 `needsWake` / `unavailable`。回复模式随 `request.new`（内联时）与 `request.get` 的 `request.full` 带出，每次现算，不进内容哈希；推送与收件箱快照只带摘要，不带模式。
- 与计划的差异（指挥者定）：
  - 网关 actor 不在回答的路径上等原生发送：对留言，`on_answer_submit` 把路由放进 `spawn_then`，回来再提交决定；同一 `client_msg_id` 的重复提交在路由期间合并为同一次确认（`note_answers_inflight`）；恢复操作的守卫一直持有到决定与回执一起落库。因此 `on_answer_submit`、`on_confirm_decide`、`resolve`、`tick_requests` 不再是 `async`。
  - 手机路径的回复、回执与决定一次落库：`Coordinator::try_submit_identified` 多收 `note_reply`，与弹窗一样把路由结果写进决定；「已路由的内容不再重复渲染」的清理（回答与附注）挪进 `Coordinator::try_submit_inner`，两条路径共用。
  - `answer_hash` 只在 `wake` 为真时才算进它：不带 `wake` 的回答哈希与今天逐字节相同（测试钉了一个具体的值），确认唤醒后的重发是另一条日志。
  - `build_answers` 对纯选项问题拒绝文字与附件的规则对留言放开（留言带的就是回复内容）。
  - `AskSink` 的 `try_submit` 与 `set_directive` 删了：整条路径只用 `try_submit_identified`，另两个已无调用，`Coordinator::set_directive` 只留给测试。`Reject::into_popup_error` 改名 `into_reason`，两个客户端共用。
- 验证：全量 `cargo test` 3732 通过、0 失败、12 忽略，`clippy --all-targets -D warnings`、`cargo fmt --check` 干净。没验：真实手机里的收发、真实 Agent 里的唤醒与插话送达、三种投递（内联 / 紧凑 / 恢复）下的回复模式（只有确定性测试）。手机的历史视图是下一步（P2c）。

### P2-Swift 手机一侧的 Swift：留言卡（2026-11-29，`74886b26`）

- 按计划做的：§6.2。协议与解码（`Caps.notes`、`AskView.async` 与回复模式、`AnswerSubmit.wake`、`AnswerAck.invalid` 的 `needsWake` / `unavailable`）、`AnswerComposer` 的 `noteAction` / `noteSubmission`、引擎对被拒绝的处理与回复模式的刷新（打开请求页时经 `request.seen` 与 `request.get` 取）、`AHMock` 的留言场景（`notes`、`noteInterject`、`noteWake`、`noteOff`、`notesOnly`）、收件箱行的「留言」标签、`Views/Request` 的留言页（淡青色卡与角标、回复框、底栏 `NoteActionBar` 三态，附注沿用回答页的紫色圆钮）、本地化（中英）。
- 与计划的差异（指挥者定）：
  - 一个提交，没有拆成「协议 / 引擎」与「界面」两个：两者互相依赖，分开编不过。带 `Release-Note: skip`（`--async` 还没对 Agent 公开）。
  - 唤醒确认用系统 `.alert`；iOS 26 的英文文案下系统把两个按钮上下叠放，不是计划里的并排。UI 测试只断言它出现，不断言排版。
  - 「已收到」在线上是 `AnswerItem(q: 0, sel: [0])`，回复是 `sel: []` 加内容；`wake` 只在确认后的那次发送里为真。
  - `NoteActionBar` 的按钮行保留 `.fixedSize(horizontal: false, vertical: true)`（与 `SendBar` 一样），去掉后行会撑满底栏被给的高度。
  - `WebPage.pushNotes` 的守卫不再要求 `page.notes != nil`：回复模式变成 `off` 时 `notes` 传 nil，页面要收回已画的高亮。
  - iPhone SE（375 pt）宽度的底栏：提交时没测（本机没有这个模拟器）；之后建了一台临时的 iPhone SE（第三代，iOS 26.2）模拟器，`testThe375PointBarFitsWithAnnotations` 通过，截图也看过（附注圆钮、「插话」按钮与标签栏都放得下），用完删了。
- 验证：`swift test` 全包通过；留言界面的 UI 测试类英文与简体中文都通过；全量 UI 回归（172 条，英文）有 14 条失败加 Web 类的几条超时。同一批用基线（这个提交之前的 `ios/`）在同一台模拟器上重跑：14 条一模一样地失败（`AskHumanBarUITests` 全部 11 条，`testTypingContinuesInTheTaskSheetWhileAnArrivalIsOnScreen`、`testEachQuestionRevealsItsOwnAttachmentEntryPoint`、`testAddingATodoLeavesWhatIsWrittenInAnAnswerBoxAlone`），不是这次的改动；Web 类基线与改后都有几条等页面 60 秒没画出来的超时，每次失败的条目不同，是不稳定。这些都记进了 `docs/PROGRESS.md`。没验：真机（选字附注菜单、唤醒提示框、草稿保留）。

### P2c 手机的历史视图（2026-11-29，Mac 一侧 `122e3b52`）

- 按计划做的：§6.1 / §6.2 里关于历史的部分。Mac 一侧：会话历史的一条往来多两个可选字段，`async` 与 `noteReply`（`delivery`：`interject | wake`，回复文字，附件与附注只带个数，不带文件名与路径），非留言、没回复的往来线上字节不变。Swift 一侧：`SessionExchange.isNote`（线上叫 `async`）与 `SessionNoteReply`（未知的 `delivery` 原样保留）；会话线索里的留言是淡青色的块，带「留言」标签，只确认过的显示「已收到」小标，回复过的显示「你的回复」、送达方式（「插话」/「唤醒 Agent」）和附件、附注个数；「历史」页的列表行带「留言」标签，详情页画留言卡加「已收到」小标或回复块（本机历史里的回复没有送达方式，不显示）；`HistoryEntry.headline` 对留言取首行（没有文字时用第一个文件名，再没有用 Agent 名）。
- 与计划的差异（指挥者定）：
  - `HistoryEntry.headline` 放进 `AHCore`（原来在列表视图里），为的是能单测；代价是 `AHCore` 依赖了 `AHMarkdown`。
  - 英文下的 UI 测试一度失败，原因是断言写成「没有别的 `Received` 静态文本」，而小标本身的无障碍树里就有一个内层的 `Received`；改成「叫这个名字的静态文本恰好一个」，并让中英文都用本地化后的词比（原来中文下这条断言什么也没查）。界面没有改。
- 验证：`swift test` 各包通过、0 失败（Transport 14、Store 40、Protocol 90、Markdown 16、Core 362、App 572；端到端 80 条按设计跳过）；留言界面的 UI 测试类英文与简体中文各 8 条，7 条通过、1 条（375 pt）在 iPhone 17 Pro Max 上按设计跳过，另在临时 iPhone SE 模拟器上通过；英文截图（历史行、两种详情、会话线索）看过。没验：真机；Mac 上真实的会话历史（只有确定性测试与 Mock）。

### P3 IM：留言卡（2026-11-29）

- 按计划做的：§7。Telegram、飞书、钉钉、Slack 对留言（`async` 请求：题干为空加唯一选项）画只有一个按钮的卡：顶部一行「留言 · 无需回复」（`channel.noteCaption`），按钮写唯一选项的文字（「已收到」），点它就是选了那个选项；留言的文字与附件仍走各渠道现有的消息发送，头部是「来自 X 的消息」。留言卡不收文字回复（D9）。确认后卡片保留顶部那一行：Telegram 改成「说明行 + 已收到」，飞书按钮置灰，Slack 换成一行静态文字，钉钉走选择卡的终态。
- 与计划的差异（指挥者定）：
  - 钉钉已发布的提问模板固定带「提问」图标与提交按钮，改不了；留言改用已有的选择卡模板（`dingtalk/select.rs`，`/msg` 选择卡用的同一个：行内放来源名，按钮写「已收到」）。它不跟随用户自定义的提问模板，渠道恢复时按 `ctx.note` 选解析方式。Worker 原先用实例 ID 前缀 `note-` 区分新旧卡，指挥者去掉了（留言没发布过，没有已发出的旧卡）。
  - 留言的语言取自请求（`Coordinator::request_lang()`），不是 Daemon 当前的语言：CLI 已按请求语言写好「已收到」，说明行与它一致。
  - 渠道层的 `QuestionCtx` 多一个 `note`；`AttachmentProgress::new` 对留言忽略存盘里的附件（留言收不了回复附件）。
  - 普通提问的输出逐字节不变：改动前先在四个渠道各钉了「普通提问」与「空题干单选项」两个基线（`*_ask_baseline`），改后仍通过。
- 验证：全量 `cargo test` 3743 通过、0 失败、12 忽略，`clippy --all-targets -D warnings`、`cargo fmt --check` 干净；没有真实发送。没验：四个真实渠道里的渲染与点击（钉钉选择卡「一行来源名加按钮」的样子尤其要看）。

### P4 Cursor 待阅汇报并入留言（2026-11-29）

- 按计划做的：§8。`report_task` 产出留言：任务带 `async` 与回退形态，正文是 Agent 的 Message 与附件，原提问与选项接在最后、不加小标题；去掉标题、说明句、升级理由与来源后缀，以及只为它们存在的字符串。存储键前缀 `cursor-away-report/` 与回执 `[cursor_away_report_saved]` 的文字不变（回执哈希在测试里钉死）。旧汇报（旧形态任务）仍能读回、显示、点「已阅」，用迁移前抓下的任务 JSON 做测试。`is_report` 删除，`notes::is_note` 认两个前缀，是唯一的豁免判断。`away-completion-guidance.md` §9 改写并加 §9.2，设置页文案改成「留言」「已收到」。
- 与计划的差异（指挥者定）：
  - 回退形态的构造（`Question::note_acknowledgement(lang)`）从 CLI 挪到 `models.rs`，`--async` 与汇报共用。
  - 汇报的 `record_history` 沿用原请求的设置，被确认后与别的留言一样进历史。
  - 回执文字里仍写「待阅汇报」「已阅」：它只给 Agent 看，计划定为不动。
- 已接受的变化：关掉弹窗窗口对汇报从「取消（两秒内重新弹出）」变成「已读」，也就是 N15 的统一行为。
- 验证：全量 `cargo test` 3749 通过、0 失败、12 忽略，`clippy --all-targets -D warnings`、`cargo fmt --check` 干净；`vitest` 的设置页测试与 `vue-tsc` 通过。没验：`scripts/cursor-away-report-smoke.mjs` 改了断言但没重跑（要已安装的程序与私有 daemon）；真实 Cursor 里的回复与自然结束。

### 实现后的独立评审与修正（2026-11-29）

- 做法：六期都提交后，开四个只读的评审线程（Codex `gpt-6.2-astra`，推理强度 xhigh），各读一块并只找缺陷：守护进程与 IPC（P1a、P1b、P4）、IM 渠道与手机网关（P3 与 P2 的 Rust 一侧）、弹窗与历史窗口前端、iOS App 与 `AskHumanKit`。共 43 条发现，去重后 38 条。指挥者逐条判断，要修的交给各评审线程接着改，每条带回归测试。
- 修了 20 条：
  - 守护进程：
    - Claude 的 `AskUserQuestion` 选择器只转发答案与附注，排队的插话并进它的答案就丢了。`TaskRequest` 新增 `ask_user_question`（缺省不序列化，序列化哈希不变），`SessionInterjections::for_task` 与去重指纹都认它，插话留在队列里等下一次工具调用。
    - Cursor 唤醒被明确拒绝后，重开聊天再确认唤醒拿到的还是旧的拒绝。原生操作号改成每次尝试一个（`note-reply/<请求>`、`…/2`、`…/3`，跳过已被拒绝的），重试真的发出去，同一次尝试仍然幂等。
    - 升级前留下的旧 Cursor 汇报（`async=false`）还在时，同会话的新留言把空闲会话当成「Agent 在工作」。`waiting_for_session` 与在途计数不再算它。
    - 被静音拦下的留言写进历史时带 `async`，不再顶掉 `--show-last` 里真正回答过的问题。
    - 留言附带的离开 / 静音指令改用会话键 `away_session_key`（留言没有去重键，「仅本会话」原先被当成全局）。
    - 队列写盘失败的提示用请求语言。
  - IM：留言卡不再抢普通提问的文字与附件路由，只登记按钮回调；`has_active_question_on` 不再把只有留言算成有提问在等，所以只有留言时文字能得到入站引导。Telegram 里对留言卡的显式「回复」仍路由到这张卡并被忽略（卡不收文字，D9），没有为它改 `telegram/router.rs`。
  - 弹窗：只含留言的窗口关闭时，布局动画期间到达的提问不再被当成取消；小窗里 Enter 不再发送被隐藏的草稿，⌘/Ctrl+W 仍交给收件箱；独立窗口模式下关窗（⌘/Ctrl+W、标题栏）也算已读；窗口回到前台时刷新当前留言的回复模式，刷新后清掉过期的「不能回复」；Find 不统计被隐藏的回退选项；只有附件的留言用第一个文件名当标题；Mac 历史里手机处理的留言显示渠道名，不再是「未知」。
  - iOS：待办草稿在留言页由底栏主按钮添加；超时后再点主按钮用原来的消息号重试，不再开出第二个并发提交；迟到的拒绝不会盖掉已改的回复；Mac 上已结束的留言不再在本机历史里画「已收到」；未知的 `invalid` 原因之后「再发一次」可用；回复被关掉时已打开的附注编辑器不再可写。
- 没修的 18 条（极窄的竞态、只在旧版客户端上出现、与普通提问共有、或要先做设计决定）逐条记在 [`docs/PROGRESS.md`](../PROGRESS.md) 的留言一节；对 Agent 公开 `--async` 之前建议先处理其中三条旧客户端兼容的。
- 与计划的差异（指挥者定）：§3.1 加了「`ask_user_question` 的任务不并插话」，§4.6 的唤醒幂等改成按尝试编号，§14 的唤醒一条随之改写。更正：P2c 记录里写的「`swift test` 全包 572 条」其实是最后一个包（App）的合计，已改成各包的数字。
- 验证：每条修复都带回归测试，聚焦测试通过；提交前的整体验证（全量测试、`clippy`、各 Swift 包）合并记在下一节。没验：被修的竞态在真实设备上的表现。

### 公开 `--async`、真实验证与发布前的开关（2026-11-29，`28f3b157` 至 `4889df97`，开关另记）

独立评审之后到随 v0.18.3 发布之前，按先后记。

- **旧版客户端兼容（`28f3b157`）**：评审没修的三条兼容问题一起修了。留言的回退形态是个单选项问题，Mac 原先在能回复时把它标成可加附注，旧弹窗与旧手机就会在上面写附注、再以「已收到」发回，Mac 把它当成回复，却没法唤醒空闲的 Agent。现在留言一律不标 `annotatable`（§4.4），新客户端按 `async`、现算的回复模式，手机上还要 Mac 声明的 `Caps.notes`，自己决定能不能加附注。手机缓存里的请求带一个模型号，低于当前的在下一次收件箱快照时重取一次（旧版 App 存盘时丢了 `async` 与回复模式，Mac 的内容哈希看不出来）。
- **手机的评审修复（`29d0ed98`）**：超时后点主按钮，用原来的消息号重发，不再开出第二个并发提交；其余各条见上一节。
- **对 Agent 公开 `--async`（`1522e048`，§5.7）**：`--agent-help` 多一节「Non-blocking message (--async)」（中英），`--help` 列一行，MCP `ask` 多 `async: true`（参数描述加 `ask` 描述末尾一句）。MCP 处理在起子进程之前就拒绝 `async` 与 `questions` / `escalate` 同用、以及既没有 `message` 也没有 `files` 的留言；`async` 只在为真时才进共享的参数指纹，hook 与 MCP 对同一形态算出同一个哈希；Codex 的自调用白名单把 `--async` 当 ask 一类的选项，Agent 发留言不会触发权限提示。
- **提示词审核（`4889df97`，需求 §10 第 9 轮）**：用户要求所有 Agent 看得到的文字（rules、`--agent-help`、MCP 描述等）落地前完整给他审核。定下的是只说用途的短版：一节与 `async` 的描述不再列禁止项和选项限制（与 `-q` / `-o` / `--select-only` / `--single` / `--output`、MCP 里与 `questions` / `escalate` 同用，由解析直接报错），不介绍 `[user_interjection]`，也不在任何地方加「立即返回之后不能结束任务」之类的句子（用户：「为什么你要让它 finish task？？不要画蛇添足好吗？？」）。
- **空白小窗（`e8412370`，`popup-inbox-collapse.md` §6.12）**：用户看到弹窗自己缩起、小窗是空白的。根因是缩小动画只在 display link 的最后一个 tick 才算结束，显示器休眠时没有 tick，运行永远结束不了，页面 3 秒后回到展开态，显示器亮起后窗口才缩小，露出展开布局的一角。现在运行按时间结束（时长 + 250 ms 的截止时间），与最后一个 tick 做同样的事，之后停掉时钟；`scripts/popup-collapse-stall-check.sh` 把每个 display link 暂停来模拟，旧驱动失败、新驱动通过。没有真的让显示器休眠再答题。
- **留言按提问处理（`34bfd586`，需求 N17、`popup-inbox-collapse.md` C48）**：用户验证时说留言的弹窗逻辑应该和提问一样，点了「稍后回答」才收起。原先留言被排除在「待答」之外，答完最后一个提问窗口自己缩成「留言 M」，页脚也没有「稍后回答」。现在收起模型里没有留言这个概念：有一条没点「稍后回答」窗口就展开；页脚与侧栏行的悬停图标都是同一个「稍后回答」；最后一个提问结束后还有留言就直接显示下一条；标题计数「待答 N · 留言 M」与关窗算已读不变。
- **真实 Agent（只用 Cursor CLI `grok-4.7-low` 与 Codex `gpt-6.2-sol`、推理强度 low；没有用 Cursor 桌面版建任务；Codex 的「委派运行可用 AskHuman」只在测试期间打开、测完关回）**：
  - 带明确指令的受控场景：Cursor CLI 读了 `--agent-help` 之后用 `AskHuman --async` 报了结果、接着写 `summary.md`；Codex 只靠 MCP 工具描述就用 `ask {async: true}` 发了两条。但测试提示词里写了「不要用 whats-next」，与托管规则冲突，Codex 照规则调了 `whats_next`，那次运行被我中止——测试不能和托管协议相冲突，所以后面改成不带冲突指令的自然流程。
  - 「只写调用、不执行」的情景题：阻塞性选择写成带选项的提问，做完了写成 `whats-next`，「查到了、还要继续干」写成 `--async`（Cursor）/ `async: true`（Codex）。Codex 第一次因为没有挂上 AskHuman 工具答不出，打开委派开关后重跑得到同样的分类。
  - 自然流程三轮（不带冲突指令，每轮结束弹一张真的「接下来做什么」卡，用户已批准）：Codex 两轮只读 MCP 工具描述就用 `ask {async: true}` 报了阶段结果（一轮一条、一轮三条）、继续干活，最后用 `whats_next` 交接；Cursor CLI 读了 rules 与 `--agent-help`，用 `AskHuman --async --stdin` 报了行数、写了 `summary.md`，用 `--whats-next -f` 带着文件交接。最终完成报告都只放进了 `whats-next`，没有在留言里重复。
  - 回复送达（B1，Cursor CLI）：Agent 发了一条留言后连做 8 次 `sleep 25`，用户在弹窗里回复了一句话。无头的 `cursor-agent -p` 不触发 hook，没有哪个命令被拦下，回复并进了 Agent 下一次 AskHuman 答案里的 `[user_interjection]` 区块，Agent 原样复述（需求 D19、D20 的并进答案一路）。没有真实 Agent 验过「工作中、下次调用工具前经 hook 送达」那一路（无头的 Cursor CLI 没有 hook）。
- **弹窗、飞书**：装机后真实弹窗里验过留言卡：长篇带 Markdown 的正文，选中一段文字加附注、以插话送达（历史里记着 `delivery: interject` 与那条附注），以及 B1 里用户在回复框里写的文字。飞书收到一条真实的留言，历史里是 `feishu` 渠道（用户定「测一个飞书就行了」，Telegram、钉钉、Slack 的真实渲染没看）。没有用电脑操作往弹窗回复框里输入文字（输入不进去）。
- **总开关（需求 §3.9 D24，随补丁版本 v0.18.3）**：用户要求在设置「实验」页加一个开关、默认关闭，并改成补丁版本（原先定的是 v0.19.0）。配置键 `experimental.agentNotes`（默认关，与只决定「实验」页显不显示的 `experimental.enabled` 互相独立），设置页「Agent 留言」卡放在「实验」页最上面。**范围是用户离开期间我定的**（D24a–e；2026-11-30 他看过后答「继续发布」，见文末的发布记录）：关闭时整个功能回到 v0.18.2 的样子，也就是 Agent 看不到 `--async`（`--agent-help`、`--help`、MCP 的 `ask` 参数与描述都不提，`--async` 在解析里是个未知选项，报现有的错误，不新增给 Agent 看的文字）、Cursor 离开汇报用回旧的「待阅汇报」卡、排队的消息不并进答案；已有的留言照常显示、可回复。实现：`ExperimentalConfig.agent_notes`；CLI 与 MCP 进程读 `AppConfig::agent_notes_enabled()`（不碰钥匙串），Daemon 读热加载的配置快照；`parse_ask` 与 `help_text` / `agent_help_text` 多一个 `notes` 参数；MCP `AskServer::with_features` 在关闭时从工具目录里去掉 `async`；`cursor_reports::saved_report` 与 `SessionInterjections::for_task` 看开关。「关 = 以前」靠测试保证：帮助文本关闭时等于打开时去掉 `--async` 的几行，MCP `ask` 关闭时等于打开时去掉 `async` 属性与描述末句，关闭时的汇报等于迁移前抓下的任务 JSON，关闭时排队的消息不进答案。装机后在日常环境里验了关、开两种状态下的 `--agent-help`、`--help`、`--async` 与 MCP 工具目录，在设置窗口里点开关确认配置读回随之变化，私有账号的汇报冒烟脚本（`scripts/cursor-away-report-smoke.mjs`）加了开关关闭的三段并全部通过。
- **对 Agent 的影响与已知限制**：MCP 的工具目录在会话开始时固定（Codex 会缓存），所以开关对 MCP 只影响之后新开的会话；设置页文案写明了这一点。用户的日常环境里我验证后把开关留在了开启。
- **验证（开关提交后的整体复跑，发布前）**：`rustfmt --check`、`clippy --all-targets -D warnings` 干净；全量 `cargo test` 3776 通过、0 失败、12 忽略（另两个测试二进制 15 与 1 通过）；`vitest` 152 个文件、2312 条通过，`vue-tsc` 干净；`AskHumanKit` 各包 `swift test` 通过（最后一个包 577 条）；`relay` 的 `npm test` 43 条通过。`pnpm test` 里只有 `scripts/codex-native-title.node-test.mjs` 一条失败，与留言无关（本机已装的 Codex 桌面版升级所致，记在 `docs/PROGRESS.md`）。装机的二进制上 `scripts/cursor-away-report-smoke.mjs` 全部通过，其中开关关闭的三段（沿用旧汇报卡、`--async` 被当作未知选项拒绝、没有留言记录）与开关打开后的整段留言流程（`--async` 回执、只有「已收到」一个按钮的卡、确认后清空）。没验：同上各条「没验」，以及 Windows 与 Linux 上的开关。

### 发布：Mac v0.18.3 与 iOS 构建 33（2026-11-30）

用户的要求（原话）：「我需要一起发布留言功能……」，随后「async 这个功能，需要先在实验tab加一个开关，默认关闭。改为 patch 版本」，所以发的是 **v0.18.3**，不是原定的 v0.19.0。
发布说明手写（英文，`docs/release-notes/v0.18.3.md`），口径是「实验功能、默认关闭」，Release 页的正文与该文件一致（`gh` 打印时多一个换行，字节数差 1，内容相同）。
受管文件检查（`git diff v0.18.2..d3a54d62 --stat -- src-tauri/src/integrations src-tauri/resources/integrations`）没有输出，所以说明里没有要用户去点 Update 的内容。

- **流程**：主工作树里 `bump-version` 到 0.18.3，`cargo update --workspace --offline`（`Cargo.lock` 只变 `humaninloop` 一行），提交 `1de5fa8a chore(release): prepare v0.18.3`（连同发布说明）推到 `main`。
  这个提交的 [CI 46291954351](https://github.com/Naituw/AskHuman/actions/runs/46291954351) 里 `cargo audit` 红了：当天新公布的 RUSTSEC-2026-0620（`curve25519-dalek` 4.1.3）。
  按根因修，没有加忽略名单：`d3a54d62` 把 `x25519-dalek` 升到 3.0.0（带 `curve25519-dalek` 5.1.0、`fiat-crypto` 0.3.0），API 不变。线上协议没变：`ios/Fixtures/wire-v1/crypto.json` 用固定密钥算出共享密钥与派生密钥，
  Rust 一侧生成、Swift 一侧（CryptoKit）校验同一份文件，该文件没改，新依赖下 Rust 与 Swift 的测试都通过。[CI 46292752976](https://github.com/Naituw/AskHuman/actions/runs/46292752976) 8 项全绿，约 25 分半（`aarch64-apple-darwin` 最后结束）。
- **用户点头这一步**：CI 全绿后我按流程通过 AskHuman 带着发布说明与开关范围问了「打 tag 并发布吗」。那时他开着离开模式，汇报被存成待阅汇报（02:30），我没有打 tag。
  他 2026-11-30 10:18 读到后答「继续发布」；同一份汇报里的第二个问题（发布后他这台机器上的开关放开还是关掉）他没回答，开关保持开启（我验证时开的），在最终报告里写明了。
- **打 tag**：注解 tag `v0.18.3` 指向 `d3a54d62`（不是 iOS 构建 33 归档的 `1de5fa8a`，两者 `ios/` 没有差异），只推了这一个 tag（没有 `--tags`，没有 `scripts/publish.sh`）。
  推送前确认过：远端没有 `v0.18.3`，五处版本号一致，`.github/workflows`、`todo-sync-helper`、打包脚本自 v0.18.2 起除版本号外没改。远端那个更早就在的 `ios-testflight-21` 标签没有动（见 `PROGRESS.md`）。
- **发布结果**：[Release 46340211511](https://github.com/Naituw/AskHuman/actions/runs/46340211511) 全部成功，10:19:59 到 10:33:56（北京时间）约 14 分钟：辅助组件构建与公证 1 分 43 秒，四个平台构建，两个 macOS 的 Developer ID 签名一次通过，
  npm 发布 1 分 10 秒（四个平台包在前，主包最后）；Release 10:33:53 发布，非草稿、非预发布，四个二进制归档和 `SHA256SUMS` 都在，用的是 `docs/release-notes/v0.18.3.md` 的覆盖文件。
- **核验**：四个归档都通过 `SHA256SUMS`。Mac ARM64 与 Intel：`codesign --verify --strict` 通过（Developer ID Application: Maintainer，TeamID `DMJXDB9H6Q`，hardened runtime，带时间戳）。
  Mac ARM64 在隔离的 `HOME` 与 `ASKHUMAN_HOME` 里运行：`--version` 为 v0.18.3，`todo-sync resource-info --require-bundled` 给出内嵌组件版本 0.18.3、协议 1，`todo-sync resource-verify` 通过。
  **发出去的二进制里开关的默认行为**也核过：全新的家目录里 `experimental.agentNotes` 为 false，`--agent-help` 与 `--help` 都没有 `--async`，`--async` 报「错误: 未知选项 --async」（退出码 1）；
  `config set experimental.agentNotes true` 之后 `--agent-help` 出现「非阻塞留言（--async）」一节，`--help` 多一行 `--async`；隔离目录里没有起 Daemon。Linux 与 Windows 只用 `file` 认出是 ELF / PE。
- **npm**：发布日志里五个包都打印了 `+ …@0.18.3`。主包发布后约 2 分钟，`npm view askhuman` 与 `@humaninloop/darwin-arm64` 已是 0.18.3，另外三个平台包的 `latest` 还停在 0.18.2，到约 3 分半才全部跟上
  （`linux-x64` 的版本文档请求在那之前一会儿还是 404，不到一分钟后变 200），与 v0.18.2 一样是注册表的延迟，没有重发。隔离目录、全新缓存里 `npm install askhuman@0.18.3` 装上主包与 `darwin-arm64`，其 native binary 的 SHA-256 与 GitHub 下载包一致，经 npm 的入口 `AskHuman --version` 为 v0.18.3。
- **没验证**：Intel Mac 的发布二进制没有运行（这台机器没有 Rosetta）；Linux、Windows 的没有运行；没有实际走一遍应用内自更新到 0.18.3；
  留言在真实手机、Telegram / 钉钉 / Slack、Windows / Linux 上的表现，以及真实 Agent 里的 hook 送达与「唤醒」仍如上面各条所记，没有为发版重新验证。
- **iOS**：构建 33 与 Mac 版本同日发出（Internal、Friends、Public），记录见 [ios-channel.md](ios-channel.md)（`docs/plans/ios-channel.md` 的「2026-11-30：TestFlight 内部与外部构建 33」）。
