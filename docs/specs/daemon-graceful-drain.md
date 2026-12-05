# 需求：Daemon 优雅排空换新（graceful drain）

> 2026-11-09 新增可恢复换新路径。自身更新在调用和窗口均支持恢复时保存原题并直接交接，
> 不再等待人类作答。能力不足时保留旧服务并接收兼容新题，待旧调用结束再交接。
> 本文的排空流程继续定义显式 stop/restart、协议不兼容让位与旧版迁移边界，
> 可恢复更新的状态、失败重试及验收见 [即时换新](daemon-live-update.md)。


> 状态：已实现并用于 Daemon 换新、stop 与 restart。2026-10-22 补充「多份二进制互相顶替」的刹车与可观测性：D10–D12、§6（`daemon/restart_guard.rs`、`cli/install_check.rs`）。
> 2026-11-15 补充 daemon 被渠道建连卡住后整体不应答的事故修复：D15–D17、§9。
> 关联计划：`docs/plans/daemon-graceful-drain.md`
> 影响面：Daemon 生命周期（`daemon/mod.rs`）、IPC 协议消息（`ipc/mod.rs`，仅增量字段/枚举值，PROTOCOL_VERSION 不变）、CLI 客户端（`client/mod.rs`）、`daemon stop/restart/status` 子命令、`scripts/install.sh`（及 `install-windows.ps1`）。**不改**正常提问流程的任何行为、stdout 契约、退出码语义。

## 1. 背景

多个 Agent 并行开发本项目时，任一 Agent 跑 `install.sh` 更新 `~/.local/bin/AskHuman` 后，下一个连进来的客户端握手（Hello）会让 Daemon 发现「盘上二进制指纹 ≠ 启动时指纹」→ 判定过时 → **立即** `shutdown.notify_one()` 退出。后果：

- 其他 Agent 正在等待人回答的 `AskHuman` 调用被掐断，CLI 报 `daemon connection lost`（退出码 3）；
- 对应的弹窗成僵尸窗、IM 卡片成无主卡片（虽有 2 秒兜底窗口把卡片收尾为 Cancelled，但提问本身已失败）；
- `daemon stop` / `daemon restart` 同样是立即终止，会打断在途请求。

同时受 IM 平台限制（同一应用同时只能有一条长连接），**不能**用多 Daemon 并存来解决。

## 2. 目标

以下描述排空路径。兼容的自身更新保存原题后短暂交接，新提问正常受理，见[即时换新](daemon-live-update.md)。

- Agent A 的提问挂起中（等人作答），Agent B 安装新二进制并再次提问：A 完全无感；B 的 CLI 打印等待提示并阻塞，待 A 的请求完结、旧 Daemon 退出后，自动拉起新 Daemon 并正常弹出 B 的提问。
- 人始终拥有「立即换新」的强制手段（明知会打断在途请求）。

## 3. 已确认决策

| 编号 | 决策项 | 结论 |
|---|---|---|
| D1 | 总体方案 | 兼容的自身更新采用[即时换新](daemon-live-update.md)，保存原题并短暂交接。新版服务遇到缺少恢复能力的旧调用或窗口时继续受理兼容新题，待旧调用结束再交接。显式 stop/restart、协议不兼容让位及首次旧服务迁移继续采用下述安全排空流程，排空期拒绝新 Submit |
| D2 | 新提问的等待行为 | **无限等待**（不超时放弃），CLI 在等待期间**周期性输出 stderr 提示**：剩余在途请求数 + 「回答现有弹窗后本问题会自动弹出」+ 强制换新命令提示（`AskHuman daemon restart --force`）。等待不消耗既有的「提交重试次数」预算 |
| D7 | 等待的结束条件（2026-09-16 修正） | 等待按**实例**判定，而非按「连不上」：CLI 记住排空中 daemon 的 pid，每 500ms 查 `Status`；`Status` 无应答、**pid 变化**或 **不再 draining** 三者任一即结束等待、转向新 daemon 提交。剩余在途数只取自 pid 匹配的旧 daemon。原因：旧 daemon 退出后 ≤1s 内新 daemon 就会被任一 `ensure_running()` 调用方（agent hook、GUI Host、其他等待中的 CLI）拉起，只测连通性的 CLI 会把健康的新 daemon 当成仍在排空而永远等下去（实测有 CLI 卡了 3 天）。`daemon stop/restart` 的 graceful 等待与 `wait_until_down` 同样按 pid 判定 |
| D8 | 拉起串行化 | `ensure_running()` 的「拉起 + 等就绪」段跨进程持 `~/.askhuman/spawn.lock`，拿锁后先重新握手；macOS 上 launchd 仍报任务进程存活时不 `bootout`（bootout = SIGTERM，会杀掉兄弟进程刚拉起、可能已受理请求的实例），仅在等就绪超时后才以替换模式重拉，保留对失活实例的自愈 |
| D9 | SIGTERM 语义 | Daemon 收到 SIGTERM（launchd bootout / 登出 / `kill <pid>`）等同 graceful `daemon stop`：有在途请求则进入 drain，否则立即退出；两种都写 daemon.log。launchd 的 exit timeout（5s）仍会在其后 SIGKILL，故 bootout 触发的 drain 有界 |
| D3 | stop / restart 语义 | `daemon stop` / `daemon restart` **默认也走 graceful drain**（有在途请求时等待其完结，期间拒新提问）；新增 `--force` 标志 = 立即终止（即旧版行为，在途请求按现状收尾为 Cancelled） |
| D4 | 可观测性配套 | `daemon status` 显示 draining 与在途数。安装脚本提示支持恢复的提问将自动重连，旧调用安全结束后换新。窗口与 iOS 显示简短更新/恢复状态，技术原因写内部日志 |
| D5 | 协议演进 | （当时的状态；现行协议号及何时 +1 的规则见 `docs/overview.md`「IPC 协议号」与本文 D10。）`PROTOCOL_VERSION` 保持 1（全部为增量演进，新旧消息互相可解）：`HelloStatus` 增 `Draining`；`ServerMsg` 增 `Draining { active }`（Submit 被拒时回复）；`ClientMsg::Stop` 增 `force: bool`（serde default，旧 Daemon 解析时忽略额外字段）；`StatusInfo` 增 `draining: bool`（serde default）。过渡期边界：**旧二进制 CLI** 收到新枚举值会解码失败 → 按现状报 `daemon connection lost` 退 3，可接受（正常流程下旧 CLI 不会再发起新握手：盘上已是新二进制） |
| D6 | 首次升级例外 | 本特性发布后的**第一次**升级仍由旧代码的 Daemon 主导（立即退出、打断在途），无法避免；其后所有升级享受 drain |
| D10 | 互相顶替的刹车（hold，2026-10-22） | 同一对二进制（按内容指纹）10 分钟内已互相顶替 ≥2 次后，第 3 次起 Daemon **不再**因「客户端二进制与自己内容不同」而让位：回 `HelloStatus::Ok`，照常服务该客户端（同一协议号、内容不同的客户端共用当前 Daemon）。只拦这一种让位：自身盘上二进制被换（那是升级）、客户端协议号不同、`ASKHUMAN_DAEMON_AUTORESTART=0` 的行为都不变。hold 的状态：内存里一份「粘性」状态（任何内容不同的客户端 Hello 都续期，30 分钟没有这种 Hello 即结束，Daemon 退出即清），外加持久化的换新历史 `~/.askhuman/state/daemon-restarts.json`（≤50 条 / ≤24 小时），让刚重启的新 Daemon 立刻重新推出 hold、不参与新一轮互顶。`daemon stop` / `daemon restart` 会清掉历史（人为重置）。连装新构建每次都是新内容，凑不成「同一对」，不受影响。分析见 §6 |
| D11 | 协议号不同的客户端永不 hold | 旧协议号客户端收到 `Restarting` 后会等待并最终以替换策略（`SpawnPolicy::Replace`）杀掉仍存活的 Daemon，也解码不了新版消息，让它们与新 Daemon 共存没有安全的办法，所以协议号不同永远让位。由此也要求**同一协议号内必须保持互通**（hold 之后，同号不同内容的二进制会真的互相通信）：新增枚举变体、改字段含义等会让旧端出错的改动都要 +1，见 `docs/overview.md`「IPC 协议号」 |
| D12 | 可观测性（2026-10-22） | 每次让位都在 `daemon.log` 写明原因（`client binary differs` / `own binary changed on disk` / `protocol version differs`）、客户端版本 / 协议号 / pid / 路径，以及 Daemon 自己的 exe 与指纹；`started` 行带 `exe=` 与 `fp=`；hold 开始写一行详细说明，之后至多每 5 分钟一行。`daemon status` 增 `binary` 行与 hold 警告；`StatusInfo` 增 `exePath` / `fingerprint` / `binaryConflict`（都带 `serde(default)`，新旧互相忽略）。`AskHuman doctor` 增 Install 小节，`doctor install [--warn-only] [--json]` 可单独运行：列出 PATH 上的各份二进制（按内容指纹区分，npm shim 解析到真实平台包），指出排第一的是哪份，并提示 ① 当前二进制被 PATH 里更靠前的另一份遮蔽 ② PATH 上有内容不同的多份 ③ Daemon 来自另一个文件 ④ hold 正在生效；并列出近 1 小时的换新记录。指向同一个文件的多个入口（例如 `~/.local/bin/AskHuman` 是链到 npm 包内二进制的符号链接，装一次所有名字同时更新）算同一份、不报警：单文件布局本身没有不一致，`install.sh` 照常写到链接指向的文件。`install.sh` 装完后调用 `doctor install --warn-only`（无冲突时静默；Dev Instance 只跳过 PATH 比对）。不做托盘 / 菜单栏提示；Windows 脚本与「hooks / MCP 配置里写死路径」的扫描之后再做（见 `docs/PROGRESS.md`） |
| D13 | daemon 自持的错误卡不算在途请求（2026-11-03） | Agent 最终失败的错误卡（`native_request_id` 以 `failure:` / `failure-control:` 开头）是 daemon 替用户持有的卡，没有调用方在等，最长挂 24 小时；若计入「在途请求」，用户这时换新会让所有新提问排队到有人回答这张卡为止。`RequestRegistry::active_count()`（排空判定、`daemon status`、SIGTERM / `daemon stop` 是否排空）因此不计它们（菜单栏图标与「待答」列表用 `in_flight_count()`，仍计入）；卡自己写入 `~/.askhuman/state/failure-cards.json`，关停时（accept 循环退出后、取消请求之前）冻结该记录，新 daemon 启动后恢复。见 `docs/specs/agent-failure-inbox.md` §5.1 |
| D14 | 自身更新必须自行接班 | 自身盘上二进制替换由 daemon 负责。支持恢复时直接交接并接管原题，旧调用能力不足时保持服务直到可安全交接。Unix exec 稳定安装入口，Windows 使用有界接班进程。显式 stop、SIGTERM 与闲退保留停止语义，单轮失败有界并由程序恢复与重试。详见[即时换新](daemon-live-update.md)及[更新接班](daemon-update-and-failure-recovery.md) |
| D15 | 渠道建连不挡读者（2026-11-15） | 每条渠道连接（四个 IM Router、iOS Gateway）放在 `ConnSlot`（`daemon/runtime/conn_slot.rs`）里：已发布的连接由 `std::sync::Mutex` 保护且从不跨 `await`，建连另由一把独立的异步门串行。`Status`、托盘、关停读槽因此**从不等待建连**。建连开始（排队之前）时记下槽的代数，入槽时复核：建连期间被失效（配置变更、关停）的连接不会装进槽；交接标志由入槽时的 `suspended` 判定在槽的锁内再读一次。更新交接的准备与渠道自动识别用 `settled()` 等进行中的建连落地，等待时间由各连接自己的超时限定。见 §9 |
| D16 | 握手有时限，沉默的 daemon 会被替换（2026-11-15） | 客户端对 daemon 的 Hello / Status / Stop 各在 5 秒内（连接、写、读合计）必须完成。超时是 `ErrorKind::TimedOut`，表示「活着但不应答」，与「不在」（`Ok(None)`）和「应答错了」分开。Hello 路径（`ensure_running`）把无应答当作无 daemon，沿既有的拉起阶梯（`ReuseAlive` → 5 秒就绪超时 → `Replace`）。提问 / 确认的恢复路径（`client::recovery`）改用 Status 探测：连续两次沉默才替换，第二次探测在拉起锁下进行，锁必须真的拿到，且 `daemon.json` 的 `(pid, started_at)` 仍是被诊断的那个实例，所以别的客户端刚拉起的后继不会被当成沉默者。恢复路径拒绝替换（没拿到锁、实例已变）后，调用方接着走 Hello 路径，那条阶梯的条件是既有的、更弱的（拿不到锁照样往下走，也不核对实例），所以这些条件约束的是恢复路径自己，不是替换的唯一入口（已知缺口，见 `docs/PROGRESS.md`）。其余会把「无应答」当成「不在」的调用方各自区分：`daemon stop` 对沉默的 daemon 报「运行中但不应答」并以 1 退出，不报 not running；Windows `update prepare` 把沉默当作仍在运行，拒绝报告就绪（排空等待中则继续等并说明）。替换（launchd bootout + bootstrap）只在 macOS 上做；Linux / Windows 没有服务管理器可以替换，只得到有界的超时与重试。这是对「沉默」的恢复手段，不是根因修复（根因由 D15 消除）。见 §9 |
| D17 | 测不出的指纹不算变化（2026-11-15） | 指纹读失败（例如文件描述符耗尽 `EMFILE`）得到 `Fingerprint::UNKNOWN`（哈希为 0），它不是可比较的值：「盘上二进制变了吗」的比较（`differs_from`）把未知当作没有差异，「是不是同一个二进制」的身份闸（`same_as`：交接、Dev 对端校验）把未知当作不同，两个方向都向安全一侧失败；读失败也不写入 `binhash.json`，旧版缓进去的零哈希项会被忽略并自愈。启动时测不出自己的指纹，daemon 在日志里写明更新检测对本进程关闭 |

## 4. 约束与既有规则（不可破坏）

- **在途请求体验零变化**：排空期内，其 CLI 连接、GUI Helper 连接（GuiHello 凭 token）、IM 卡片交互全部照常；多渠道抢答、CLI 断开取消等语义不变。
- **单 Daemon 不变**：排空期旧 Daemon 持有 IM 长连接直至退出；新 Daemon 在旧的完全退出（释放 flock 与 socket）后才启动，不存在双连接窗口。
- **无在途请求时行为同现状**：stale 握手 → 立即退出换新，不引入额外延迟。
- **空闲退出、配置热加载等既有机制不变**。
- 排空期 `Detect`（设置窗口自动识别 userId）不接：客户端握手即得 `Draining` 而回退进程内识别（与现状「Daemon 不可达即回退」一致）。

## 5. 验收标准

1. 终端 1 发起 `AskHuman` 提问（不作答）；终端 2 跑 `install.sh` 后再发起提问：终端 2 打印等待提示并阻塞、不弹窗；终端 1 的弹窗 / IM 卡片仍可正常作答；作答后旧 Daemon 自动退出，终端 2 的提问在新 Daemon 上正常弹出并可完成。
2. 等待期间 stderr 周期性（约 30s）出现提示，含剩余在途请求数、「回答后自动弹出」说明与 `daemon restart --force` 提示。
9. 旧 daemon 退出后新 daemon 被其他进程抢先拉起（如 agent hook）：等待中的 CLI 在 ≤500ms 内转向新 daemon 提交并弹窗，不再无限等待；多个等待中的 CLI 同时拉起时不会互相 bootout 杀掉对方的 daemon，daemon.log 不出现「只有 started 没有 stopped」的换 pid。
3. 排空期 `daemon status`：显示 draining 状态与在途请求数；`im conns` 照常。
4. `daemon stop`（有在途）：打印等待进度，drain 完结后退出；期间新提问被拒并等待。`daemon stop --force`：立即退出，在途请求 IM 卡片收尾为 Cancelled（现状行为）。
5. `daemon restart` 默认 drain 后换新；`daemon restart --force` 立即换新。
6. `install.sh` 在 Daemon 有在途请求时输出提示文案，安装流程照常完成，不强杀。
7. 无在途请求时：升级后下一次提问立即换新成功（与现状等同）。
8. 回归：单 Agent 正常 ask（弹窗 / IM / 文本回退）、`daemon status/logs`、空闲退出、`Detect` 全部不变。
10. 两份内容不同、协议号相同的二进制 A、B 轮流当客户端：A→B、B→A 两次让位照常发生；之后再来一个 B 时 Daemon 不让位，`daemon.log` 出现 `restart hold` 行，`daemon status` 显示 `binary` 行与 hold 警告，B 的请求照常受理、不触发排空。
11. hold 期间，没有 hold 逻辑的旧版客户端（同协议号）握手与 `daemon status` 照常工作（新字段对旧端被忽略）。
12. Daemon 自身盘上二进制被换：照常排空 / 换新，`daemon.log` 写 `binary on disk changed; draining for restart (exe=… fp x -> y)`，历史记 `trigger: disk`，不受 hold 影响。
13. Daemon 自行退出后，10 分钟窗口内新起的 Daemon 对第一个内容不同的客户端直接 hold；`daemon restart` 清掉历史后，同一对二进制重新只发生一次让位。
14. 连续安装多个新构建（每次内容都是新的）永远不触发 hold。
15. `doctor install` 在真实环境里指出 PATH 遮蔽；多个入口指向同一个文件（如 `~/.local/bin/AskHuman` 链到 npm 包内二进制）时不报警；`--warn-only` 无冲突时无输出；Dev Instance 里跳过 PATH 比对但仍报告 hold 与换新记录；`install.sh` 末尾调用它。

## 6. 多份二进制互相顶替（2026-10-22 补充）

**现象**：同一台机器上装了两份内容不同的 AskHuman（常见：npm 全局安装与 `install.sh` 本地构建，或别的工具捆绑的旧 CLI）。握手只比内容指纹（`daemon/lifecycle.rs`），两份二进制的客户端轮流连接时，Daemon 每次都判定「过时」而让位，客户端再用自己的二进制拉起新 Daemon，另一份的客户端稍后又来一遍：IM 长连接反复重连，新提问被排空挡住，一方的提问要等另一方作答。`daemon.log` 里实测出现过同一协议号下十几次来回换新，期间 IPC 类型并没有变化。

**为什么不能只靠提示**：升级（盘上二进制变了）与「两份二进制并存」在握手上是同一件事——客户端指纹 ≠ 自己指纹。区别只能靠历史判断：升级是一次性的，每次都是新内容；并存则是同一对内容来回出现。

**判定（D10）**：Hello 发现过时时先分类——自身盘上二进制变了 → 升级，让位；协议号不同 → 不可共存（D11），让位；否则是「内容不同的客户端」：在换新历史里数这一对指纹（任一方向）10 分钟内的互换次数，已有 2 次就 hold。让位前把原因、客户端和 Daemon 的信息写进 `daemon.log` 与历史文件（D12）。

**hold 之后**：同号客户端共用当前 Daemon，各自的二进制不再触发换新。代价是客户端与 Daemon 的实现版本可能不同，所以 `PROTOCOL_VERSION` 的纪律成为硬约束（D11）。hold 在 30 分钟内没有内容不同的 Hello 后自行结束；Daemon 自己退出时内存状态消失，但 10 分钟窗口内新起的 Daemon 会按历史立刻重新 hold；`daemon stop` / `restart` 是人为重置，会清掉历史。

**不在范围内**：hooks / MCP 配置里写死的 AskHuman 路径与 Daemon 实际二进制的比对；托盘 / 菜单栏警告；Windows 安装脚本。

## 7. Linux 保留映像与安装入口（2026-10-30 补充）

Linux 安装以原子交换保留仍在运行的 ELF 后，`current_exe()` 会指向
`.askhuman-install-<pid>-<nonce>/AskHuman`。运行版本的启动指纹、Hello 身份和与 daemon
配套的 Popup 子进程继续使用此映像；daemon 的 15s 轮询及 Hello 中的 `own_changed` 则读取
进程启动时缓存的安装入口（`executable::launch_path()`），不能再用保留映像判断盘上是否更新。
因此保留旧 ELF 不会掩盖升级，也不会把本机安装升级误分类成可 hold 的多份二进制互顶。

合并 Popup、独立冷 Popup 和独立预热 Helper 都由原生启动代码显式传递一次性的安装入口上下文。
子进程在 `main` 的线程初始化前取走并清除它；只接受内部 GUI 角色，以及与当前映像相同或与
保留目录同属一个安装目录的绝对入口。该上下文不是用户配置，也不代替既有 IPC token 认证。
普通 CLI/MCP、外部命令不会继承有效覆盖；Dev re-exec 另行清除上下文，使用目标工作树的入口。

独立 daemon、GUI Host、MCP 提问子 CLI、设置内测试提问和重启设置都从安装入口启动。
GUI Host 的盘上监听与重启同样使用安装入口，启动身份则仍取实际运行映像；两者可以是不同构建。
这些调整不改变 IPC 消息或协议号，也不修改排空、在途草稿与首答胜出的语义。

## 8. 协议号 4 → 5 的升级过渡（2026-11-03 补充）

Cursor 新建任务把「Agents 窗口路线」的操作通过新增的 `ClientMsg::CursorDesktop` / `ServerMsg::CursorDesktop`
（`CursorDesktopOp` / `CursorDesktopResult`，与 Codex 的同构消息并列）送到 Daemon，新增枚举变体旧端无法解码，
按 D11 把 `PROTOCOL_VERSION` 从 4 提到 5。过渡期的行为与此前每次 +1 相同，没有新增机制：

- 新客户端（协议号 5）握手遇到旧 Daemon（4）时，由旧 Daemon 回 `Restarting` 并按 D1–D4 排空：在途提问完成、新提交被拒后由客户端等待新 Daemon，不丢已显示的提问与草稿。
- 旧客户端（4，例如另装的旧版 CLI）连到新 Daemon 时同样按 D11 让位，不会与新 Daemon 并存；两份不同协议号的二进制并存时，Daemon 会随调用方互相顶替，直到旧版被升级。
- 同一协议号内的互通不受影响：本次的消息只在 `__cursor-desktop` 隐藏入口和 GUI 的 Cursor 新建任务调用，旧客户端不会收到它。

不改排空、在途草稿与首答胜出的语义。

## 9. 渠道建连卡住时 Daemon 仍然应答（2026-11-15 事故补充）

2026-11-15 11:21 一次即时换新（exec）之后，新 daemon 的 Slack 路由器建连卡在 WebSocket 握手上。
`ensure_*_router` 持着路由槽的异步互斥锁等建连，`Status`（`active_im_connections`）要锁同一把槽，
于是 `Status` 从此不再应答。CLI 的 Hello / Status 没有上限，之后每个提问、每个 hook 都挂在这个沉默的
daemon 上，约两小时。其间合并作答宿主因「启动超时」每约 6 秒被重拉一次，被放弃的宿主从不被终止，
文件描述符耗尽；读自身二进制指纹也失败，全零指纹与启动指纹用 `!=` 比较，daemon 又误以为盘上二进制变了
而进入排空。四个互相独立的缺陷，各自把一次网络卡顿放大成整机挂起，所以各自修，只修一部分的话下次换个原因仍会再挂：

| 缺陷 | 修法 |
| --- | --- |
| 读者等建连：`Status`、托盘、关停、交接准备与建连抢同一把锁 | D15：`ConnSlot`，读者从不等建连；iOS Gateway 用同一个槽 |
| Slack / 钉钉 / 飞书的 WebSocket 握手没有上限 | `channels::health::connect_websocket` 给整个握手（TCP、TLS、升级）15 秒上限，超时是普通建连失败，沿用既有退避、日志与渠道健康上报；飞书首个应用层 ping 最多等 5 秒 |
| 客户端握手没有上限，沉默的 daemon 挡住所有调用 | D16 |
| 弹窗宿主被放弃后不终止，各启动路径又没有共同的预算 | [统一作答窗口 §22](popup-request-inbox.md#22-宿主启动失败的收束2026-11-15) |
| 测不出的指纹被当成「变了」 | D17 |

**哪些是根因修复，哪些是恢复手段**：D15、WebSocket 握手上限、D17 与宿主启动失败的收束消除各自的放大环节；
D16 的「替换沉默的 daemon」是恢复手段，它不能让一个卡住的建连变快，只保证下一个客户端不会陪着一起挂。
因此它刻意保守：连续两次沉默、拿到拉起锁、`daemon.json` 仍指向被诊断的实例，三者同时成立才替换。

**不在此次范围**：Hello 之后的数据交换（提交请求、读取结果）仍无上限，那里的等待是正常的（人在作答）；
Linux / Windows 不能替换沉默的 daemon；本次也没有提高进程的文件描述符上限。其余延期项见 `docs/PROGRESS.md`。

补充验收（接第 5 节）：

16. 任一 IM Router 的建连卡住（网关收下 TCP 后不应答）时，`AskHuman daemon status` 与 `im conns` 仍在 5 秒内应答，
    其他渠道与弹窗照常受理（`status_is_answered_while_a_channel_is_still_connecting`）。
17. 对一个收下连接却不应答的 daemon，Hello / Status / Stop 各在 5 秒后以超时返回而不是挂起；
    macOS 上提问的恢复路径在两次探测都沉默后替换它；第二次探测已有应答、拉起锁没拿到、`daemon.json` 换了实例时都不替换。
18. 指纹读失败（模拟文件不可读）不触发排空，也不被写进 `binhash.json`；身份闸对两个都测不出的指纹判为不同。

实测（macOS，2026-11-15）：用一次性 `ASKHUMAN_HOME`（独立 launchd 标签）加一个本机假 Slack（`ASKHUMAN_SLACK_API_BASE`，
可在运行中把 Socket Mode 地址切到「收下 TCP 却永不应答」的黑洞），对同一场景分别跑事故当天的旧构建与修复后的构建：

| 场景 | 旧构建（事故当天） | 修复后 |
| --- | --- | --- |
| 启动时 Slack 握手卡住 | `daemon start` 超过 60 秒不返回（被测试的 60 秒上限截断），`daemon status` 20 秒内不应答 | 立即启动，`status` 即时应答，握手 15 秒后以「timed out after 15s」失败并重试 |
| 持有在途提问时即时换新（exec），同时握手卡住（事故原链路） | 换新后 20 轮 `status` 全部挂起，观察的两分半钟内没有恢复 | 70 轮全部即时应答，在途提问保留，每 15 秒一次建连失败 |
| daemon 被 SIGSTOP（收下连接，不读不写） | 提问挂起超过 45 秒（测试上限），daemon 不被替换 | 15 秒内提示并替换，新 daemon 应答，提问继续 |
| daemon 被 SIGSTOP 时 `daemon stop` / `daemon stop --force` | 两者都挂起超过 25 秒（测试上限） | 各 10 秒内返回 1：「running but not answering」，不再说 not running；`daemon restart` 26 秒内换上新 daemon（本行用修复后的 debug 构建实测） |
| 二进制不可读（`chmod 000` 并清掉哈希缓存） | 误判「盘上二进制已变」，进入排空，之后每 2 秒重试换新 | 无排空，daemon 照常服务 |

替换沉默的 daemon 不丢在途提问：被卡住的 daemon 被 launchd 终止，或收到 SIGTERM 进入排空后被终止，新 daemon 都从恢复存储取回
在途提问（日志里同一请求在新进程里再次 accepted，`status` 显示仍在途），等待中的 CLI 没有退出。
弹窗宿主的启动收束靠 `daemon::server_impl::inbox` 里起真实子进程的测试验证，没有图形界面的端到端记录；
Linux / Windows 没有实机记录。

## 10. 协议号 5 → 6 的升级过渡（2026-11-16 补充）

Antigravity 新建任务新增 `ClientMsg::AntigravityDesktop` / `ServerMsg::AntigravityDesktop`（设置页与命令行管理 sidecar）
以及 sidecar 进程与 Daemon 之间的 `ClientMsg::AntigravitySidecar` / `ServerMsg::AntigravitySidecar`，
新增枚举变体旧端无法解码，按 D11 把 `PROTOCOL_VERSION` 从 5 提到 6。过渡期的行为与此前每次 +1 相同，没有新增机制：

- 新客户端（协议号 6）握手遇到旧 Daemon（5）时，由旧 Daemon 回 `Restarting` 并按 D1–D4 排空，不丢已显示的提问与草稿。
- 旧客户端（5）连到新 Daemon 时按 D11 让位，不会与新 Daemon 并存。
- 两条新消息只出现在 `__antigravity-desktop` 隐藏入口、`agents sidecars` 命令、GUI 设置页的 Antigravity 卡与 sidecar 进程里，旧客户端收不到它们。
- **sidecar 进程是特例**：它由 Antigravity App 在打开时按清单里的路径启动，装好新版 AskHuman 之后旧进程可能继续跑好几天。所以它的连接**不发 `Hello`**——否则旧构建的 sidecar 一连上就会让新 Daemon 让位——也不保活（不抬 Daemon 的活动计数）。它第一帧自报家门，带自己的链路版本 `LINK_VERSION`：版本比 Daemon 旧时 Daemon 回「拒绝并要求重启」，sidecar 退出，App 按 `restart_policy: always` 用磁盘上的新二进制重新拉起；版本比 Daemon 新时只拒绝、不要求重启。链路帧的演进因此不占 `PROTOCOL_VERSION`。
- 旧 Daemon 收到新 sidecar 的第一帧会解码失败并关闭连接；sidecar 按上限为 10 秒的退避重连，等 Daemon 换新后即可连上。

不改排空、在途草稿与首答胜出的语义。

## 11. 协议号 6 → 7 的升级过渡

v7 按来源 Mac 寻址。接管 v6 Popup Host 时仅让它完成原有本机表单，空闲后换新。支持 desktopProtocol 7 和 multiplexCheckpoint 1 的后继从 schema v5 的 metadata 恢复镜像、草稿绑定与在途提交。向旧版本让位要同时等本机调用、远端表单和未确认提交排空。显式 stop 仅在本机分离镜像，来源 Mac 的请求继续等待。
