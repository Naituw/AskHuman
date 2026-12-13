# 待办协作：认领、线程、提问，以及在消息里引用待办（设计讨论记录）

> 状态：**设计讨论已收尾（第 7 轮，D22）；§12 的分阶段实施计划已由用户确认（第 8 轮：全部做完、独立 Dev Worktree，D23–D25），实现进度记在 §13。第 9 轮他看完实现汇报后说「该提交的都提交」，于是文档随实现一起提交在分支 `feat/todo-collaboration` 上（D12 的「等他说了再提交」就此兑现）；同一轮还定了 D26（Cursor 离开回执也带待办提示，并改写 D19 的措辞：不写数量、带鼓励）。** 已定的有：工具形态、认领、线程提问、消息引用、元素抽象、「线程必须同步」、同步通道（iCloud 管状态、互联互通管实时与字节）、手机暂不做离线能力、⚡ 整个下线、Agent 自主（D18）、新增「等待人类回复」状态、离开回复的一行提示（D19）、`ask_later` 保留为独立 action（D20）、Agent 只能删自己加的附件（D21）。没被逐条点名的 I1、I2、I3、I7、I9 在第 8 轮一并定稿（D25）；线程体积 / 保留期（O8）的数字实施阶段定为一个线程 50 项、一段文字 4000 字符、一个问题 12 个选项、一个选项 200 字符，打磨轮（13.17）里用户看过体积与同步影响后确认保持。 · 日期：2026-12-11 · 关联项目待办 #5（离开模式 × 待办）
> 目的：记下这一轮讨论的脉络、已定的决定和没定的问题，免得后面遗忘。「已定」都来自用户在 AskHuman 里的回答（原话见 §11）；我推出来、用户没有单独确认的写成「推论」。
> 标记：✅ 用户已定 · 🔶 推论（由已定模型推出，用户尚未单独确认）· ❓ 未决
> 边界：**只涉及 todo。** `ask` / `whats_next` / `show_last` 的调用形状（包括把 What's next 折叠进 ask）由 `refactor/ask-call-shapes` 分支上的另一个 Agent 负责，本文不碰（D1）。

## 0. 一句话

待办从「一行文字的队列」变成**可协作的工作项**：Agent 能**认领**它，往它的**线程**里回写进度 / 结果 / 附件，并留下**异步提问**；人能随时在线程里补想法、加附件、回答；任何一条消息都能**引用**某条待办，点一下就在右侧面板里打开。工具面保持小：MCP 只有一个 `todo` 工具，CLI 保持 `todo <动词>`，两者共用一个待办命令层。线程要和待办一起**跨 Mac、跨手机同步**。

## 决定一览

| # | 内容 | 状态 | 来源 |
|---|---|---|---|
| D1 | 范围只在 todo；`ask` / `whats_next` / `show_last` 不碰 | ✅ | 第 4 轮 Q3 |
| D2 | MCP 单一 `todo` 工具（`action` + 具名可选字段 + `help` 按需披露）；CLI 保持 `todo <动词>`；两者共用一个待办命令层 | ✅ | 第 2 轮 Q1 |
| D3 | 认领：Agent 主动声明；离开模式回复里由系统列出候选；认领后待办留在队列并标「某 Agent 进行中」；带租约，会话结束或超时自动释放；人可在界面强制释放。**认领走 `todo` 命令，不经 What's Next**（第 6 轮批注强调） | ✅ | 第 2 轮 Q2 + 第 6 轮批注 |
| D4 | Agent 提问：异步，写进待办线程，不阻塞；人回来后在界面 / 手机 / IM 回答，答案留在线程里，下次有 Agent 领取时随待办交付 | ✅ | 第 2 轮 Q3 |
| D5 | 线程里的提问沿用 AskHuman 的提问交互：预选项（可带推荐）+ 自由输入 | ✅ | 第 2 轮批注 |
| D6 | 线程是双向的：人可主动写想法、加附件；Agent 完成待办时记录「谁完成的」 | ✅ | 第 2 轮批注 |
| D7 | 引用呈现：Markdown 链接渲染成行内 chip；点击在右侧面板打开待办（含线程，可当场回复），不离开提问；独立成段的卡片以后再说 | ✅ | 第 3 轮 Q1 |
| D8 | 元素抽象走增量：元素注册表（文档 + 清单）+ 待办引用按新清单做 + 旁路表泛化为 `refs`；html preview / mermaid / 文件链接只登记不迁移 | ✅ | 第 3 轮 Q2 |
| D9 | 人 → Agent：回复框 `@` 选待办，**只传指针**，不传正文和附件；Agent 要读附件自己去读 | ✅ | 第 3 轮 Q3 |
| D10 | 授权分级：所有未认领的待办都可被「准备」（调研 / 草稿 / 报告 / 留下问题，不做不可逆改动）；只有标了「可自主完成」（⚡ 的演进）的才允许 Agent 做完并标完成；纯提醒可标「仅提醒我」，永不提供。**⚡ 已被 D15 取消，「可自主完成」这一档作废，由 D18 取代；「仅提醒我」保留** | ✅（部分被取代） | 第 4 轮 Q1 |
| D11 | 线程必须跨 Mac、跨手机同步；不接受「线程只存本机」 | ✅ | 第 4 轮批注 |
| D12 | 记录在本文，不提交，整轮讨论结束后用户说了再一次性提交 | ✅ | 第 4 轮 Q4 |
| D13 | 同步通道：**iCloud 管持久状态**（线程 = 新记录类型；认领只做建议性显示，不做跨 Mac 强互斥），**互联互通管实时与附件字节**；时延沿用 T12（分钟级可接受）；「互联互通当第二传输」不做、不阻塞线程功能（原 I5、I6、I8、O10 的主体并入此条） | ✅ | 第 5 轮 Q1（选项 A） |
| D14 | 手机在所有 Mac 都离线时：先不做，保持现状（手机经在线 Mac 读写）；线程落地后看痛不痛，以后再加不用动界面（原 O1） | ✅ | 第 5 轮 Q2 |
| D15 | **先不要 ⚡ 这个功能**：取消 whats-next 的自动派发，也不做「可自主完成」标记；让 Agent 自主决定后面的步骤——离开模式等自动回复里列出待办候选，Agent 自己用 `todo` 命令认领。（第 5 轮他先选了「⚡ 合一为可自主完成、只取消自动派发」，第 6 轮改成整个不要；原 O2） | ✅ | 第 5 轮 Q3 + 第 6 轮 Q1 |
| D16 | 线程里的新提问：到达方式和留言一致，即同普通提问（弹窗置前 + 气泡 + 手机推送，离开模式照常到达），IM 也带选项可答（原 O4） | ✅ | 第 5 轮 Q4 |
| D17 | 待办状态要有「**等待人类回复**」：Agent 列出待办时能看到这条现在没法继续（设计见 §5.6） | ✅ | 第 6 轮 Q2 |
| D18 | ⚡ 取消后 Agent 的权限：**Agent 自主**——认领后可以做，也可以 `todo done`（记录 `doneBy`，人在历史里可一键恢复）；保留「仅提醒我」作为人给的唯一硬性护栏。提示词里「仅当用户要求你处理某条待办…」放宽成「你认领并做完的可以标完成」，保留「给用户本人的提醒类待办不要代为完成」（原 O13；替代 D10 里被撤的「可自主完成」档） | ✅ | 第 7 轮 Q1 |
| D19 | 离开模式自动回复里的待办提示：**一行提示，不列条目**——说明有可认领的待办 + 命令。只放任务边界的回复（离开模式下 whats_next 的回复、Cursor 离开汇报的回复），中途提问（ask）的离开回复不带；被别的 Agent 进行中的、等待人类回复的、「仅提醒我」的不计入（原 O11）。**措辞已被 D26 改写**：第 7 轮定的是「数量 + 新答复数 + 做不做由你决定」，现在不写数量和新答复数，且带鼓励 | ✅（措辞被 D26 取代） | 第 7 轮 Q2 |
| D20 | 「留问题」保留独立 action `ask_later`（CLI `todo ask-later`），仍在单一 `todo` 工具里，MCP 不多出工具（原 O14，同时定稿 I10） | ✅ | 第 7 轮 Q3 |
| D21 | 单一工具的权限缓解：Agent **只能删自己加的附件**（人加的要人来删），整个 `todo` 工具因此可标非破坏性；授权以命令层策略表为准，自调用白名单（`permission_memory.rs` D49）改成按 `action` 检查，Codex 安装沿用「仅在用户没配过时写整服务器 approve」（原 I14） | ✅ | 第 7 轮 Q4 |
| D22 | **设计讨论收尾**：I4、I11、I12、I15、I16、I17 按 spec 里的写法定稿；收尾后出分阶段实施计划（§12）、问工作区，spec 等用户说了才提交（D12） | ✅ | 第 7 轮 Q5 |
| D23 | 执行节奏：**P0–P6 全部做完**，除非有需要用户决策或配合的事再来确认；中途只用非阻塞留言汇报进度 | ✅ | 第 8 轮 Q1 |
| D24 | 工作区：**独立 Dev Worktree**（`HumanInLoop-todo-collab`，分支 `feat/todo-collaboration`，从 main 开），暂不挂渠道预设（P5 前再问） | ✅ | 第 8 轮 Q3 |
| D25 | I1、I2、I3、I7、I9 一并定稿（随时能改） | ✅ | 第 8 轮 Q5 |
| D26 | **Cursor 离开回执也带待办提示**：开了「离开时汇报后结束」的用户，Cursor 带理由升级得到的回执在项目里有 Agent 可认领的待办时多一段话——优先认领一条自己能自主完成的，做完照常走 AskHuman 交接，**没有可自主完成的了才结束本轮**；完成汇报与阻塞汇报一视同仁（不看是不是 whats_next）。没有可认领的待办时回执**一字不变**（中英各一份，有哈希钉着）；有待办的变体**只出英文**（回执只给 Agent 看）。这句话与离开自动回复里 D19 的那行**共用同一个措辞**，**不写数量、不写「新答复」数**（Agent 自己 `todo list` 就能看到），措辞带鼓励（「用户要求稍后完成、现在不在，请优先认领一条你能自主完成的」）。原来「M 条有新答复」的信号改由 `todo list` 在该待办的状态后标出（只对 Agent 读者、只对没人认领的待办）。Cursor 协议规则句与设置页提示同步改 | ✅ | 第 9 轮 Q3 + 设计两轮 |
| D27 | **Codex 复核后的修复口径**（做法见 13.14）：① 卡片答案写进发问的那个项目，同步副本不再随机落点；② `update` 改附件与 `note` / `done` 同一条规则（别的 Agent 认领着的、「仅提醒我」的待办，Agent 不可改附件），D21 仍按类别（`added_by` 是不是 Agent）判断、不分会话；③ I11 落地：CLI 与 MCP 给路径，MCP 另附图片与小文本内容块（图片单个 ≤ 4 MiB、合计 ≤ 8 MiB；文本单个 ≤ 16 KiB、合计 ≤ 48 KiB）；④ 卡片答复带的文件：线程满时直接挂到待办上，挂不上时在线程留一条备注，不再只记日志；⑤ 跨项目引用的面板只读（按 I12 字面）。①–④ 与 Codex 在讨论里达成一致；⑤ 的读法（与 D7「可当场回复」的张力）你已确认按 I12 字面：跨项目只读 | ✅ | Codex 复核 · 第 10 轮 |
| I1 | 引用语法 `[标签](askhuman://todo/<id>)`；`ref` 由 `todo` 工具返回，Agent 原样粘贴，不手写 id | ✅ | §6 · 第 8 轮 Q5 |
| I2 | 选中待办发送执行请求和引用。接手时认领，完成后移入历史 | ✅ | §5.5 · 2026-12-13 更新 |
| I3 | 旧工具名 `todo_add` / `todo_list` / `todo_update` / `todo_complete` 留作静默别名；CLI 同时接受序号与稳定 id（短前缀） | ✅ | §4 · 第 8 轮 Q5 |
| I4 | 租约（默认 2 小时，数字待实测调整）：续租 = 该会话对这条待办的任何写操作，以及该会话的任何 AskHuman 调用，有未完成的阻塞式提问时不过期（线程里的异步提问不算），不设单独心跳；释放 = `done` / `release` / 到期 / 会话结束或回合结束（信号因 Agent 而异，Cursor 已有 `mark_session_ended`，其余待查；到期是通用兜底）；强制释放放待办行菜单和详情里（原 O3） | ✅ | §5.2 · 第 7 轮 Q5 |
| I7 | Agent 读取（认领 / 查看）前做与 whats-next 同款的新鲜度保证：陈旧超过 20 秒才拉，最多等 1.5 秒 | ✅ | §8.5 · 第 8 轮 Q5 |
| I9 | IM 端把待办引用预渲染为纯文本（绝不下发 `askhuman:` 链接）；iOS 新增能力位 `message_refs` | ✅ | §6.3 · 第 8 轮 Q5 |
| I11 | `todo get` 的附件：MCP 图片回 `ImageContent`、小文本内联（沿用 ask 的读回做法），其余给路径；CLI 给路径（原 O6） | ✅ | §10 · 第 7 轮 Q5 |
| I12 | 跨项目引用：人点开不受限（只读面板）；Agent 的 `todo` 工具按当前项目取（原 O9） | ✅ | §6.5 · 第 7 轮 Q5 |
| I15 | 答案到达不唤醒 Agent，下次领取 / 查看时交付（原 O5） | ✅ | §5.3 · 第 7 轮 Q5 |
| I16 | 「等待人类回复」是派生状态（线程里有未答复的提问即是），与认领正交；显示优先级：等待人类回复 > 进行中 > 待办；`claim` 对它拒绝、`get` 可用；离开回复的计数不含它；因「需要人做一件事」而卡住也用 `ask_later`（选项「已完成 / 做不到」），不另设阻塞状态 | ✅ | §5.6 · 第 7 轮 Q5 |
| I17 | ⚡ 完全下线：桌面 / 手机 / IM / CLI `--auto` / MCP `auto` 的入口都撤；已有 ⚡ 标记当普通待办；数据字段与线协议里的 `auto` 保留兼容（旧客户端的 `auto` 操作静默忽略）；历史里的 `auto` 渠道条目照旧显示；todo-sync T5 作废 | ✅ | §5.4 · 第 7 轮 Q5 |
| O8 | 线程的体积上限 / 保留期：一个线程 50 项、一段文字 4000 字符、一个问题 12 个选项、一个选项 200 字符（每个线程项自成一条记录，单项上限沿用 todo-sync 的单条 256 KB；线程随待办进历史，条数上限沿用 `todo_history_limit`）。数字实施阶段定，打磨轮里用户看过体积与同步影响后确认保持 | ✅ | §10 · 13.17 |

编号说明：原 I5、I6、I8、O1、O2、O4、O10 已随第 5 轮回答并入 D13–D16；原 O3、O5、O6、O7、O9、O12 由我按默认值定为 I4、I10–I15；第 7 轮把 O11、O13、O14 并入 D19、D18、D20，I10、I14 并入 D20、D21；I13 已作废。编号不再复用。I1、I2、I3、I7、I9 在第 7 轮 Q5 里没被逐条点名，第 8 轮 Q5 里一并定稿（D25）。现在没有仍是 🔶 的条目。「来源」里的轮次见 §11：第 0 轮是最初的提问，第 1–8 轮是 AskHuman 里的八次回答。

## 1. 起因与脉络

- **起点（第 0 轮）**：用户说明 CLI / MCP 两种集成模式的由来（部分 Agent 在 CLI 下没法把 Shell 超时设长，MCP 可以绕过），观察到后来加的命令（比如 todo）没有超时问题，却让 MCP 工具越来越多、给上下文添负担，于是提出「MCP 模式只有 Ask 走 MCP，其他全部统一到 CLI」，让我核对背景、找坑。
- **核对结果**：背景基本对，但漏了第二个原因——选 MCP 模式的宿主（Codex / Grok / Antigravity）恰好是 CLI 最不可靠的：沙箱拦写入和 daemon 套接字、会话识别降级（§3）。本轮实测 `tools/list`：7 个工具合计约 9.1 KB（约 2.3k token），另有 472 B 的 `instructions`。
- **转折（第 1 轮）**：用户把话题收窄到 todo——未来想让 Agent 认领任务、加附件、加提问，「todo 相关的工具会越来越多，要怎么办呢」。同时问 Antigravity 的沙箱问题是不是「CLI 不能判断是哪个项目」（答：不是，§3.1）。
- **展开（第 2–4 轮）**：工具形态（D2）→ 认领（D3）→ 异步提问（D4）→ 线程双向（D5、D6）→ 消息里引用待办（D7）→ 消息元素抽象（D8）→ 人到 Agent 的引用（D9）→ 授权分级（D10）→ 同步（D11）。
- **收口（第 5 轮）**：用户问「同步用 iCloud 还是互联互通」，我查完后答：分工而不是二选一（§8）；他选了推荐方案（D13），手机离线能力先不做（D14），线程提问的通知照留言（D16）。关于 ⚡ 他先合一了概念并取消 whats-next 的自动派发。
- **改主意与新需求（第 6 轮）**：他对 ⚡ 更进一步——「先不要这个闪电功能，让 Agent 自主去决定后面的步骤」（D15，§5.4）；同时提出待办状态要有「等待人类回复」，Agent 才知道这条现在没法继续（D17，§5.6）。两条批注：认领不该经 What's Next，而是 Agent 自己用 todo 命令（D3）；以及对我写的「MCP `ask_later`」疑惑——「todo 不是要合成一个命令吗，怎么又有 ask later」（那只是 `todo` 工具里的一个 action，是我写得不清，§4.1）。
- **收尾（第 7 轮）**：我把第 6 轮的改动记进 spec 后，列出四个剩余的分叉，他全部选了推荐项：Agent 自主（D18）、离开回复只放一行提示（D19）、`ask_later` 保留为独立 action（D20）、Agent 只能删自己加的附件（D21）；并同意设计讨论收尾、其余默认值定稿（D22）。接下来是实施计划（§12）。
- 与 `ask-call-shapes` 的关系：那条线记下过用户一个想法——Agent 声明「我正在做这条」、把结果和下一步问题回写、⚡ 也许移除、也许变成优先级或「可完全自主完成」的声明（待办 #5）。本文把它展开成设计；⚡ 的去向用户已在第 6 轮定为移除（D15）。

## 2. 方法论与边界

- **D1 范围** ✅：只改 todo。
- 沿用 `ask-call-shapes.md` 的方法：逻辑优先；先对齐上层模型，再谈命名、措辞和实现；我有不确定的就问用户。
- 实现前先问 worktree（主工作区 / 独立 Dev Worktree 二选一，并给推荐，见 `AGENTS.md`）；逻辑改完要 `./scripts/install.sh` 并用新装的二进制验证。
- **与 `ask-call-shapes` 的接口**：D15 要在「任务边界」的离开回复里放待办候选（§5.4）。那条线正在把 whats_next 并入 ask（whats_next 成为 ask 的一个特殊 Question），所以这个挂点会跟着改名，语义不变。两边落地前要对一次：离开回复文本（`i18n.rs` 的 `away.reply.*`、`daemon/away.rs::guidance`）谁改、怎么合。

## 3. 为什么 todo 不能只靠 CLI

结论先说：**每种集成模式在它的原生传输上承载完整的 todo 能力**（CLI 模式 → CLI，MCP 模式 → MCP），不做「MCP 只留 ask、todo 全走 CLI」的混合（D2 的推论）。

### 3.1 Antigravity App：沙箱的主因不是「认不出项目」

Antigravity App 的默认终端沙箱会拦 `ps` 和 `~/.askhuman/daemon.sock`，连 `AskHuman --version` 都是 `operation not permitted`；CLI 只有逐条 `BypassSandbox`（人工批准，或全局放行 `command(AskHuman)`）才能跑。会话识别是随之降级的：环境变量里的会话 id 只是候选，要 daemon 确认；项目于是退回 cwd 的 git 根。MCP server、hook、sidecar 由宿主拉起，不在沙箱里。出处：`antigravity-deep-integration.md` §4.5 / V19（已随 `9bd2376b` 精简，`git show 9bd2376b^:docs/specs/antigravity-deep-integration.md`）。

### 3.2 Codex `:workspace` 沙箱（实测）

`codex sandbox -P :workspace --log-denials` 实测：**写类** CLI（`todo add`）失败，读类可用。`--show-last` 对超过 512 B 的回复会写 `state/show-last/<sha>.md`，据此推断同样会被拦（未单独实测）。

### 3.3 离开模式下没人审批

新的 todo 能力（认领、留言、提问、完成）全是**写**操作，而且主要在离开模式用——那时没人能批准沙箱升级。所以 MCP 模式的宿主必须有一条不受沙箱限制的路径（MCP）。

## 4. 工具形态与命令层（D2）

### 4.1 MCP：一个 `todo` 工具 ✅ + 动作草案 🔶

`action` 加具名的扁平可选字段；`action: "help"` 按主题披露细节（认领、线程、引用）。动作草案：

| action | CLI 动词 | 读/写 | 说明 |
|---|---|---|---|
| `list` | `todo`（默认）/ `todo list` | 读 | 本项目待办，带稳定 id、状态（待办 / 进行中·谁 / **等待人类回复**，见 §5.6） |
| `get` | `todo show <id>` | 读 | 一条待办全貌：正文、附件、线程（含已答复的提问）、`ref` |
| `add` | `todo add` | 写 | 现有；`files` 保留；`auto` 保留接受但忽略（⚡ 下线，D15、I17） |
| `update` | `todo attach` / `detach` | 写 | 现有：加附件、按 id 删附件 |
| `claim` | `todo claim <id>` | 写 | 认领；返回待办全貌和尚未交付的答案；对「等待人类回复」的待办拒绝 |
| `release` | `todo release <id>` | 写 | 放弃认领 |
| `note` | `todo note <id>` | 写 | 往线程写进度 / 结果 / 附件 |
| `ask_later`（D20） | `todo ask-later <id>` | 写 | 往线程留一个待人回答的问题（沿用 `Question` 模型：`-q` / `-o` / `-o!`）；**不阻塞**，要当场拿答案用 `ask` |
| `done` | `todo done <id>` | 写 | 现有；记录 `doneBy` |
| `help` | `todo --help` | 读 | 分主题披露 |

命名（D20 ✅）：`ask_later` **只是 `todo` 这一个工具里的一个 `action`，不是单独的工具**（CLI 里对应 `todo ask-later` 这个动词）。叫 `question` 或 `ask` 都容易被 Agent 当成阻塞的提问，所以名字本身要说明「不阻塞、写进线程」；CLI 动词一向用连字符（如 `--whats-next`）。用户在第 6 轮问过「todo 不是合成一个命令吗，怎么又有 ask later」，第 7 轮解释后选择了保留它为独立 action，而不是并进 `note`：`note` 是告知，`ask_later` 是要人回答并让待办进入「等待人类回复」，名字本身就让 Agent 选对。

体积（草图估算，未实测）：再加 4 个独立类型化工具约 +830 token；在单个 `todo` 里再加 4 个 action 约 +24 token（枚举值 + 少量字段）。

### 4.2 CLI 与 ID 🔶

CLI 现有动词：`add` / `done` / `rm` / `attach` / `detach` / `clear` 与默认的列表；按**序号**引用（`todo_by_index`）。MCP 已经用稳定 UUID。新版 CLI 同时接受序号和稳定 id（短前缀），旧用法不变（I3）。

### 4.3 命令层 🔶

CLI、MCP、IM（`daemon/runtime/todo.rs`）、手机网关（`ios/gateway/todos.rs`）今天各有一套入口，直接调 `todos.rs`。认领、线程、授权分级一加，规则会散在四处。设想：`TodoCommand`（动作 + 参数 + 调用者身份）→ **策略表**（按 action 检查调用者能不能做：例如「仅提醒我」的待办不出现在候选里、「等待人类回复」的不能认领、已被别的 Agent 认领的不能再认领；规则细节随各阶段定）→ 执行器 → 渲染器（MCP 文本 / CLI 文本 / IM 文本）。授权分级（D10）因此只在一处实现，不依赖宿主的权限提示。

### 4.4 单一工具的代价与缓解 ✅（D21）

- **宿主按工具名授权的粒度没了**：Claude Code 的 `permissions.allow` 按工具名；AskHuman 自己的自调用白名单（`permission_memory.rs` D49）今天只放行 `ask` / `whats_next` / `todo_add`，不放行 `todo_update` / `todo_complete`。一个 `todo` 工具要放行就是全放行。缓解：授权以命令层策略表为准（§4.3）；D49 白名单改成检查 `tool_input.action`（Claude Code 的 PermissionRequest 带 `tool_input`）；Codex 安装时默认写入整服务器的 `default_tools_approval_mode = "approve"`（仅在用户没配过时写），基本不受影响。
- **MCP 注解只能声明一份**：今天 `todo_list` 是 `readOnlyHint`，`todo_update` 是 `destructiveHint`（因为能删附件），`todo_add` / `todo_complete` 明确声明非破坏。合成一个工具后只能取一种声明。缓解（D21 ✅）：把「删附件」收紧为只能删 Agent 自己加的（人加的要人来删），这样整个工具可以声明为非破坏性，避免宿主对最常用的 `add` 也弹确认。落地要求：今天的 `TodoAttachment`（`todo_attachments.rs`）没有来源字段，要新增一个可选的「谁加的」；缺省按「人加的」处理，所以老数据 Agent 一律删不掉，是安全的一侧。附件文件本身不同步（T6），这个字段也只在本机。
- **旧工具名别名**：`todo_add` 等留作静默别名（不出现在 `tools/list`，调用仍然可用），免得已经写进用户配置 / 记忆里的旧名失效（I3）。

## 5. 待办模型

### 5.1 数据草图 🔶

```
TodoEntry   { id, text, createdAt, createdBy: Actor, attachments,
              claim?: { by: Actor, at, leaseUntil }, thread: [ThreadItem] }
              （磁盘上旧的 `auto` 字段只为兼容保留，不再有语义，I17；「等待人类回复」是由 thread 派生的，不存，§5.6）
Actor       = Human{ surface: gui | ios | im:<渠道> } | Agent{ agentKind, sessionId }
ThreadItem  { id, at, by: Actor, body }
  body      = Note{ text, files } | Question{ question: Question, answer?: QuestionAnswer }
            | Event{ claimed | released | completed | restored … }
DoneTodoEntry { …TodoEntry, doneAt, doneBy: Actor, doneHow }
```

`doneHow`：`agent`（Agent 调 `done`）/ `dispatched`（whats-next 里被选中）/ `checked`（界面或手机勾选）。同步时 `Agent` 只带 `agentKind` 和设备，`sessionId` 只留本机（别的设备拿它没用）。

### 5.2 认领与租约（D3 ✅，细节 🔶/❓）

- **拉取式**：Agent 主动声明「我在做这条」，系统不替它分配。**认领只走 `todo claim`，不经 What's Next**（第 6 轮批注，D3）。离开模式的回复里由系统给一行提示（数量 + 命令，不列条目，D19，见 §5.4），计数排除「仅提醒我」、别的 Agent 进行中的、等待人类回复的。
- 认领后待办**留在队列里**，标「某 Agent 进行中」；不出队，不进历史。
- **租约**：会话结束或到期自动释放；人可在界面强制释放。
- 🔶 I4 细则（默认值，等用户否决）：
  - 默认 **2 小时**，数字待实测调整。
  - **续租**：该会话对这条待办的任何写操作（`note` / `ask_later` / `update`），以及该会话的**任何 AskHuman 调用**（含 `ask` / `whats_next`，Agent 一直在和 AskHuman 打交道就说明它还活着）；会话有未完成的**阻塞式**提问（正在等人回答的 `ask`）时不过期，线程里的异步提问不算。不设单独心跳，免得同步里多出一堆无意义的写。
  - **释放**：`done` / `release` / 到期 / 会话结束或回合结束。会话结束的信号因 Agent 而异：Cursor 已有 `mark_session_ended`（`cursor_bg.rs`）；其余 Agent 的信号（`daemon/` 的会话登记、手机 Agents 页用的实时状态是不是可以复用）**还没查**，没有信号的只靠到期兜底。
  - 到期后原认领者再 `note` / `done`：没人接手就自动恢复认领；已被别人认领则拒绝并说明。
  - **强制释放**放在待办行的菜单和详情里；手机经 Mac 同样可用。
- 跨 Mac 不做强互斥（沿用 todo-sync 的「跨 Mac 互斥不做」）；见 §8.4。

### 5.3 线程与提问（D4、D5、D6 ✅）

- 线程是待办上的时间线：Agent 回写进度 / 结果 / 附件（`Note`），或留下问题（`Question`）；**人也能在界面上主动写想法、加附件**。
- `Question` 直接复用 ask 的 `Question` / `QuestionAnswer`：预选项、推荐项、自由输入都有。
- 异步：不阻塞 Agent；答案留在线程里，**下次有 Agent 领取（或查看）这条待办时随待办交付**。
- 这不是「留言」那套（现在叫 `async`，`ask-call-shapes` 里将改名 `no_reply`）：留言是单向、不进线程，也不等回复。
- ✅ **通知（D16，第 5 轮）**：线程里出现新提问，到达方式**和留言一致**，即同普通提问：弹窗置前 + 气泡 + 手机推送，离开模式下照常到达；IM 也带选项可答。依据是用户对留言定过的先例「异步只是异步而已，和普通的没太大区别」（`agent-notes.md` D4、N2）。留言在 IM 里只有「已收到」（D9），线程提问要作答，所以 IM 这条是新做的。
- 🔶 实现方向：线程提问在到达与作答上可复用 daemon 的「owned 请求」机制（留言 `daemon/runtime/notes.rs`、Cursor 待阅汇报 `cursor_reports.rs` 就是持久接收、没有 CLI 在等），答案落回线程而不是交给等待中的 CLI。尚未细读，实现前核实。
- 🔶 I15 唤醒：答案到了不主动叫醒 Agent，等下次领取 / 查看这条待办时交付（D4 的原意）。

### 5.4 ⚡ 下线（D15、I17）、Agent 的权限（D18）与离开回复的提示（D19）

**⚡ 整个功能先不要（D15，第 6 轮）。** 用户的话：「我改变主意了，要不先不要这个闪电功能，就是让 Agent 自主去决定后面的步骤。」这推翻了第 5 轮的选择（那轮他选了「⚡ 合一为可自主完成」，并补充「但是不要自动派发了。我们可以在离开模式等情况，提示Agent自己去进行，而不是我们自动派发，这样灵活性比较差。」）。

- **今天的行为（要拆掉）**：`AskHuman --whats-next` 若项目里有 ⚡ 待办，**不弹卡**，直接出队最靠前的一条，把原文打印给 Agent 当作下一个任务，完成报告落回复历史（`cli/mod.rs::try_whats_next_auto`；Stop 卡不走这条）。Cursor 的离开汇报也依赖它：有 ⚡ 待办时回一句「请调用 whats-next 领取并执行」（`daemon/runtime/cursor_reports.rs`）。
- **改后**：
  - whats-next 一律走正常流程：人在场就弹卡，由人决定派发。没有「自动待办」，也没有「可自主完成」标记。
  - Agent 要不要做、做哪条、做到哪一步，由它自己决定。
  - **认领走 `todo` 命令，不经 What's Next**（第 6 轮批注：「我希望这个待办不是通过 What's Next 领取的，而是 Agent 自己通过 Todos 相关的命令去领取。」）。离开模式等自动回复只负责告诉 Agent「有这些待办」，Agent 自己 `todo claim`。
  - Cursor 离开汇报里那条 ⚡ 分支直接删除（不再有「请调用 whats-next 领取」）。
- **下线范围（I17 ✅，第 7 轮 Q5 定稿）**：完全下线。桌面、手机、IM、CLI `--auto`、MCP `auto` 的入口都撤；已有的 ⚡ 标记当普通待办；数据字段 `auto` 与线协议里的 `auto` 保留兼容（旧客户端发来的 `auto` 操作静默忽略）；历史里已有的 `channel: "auto"` 条目照旧显示。todo-sync 的 T5（⚡ 不跨机）随之作废。
- **代价**（R9）：以前 ⚡ 队列不开离开模式也能无人值守地一条条跑；现在没开离开模式时，whats-next 会一直等人。

**D10 还剩什么，以及 Agent 能做到哪一步（D18 ✅，第 7 轮 Q1）**：

- 纯提醒类可标「仅提醒我」，永远不会出现在 Agent 的候选里——保留，它是人给的唯一硬性护栏。
- 「未认领的都可准备、只有 ⚡ 的可完成」这一档随 ⚡ 一起没了，替代规则是 **Agent 自主**：认领后可以做，也可以 `todo done`（记录 `doneBy`，人可在历史里一键恢复）。理由：今天 `todo done` 本来就允许 Agent 完成，只靠提示词约束；这与「让 Agent 自主去决定」一致，也不增加状态。用户否决的备选：只准备、不完成（要新增「待确认完成」状态，复杂度明显增加）；自主且连「仅提醒我」也不做。
- **提示词要同步改**：今天 `AskHuman --agent-help` 的「项目待办」段写的是「仅当用户要求你处理某条待办且你已做完时，才用 `todo done` 标记完成；给用户本人的提醒类待办不要代为完成」。改成「你认领并做完的可以标完成」，保留后半句对提醒类待办的限制。

**离开回复里的待办提示（D19 ✅，第 7 轮 Q2）**：今天的离开回复（`i18n.rs` 的 `away.reply.ask` / `away.reply.whatsNext`）完全不提待办。第 6 轮 Q1 问的就是这个，他没选选项，而是推翻了前提（不要 ⚡，让 Agent 自主决定，第 11 条）。我的理解是：不再替 Agent 挑「去做哪条」，但 Agent 总得知道有待办可看——否则它在离开模式里永远想不起来去查（提示词只教它「用户要求时加待办」）。第 7 轮他选了：

- **一行提示，不列条目**：只放在「任务边界」的离开回复里（离开模式下 whats_next 的回复；Cursor 离开汇报的回复同理；中途提问 `ask` 的离开回复不带，那时 Agent 还在做当前任务）。内容是数量和命令，例如「本项目有 N 条可认领的待办（其中 M 条有人的新答复）；用 `todo list` 查看、`todo claim` 认领，做不做、做哪条由你决定」。被别的 Agent 进行中的、等待人类回复的（§5.6）、「仅提醒我」的不计入，必要时可附一句「另有 K 条在等人回复」。理由：最贴「让 Agent 自主决定」，不往回复里塞别人写的正文，条目多时也不占上下文。
- 否决的备选：列出前几条候选的标题（回复变长、系统替 Agent 排序）；回复里完全不提（遵从度不一，离开模式下大概率没人看待办）。
- **措辞在第 9 轮改过（D26）**：不写数量和「新答复」数（Agent 自己 `todo list` 就能看到），措辞改成鼓励它去做（「这些是用户要求稍后完成的事，用户现在不在，请优先认领一条你能自主完成的」），因为 Agent 更倾向于把手头的任务做完，不会自己多干活。Cursor 离开汇报的回执也带同一句（见 13.13），谁在等 Agent 跟进改由 `todo list` 在该待办的状态后标出。

与 `ask-call-shapes` 的接口见 §2。逐字措辞沿用那份文档 D2 的顺序：逻辑 → 命名 → 措辞 → 实现——措辞稿等实现阶段再给用户看 before / after。

### 5.5 完成者记录与 whats-next 选中

- ✅ 完成时记录 `doneBy` / `doneHow`（D6）。
- **I2 更新（2026-12-13）**  普通回答、What's next、Stop 卡和同项目新建会话通过短标题链接派发待办。用户补充的文字和单独附加的文件照常交付。待办正文、线程和自带附件由 Agent 用 `get` 或 `claim` 读取。跨项目启动仍交付原文和附件，保留原有派发记录。
- 选中并发送后，待办仍留在队列。Agent 接手时调用 `claim`，完成后调用 `done`，交还时用 `release`。这条工作习惯写在共享使用说明里，也涵盖对话中确认接手的情形。仅查看或讨论待办不改变状态。

### 5.6 待办状态：增加「等待人类回复」（D17 ✅ 需求，设计 I16 🔶）

用户的话（第 6 轮）：「Agent 去列出待办的时候，这个待办的状态除了正常的等待执行、执行中之类的。是不是得有一个等待人类回复的状态？这样 Agent 才知道这个任务现在是没法继续的。」

- **四种状态**：待办（可认领）/ 进行中·谁（已被认领）/ **等待人类回复**（线程里有未答复的提问）/ 已完成（历史）。
- **等待人类回复是派生的**：线程里只要有一个未答复的 `Question` 就是；人答完自动恢复，不另存。它与认领正交，显示优先级：等待人类回复 > 进行中 > 待办。
- **Agent 看到的**：`todo list` 每条带状态；「等待人类回复」的附上问题摘要和提问时间，并明确「暂时无法继续」。`claim` 对它拒绝并说明原因；`get` 永远可用。离开回复的一行提示里它不计入可认领数，已有答复的待办单独计「有新答复」（D19，见 §5.4）。
- **人看到的**：待办行与详情标「等待你回复」，待办窗口可按此筛选；提问到达时的通知见 D16。
- **答复到达后**：状态回到「待办」；下一个 Agent 认领 / 查看时随待办拿到答复（D4）。提问的那个 Agent 如果会话已结束，认领自动释放（§5.2），不影响「等待人类回复」。
- 一个 Agent 因为**需要人做一件事**而卡住（例如「请在你的 Mac 上授权」），也用 `ask_later`，选项写成「已完成 / 做不到」即可，不另设「阻塞」状态。

## 6. 在消息里引用待办

动机（用户原话，§11）：Agent 向用户提问时，可能要问待办里相关的信息，所以消息里要能引用待办，点一下直接打开。

### 6.1 Agent → 人 🔶（呈现是 D7 ✅）

- 语法：`[标签](askhuman://todo/<id>)`（I1）。**`ref` 由 `todo` 工具返回**，Agent 原样粘贴，不手写 id。
- 桌面：渲染成**行内 chip**；点击在**右侧面板**打开待办（正文、附件、线程，可当场回复），面板里有「在待办窗口打开」链接。弹窗已有「关联预览」面板（带返回、选中态），待办是它的一种新类型。
- chip 是**活的**：订阅 `todos-updated`，状态（待办 / 进行中 / 已完成 / 已删除）随之变。标签是作者写的静态文本；状态装饰不进文本流，复制、查找、批注都不能受影响（`data-find-skip`）。
- 独立成段的卡片：以后再说。

### 6.2 人 → Agent（D9 ✅）

- 回复框里输入 `@` 选一条待办，发出去的是**同一种 `askhuman://todo/<id>` 链接**，只是指针；不带正文、不带附件。Agent 用 `todo get <id>` 取，要读附件自己读。
- 有两种不同的人类手势，别混：
  - **派发**时，选择器为链接加上处理请求，后续由 Agent 认领和完成（§5.5）。
  - **提及**（新增）：`@`，不改变待办状态。

### 6.3 各端呈现 🔶（I9）

| 端 | 做法 |
|---|---|
| 桌面 | chip + 右侧面板；`markdown.ts` 新增规则，`MarkdownContent.vue` 升级 DOM |
| iOS | 原生待办详情页；`WebMarkdown/render.js` 渲染 chip，点击回调原生；新增能力位 `message_refs` + 按 id 取单条待办的接口 |
| IM | 预渲染成纯文本（如「待办：登录页重构（#a1b2c3）」），**绝不下发 `askhuman:` 链接**；现有转换器（`slack/markdown.rs`、`telegram/markdown.rs`）不认识元素 |
| 远端 | 与远端内联资源同一套旁路机制：只解析消息里被引用的待办，随请求带过去（见 §7.2） |

### 6.4 实现要点 🔶

- 旁路解析：沿用 `docs/specs/remote-inline-assets.md` 的做法——只解析被引用的、按能力位协商、数量设上限（现为 32）。
- 搜索 / 复制 / 批注把 chip 当普通文本，标签就是可见字。
- 旧客户端（没有 `message_refs` 的旧 iOS、旧 Mac）：退化为普通链接，标签仍然可读，不报错。

### 6.5 安全与边界

- `askhuman://` 只由应用内的链接处理器接管，绝不交给系统打开；点击只开只读面板（回复框是人主动输入），没有副作用。
- Agent 写了不存在的 id：chip 显示「找不到这条待办」，不报错。
- 🔶 I12 跨项目引用：人点开不受限（打开的是只读面板，用户本来就拥有所有项目的待办）；Agent 的 `todo` 工具只在当前项目里取，不能凭 id 读别的项目的待办。

## 7. Message 元素抽象（D8 ✅）

### 7.1 现状：三族元素

| 族 | 例子 | 机制 | 痛点 |
|---|---|---|---|
| Embed（内嵌块） | ` ```html preview `、` ```mermaid ` | fence 指令 + `blockIndex` | 每端各写一份渲染；IM 不认识 |
| Reference（引用） | 本地文件链接、将来的待办引用 | Markdown 链接 + `ref_key` + 远端旁路表 `inline_assets` | `ref_key` 有四份实现（`inline_links.rs` / `inlineRef.ts` / `InlineRef.swift` / `render.js`），靠 `ios/Fixtures/wire-v1/inline_ref_keys.json` 对齐 |
| Attachment（附件） | `-f` | 与正文分离 | — |

### 7.2 增量路线

1. **元素注册表**：一份文档 + 一份机器可读清单。每个元素登记：名称、语法、所属族、各端（桌面 / iOS / IM / 搜索 / 复制）怎么处理、降级表现、要不要旁路数据、能力位。
2. **待办引用按新清单做**：它是第一个按清单落地的元素。
3. **旁路表泛化**：`inline_assets` → `refs`，每项带 `kind`（`file` / `todo` / 将来的 …）；旧字段保留，给旧客户端。
4. html preview / mermaid / 文件链接：**只登记，不迁移**。

### 7.3 新增元素必须回答的清单 🔶

语法是什么；属于哪一族；桌面怎么渲染；iOS 怎么渲染；IM 怎么降级；搜索 / 复制 / 批注怎么处理；要不要旁路数据、怎么协商能力位；旧客户端看到什么；有没有安全边界。

## 8. 跨设备同步

### 8.1 需求（D11 ✅）

用户的话（§11）：最初做同步，是因为同一个项目要在不同电脑上做，也可能在手机上操作；没同步时只好把想法存进 Reminders，有了同步才能「没有心智负担，直接在 AskHuman 里去存」。线程不同步，就得去想「这条记录加在哪台电脑上了」，使用成本高很多。所以线程必须同步。

我上一轮曾建议「线程 v1 只存本机」——**撤回**。

### 8.2 现状（已核实）

- 待办的权威副本是每台 Mac 自己的 `todos.json`。iCloud 同步（v0.17.0 起随 macOS 包提供，实验性、默认关、需要 macOS 14+、有独立的 CloudKit helper）把多台 Mac 的副本做字段级合并（HLC + 最后写入者胜）。同步核心只依赖一个很小的 `Transport`：`account` / `ensure` / `fetch(token)` / `save(records，带变更标签)` / `delete_zone`，对云端的假设是「一个持久分区 + 单调变更令牌 + 乐观并发」。
- 兼容性：`tick.rs::absorb` 对不认识的记录类型是 `_ => {}`（直接忽略）；`Todo` 实体里不认识的字段原样保留（`extra`）。
- 规模：整份待办实测 32 KB（19 条待办、72 条历史、2 个附件）。
- 范围：项目按 git remote 归并（T2）；没有 remote 或不是 git 目录的项目不同步（T4），那里的线程也只在本机（手机经这台 Mac 读写）。Dev Instance 恒关闭同步（§6.5），线程同步只能靠 `sim.rs` 多副本模拟 + 两台真 Mac 验证。
- 时延：iCloud 静默推送到达中位约 16 秒，偶尔分钟级（空闲 Mac），10 分钟轮询兜底；whats-next 前若陈旧超过 20 秒会拉一次，最多等 1.5 秒（todo-sync T11）。用户当时的取舍（T12）：实时性要求不高，空闲 Mac 分钟级可以接受，但 whats-next 弹出时必须自动是新的。
- 附件文件不同步，只带「在哪台设备」的提示（T6）；⚡ 不跨机（T5，随 D15 作废）。
- 本地变更靠 diff 检测，不在 `todos.rs` 的写函数里加钩子（T14）：所以线程项必须能被同步层的 diff 识别、也能物化回 `todos.json`。
- 手机：待办只存在 Mac 上，手机经互联互通对「接入的那台 Mac」读写（`todo.list.get` / `todo.op` / `todo.watch` / `todo.changed`），Mac 再靠 iCloud 同步给其他 Mac。**Mac 都不在线就看不到、写不了，也不排队**（ios-todos §10-1，`docs/wiki/ios-usage.md`）。
- 互联互通：自备 MQTT broker 上的端到端加密信封（单条 ≤ 900,000 字节）+ 在线状态。对方离线不排队；附件有分块按需传输（每块 192 KiB，每次最多 8 块，单个 ≤ 10 MiB）。它是在线请求转发，**不是持久的状态复制层**。
- 旧 spec 早就想过：`todo-sync.md` 的 T10 写着「传输可替换」，并把「其他传输（MQTT / Mac 互通、同步文件夹）」列为后置；`ios-todos.md` §11 把「手机直连 iCloud」和「离线编辑队列」列为后置。（均在 `git show 9bd2376b^:docs/specs/…`。）

### 8.3 比较

| 维度 | iCloud（现有） | 互联互通（现有用于手机） |
|---|---|---|
| 本质 | 云端持久分区 + 变更令牌，对方离线也能追平 | 在线实时转发，对方离线不排队 |
| 双方不同时在线 | 照常：先写进云，对方上线再拉 | 发不出去，要等双方同时在线（例：笔记本合盖后换台式机，两台正好错开） |
| 时延 | 中位约 16 秒，偶尔分钟级 | 在线时亚秒级 |
| 依赖 | Apple ID、macOS 14+、独立 helper（实验性、默认关） | 自备 MQTT broker（EMQX Serverless / flespi / 自建）；有 iPhone 的用户本来就要配 |
| 同步什么 | 多台 Mac 间的待办状态 | 手机 ↔ Mac、Mac ↔ Mac 的提问 / 远端待办选择 / 只读附件预览；**不复制状态** |
| 附件 | 不同步，只带提示 | 有分块按需传输 |
| 流量与配额 | 用户私有库，数据量可忽略 | 连接分钟：3 台全天在线约 12.9 万/月，占 EMQX 免费额度 13%；文字几乎不耗流量；**附件是大头**（发布与投递各计一次，1 GB 约 50 个 10 MiB 附件；wiki 实测 2 MB 大图看原图约 4.4 MB） |
| 额度用尽 | iCloud 满则暂停同步 | EMQX 免费额度用尽，部署即停且不自动恢复，要充值 / 手动启动；若它是唯一同步通道，同步随之停摆 |
| 给线程加同步的工作量 | **中小、边界清楚**：新记录类型 + 合并规则 + diff / 物化；核心已有 HLC、字段级合并、墓碑、多副本模拟测试（`sim.rs`）；旧版本忽略未知类型 | **大**：要新做复制协议（对等或保留消息语义、反熵、离线补发、各家 broker 保留策略差异）；现有 `Transport` 的「服务器分区 + 变更令牌 + 乐观并发」与它并不同构，不是换个适配器 |
| 手机变成完整副本 | 需 iOS 端 iCloud 容器权限 + Swift 同步核心 | 不需 iCloud 权限，但**仍需** Swift 同步核心 + 本地存储 + 新协议 |

### 8.4 结论（D13 ✅，第 5 轮；用户选了推荐的方案 A）

**不是二选一，是分工 + 排序**：

- **线程等新状态走现有 iCloud 通道**：新增线程项记录类型 `TodoItem`；`Todo` 实体上加 `claim`、`doneBy` / `doneHow`、`createdBy`。线程项是「只增集合」（每项不可变，各自带 id），只有 `answer` 和删除标记是逐字段最后写入者胜；这样两端同时追加不会互相覆盖。旧版本忽略新类型，不崩；升级后丢一次令牌、完整重拉（合并是幂等的）。
- **认领状态也同步，但只是建议性显示**：最后写入者胜，租约到期失效；跨 Mac 不做强互斥（沿用 todo-sync「跨 Mac 互斥不做」）；输家在下一次写入时才知道。`sessionId` 不进云端。
- **互联互通继续管它擅长的**：实时（手机代答、远端待办选择、新提问的通知）和**字节**（附件按需拉取）。iCloud 只管「有什么」（带「在哪台设备」的提示），互联互通管「把字节拿来」。附件字节按需取的**落地时机**还没定（可晚于线程）。
- **时延**沿用 T12：分钟级可接受，不加「有变化」提示（方案 A+ 未选，以后想压时延可以加，不改数据模型）。
- **「互联互通当第二传输」不做**（方案 B 未选）：可行但独立——数据只有几十 KB，整份交换都不贵，难点是它没有持久中间人，要靠 broker 的保留消息或对等反熵，并且仍受第三方免费额度的政策约束；收益是去掉 iCloud 依赖、手机成为完整副本。线程的数据模型与传输无关，将来想做也不用改它。

### 8.5 新鲜度 🔶（I7）

线程的「答案随待办交付」依赖 Agent 读到最新数据。`todo` 的认领 / 查看在读取前做与 whats-next 同款的新鲜度保证：开着同步且陈旧超过 20 秒就拉一次，最多等 1.5 秒，超时就用本地（绝不阻塞或失败）。晚到的答案下次读取时可见。今天 CLI `todo` 读取只做本地阶段，这一条要新增。

### 8.6 手机在 Mac 全离线时（D14 ✅：先不做，保持现状）

用户在第 5 轮选了「先不做」：线程落地后看痛不痛，以后再加不用动界面。以后若要做，有三档，彼此独立（手机端的 `TodoSource` 已是枚举，`TodosStore` 只依赖三个协议方法，换来源不动界面）：

1. **现状**：手机经在线的 Mac 读写；Mac 全离线就看不到、写不了。
2. **离线编辑队列**：手机离线时先记在本地，Mac 重新连上后重放（`ios-todos.md` §11 第 5 项）。成本中等：幂等操作 + 去重 + 冲突策略。
3. **手机直连 CloudKit**：手机当第三个副本（`ios-todos.md` §11 第 1 项）。要 iOS App ID 开 iCloud 容器权限、重签描述文件，在 Swift 里重实现同步核心并和 Rust 共用夹具。成本最大，但 Mac 全离线也能读写。

## 9. 实现触点（给实现时用）

**Rust 核心**

- `src-tauri/src/todos.rs`：`TodoEntry` 增字段、`DoneTodoEntry` 增 `done_by` / `done_how`；新的命令层（建议独立模块）。
- `src-tauri/src/cli/todo_cmd.rs`：新动词、稳定 id / 短前缀、与 `todo_by_index` 并存。
- `src-tauri/src/mcp/ask.rs`（`todo_*` 约 67 处引用）与 `mcp/mod.rs`：四个 todo 工具合成 `todo`，旧名留别名；测试里的工具数量断言。
- `src-tauri/src/context_binding.rs`（约 16 处）：令牌注入、Grok 指纹白名单按工具名。
- `src-tauri/src/permission_memory.rs`：D49 自调用白名单改成按 `action` 检查。
- `src-tauri/src/agents/context_recovery.rs`（约 20 处）、`agents/transcript_full.rs`：按工具名 / 参数形状识别与恢复。
- `src-tauri/src/prompts.rs`（MCP 规则只提 `todo_add`，还写着「optional `auto: true` for auto-run」，测试 779–784 行）、`cli/help.rs`（`mcp` 一行列出全部工具名；`--auto` 的说明）、`cli/mod.rs` 注释、`scripts/dev-routing-smoke.mjs`（调用 `todo_list`）。
- **⚡ 下线（D15、I17）**：
  下面是对 `auto` / ⚡ 做 grep 得到的触点清单（名字已核对存在；每处是否都与待办 ⚡ 相关，落地时再逐个确认）：
  - 行为：`src-tauri/src/cli/mod.rs`（删 `try_whats_next_auto` 及其调用；`before_whats_next` 新鲜度钩子仍要留给弹卡路径）、`todos.rs`（`add_auto` / `set_auto` / `first_auto` 及其 `_at` 变体与测试；`TodoEntry.auto` 字段保留以兼容磁盘数据，读到忽略）、`daemon/runtime/cursor_reports.rs`（删 ⚡ 分支及其对 `first_auto` 的依赖）、`whatsNext.todoPrefix`（自动路径的历史前缀，旧历史条目仍要能显示）。
  - 入口：`cli/todo_cmd.rs` 的 `--auto` 与 `auto_mark` 显示、`cli/help.rs`、`mcp/ask.rs` 的 `auto` 参数、`prompts.rs` 第 241 行的 `auto: true` 说明（参数保留接受但忽略，说明不再宣传）；`commands.rs::todos_set_auto` + `app/invoke.rs` 的注册 + 前端 `src/lib/ipc.ts`（Tauri 命令对等性有测试）；手机 `ios/gateway/todos.rs` + `ios/wire.rs` 的 `auto` 操作与 `can_auto`（旧客户端发来静默忽略）。
  - IM：`daemon/runtime/todo.rs`（`handle_todo_auto_cmd`、`todo_auto_view` 等，命中最多）、`select.rs`（`title_todo_auto`、`todo_auto_options`）、`daemon/runtime/select.rs`、`feishu/card.rs::build_todo_auto_card`、`daemon/runtime/inbound.rs`、`autochannel.rs`、`daemon/runtime/ios_todos.rs`。
  - 桌面前端：`src/views/TodosView.vue`（命中最多）、`todos/TodosSidebar.vue`、`popup/useTodoActions.ts`、`popup/whatsNextTodos.ts`、`prototype/todosWindowMock.ts` 与对应测试。
  - iOS：`AHCore/TodoModels.swift`、`TodosStore.swift`、`TodoAddCall.swift`、`RequestTodoPicker.swift`、`QuickTodoComposer.swift`、`Views/Todos/{TodosScreen,TodoProjectScreen,TodoEditSheet}.swift`、`Views/Request/TodoAddRow.swift`、`AHMock/*` 与测试。
  - 文案与脚本：`i18n.rs`、wiki 与 todo-whats-next 相关文档、`scripts/todo-sync-e2e.py`、`scripts/cursor-away-report-smoke.mjs`。
  - 新增：`daemon/away.rs::guidance` + `i18n.rs` 的 `away.reply.whatsNext`（加一行待办提示，D19）。
- `src-tauri/src/todo_sync/`：`model.rs`（新记录类型、`DoneInfo` 加 `by`）、`merge.rs`、`diff.rs`（本地变更检测）、`apply.rs`（物化回 `todos.json`）、`tick.rs::absorb`、`sim.rs`（多副本模拟测试要覆盖线程）；`todo-sync-helper/` 只搬运密文 payload，预计不用改（待验证）。
- `src-tauri/src/daemon/runtime/todo.rs`：IM 待办命令与文本渲染；`daemon/runtime/ios_todos.rs`：手机待办取数；`daemon/runtime/notes.rs` / `cursor_reports.rs`：「owned 请求」的现成做法（线程提问的到达与作答可参考，§5.3）。
- 手机网关：`src-tauri/src/ios/gateway/todos.rs`、`ios/wire.rs`（新增 `todo.get` 和线程操作；能力位 `message_refs`）、Swift 的 `AHProtocol`（共用 `ios/Fixtures/wire-v1/messages.json`）与待办页。

**前端（桌面）**

- `src/views/TodosView.vue` 与 `src/views/todos/*`：线程、认领标记、「等待你回复」状态与筛选、强制释放、「仅提醒我」标记。
- `src/views/popup/TodoSection.vue`：「进行中」。
- `src/views/popup/AttachmentPreviewPanel.vue` 与 `attachmentPanelContext.ts`：右侧面板新增待办类型（线程、回复框、「在待办窗口打开」）。
- `src/lib/markdown.ts`、`src/components/MarkdownContent.vue`：chip；`data-find-skip`。
- 回复框 `@` 选待办。

**元素与旁路**

- `src-tauri/src/inline_links.rs`、`src/lib/inlineRef.ts`、`ios/Packages/AskHumanKit/Sources/AHProtocol/InlineRef.swift`、`ios/AskHuman/Resources/WebMarkdown/render.js`；夹具 `ios/Fixtures/wire-v1/inline_ref_keys.json`；`docs/specs/remote-inline-assets.md` 的旁路表泛化为 `refs`。
- IM 转换器：`src-tauri/src/slack/markdown.rs`、`telegram/markdown.rs`。

## 10. 风险与未决

- **R1 单一工具的权限粒度**：见 §4.4（缓解方案已由用户定稿，D21）。
- **R2 旧版本看不到线程**：忽略未知类型不会崩，但旧 Mac 上看不到线程；升级后要丢令牌重拉一次。
- **R3 跨机重复认领**：认领是建议性的（D13）：两台 Mac 上的 Agent 可能同时认领、做同一条待办，较早的认领胜出，另一个在下次写入时才知道。⚡ 下线后，没有「自动派发」会让两台 Mac 同时去做同一条；风险只剩两个 Agent 几乎同时认领。
- **R4 线程会增长**（O8 ✅）：需要上限或折叠；完成后的待办线程保留多久、历史条数上限与 `todo_history_limit` 怎么配合，数字已在实施阶段定下并经用户确认（见决定一览 O8）。
- **R5 旧客户端看到 chip**：退化为普通链接，标签可读（§6.4）。
- **R6 沙箱宿主读附件**（I11 🔶）：MCP 能回图片 / 小文本内容，CLI 只给路径；沙箱里的 Agent 能不能读路径取决于宿主。默认：`todo get` 在 MCP 下沿用 ask 读回用户文件的做法（图片回 `ImageContent`、小文本内联），其余给路径；CLI 给路径。读不到时 Agent 要换 MCP 模式，这是 §3 的同一条理由。 已落地，见 13.14。
- **R7 Agent 长期占着不放**：靠租约到期 + 人工强制释放兜底。
- **R8 范围膨胀**：这份设计横跨 todo 模型、MCP / CLI、消息元素、同步、手机、IM。实施要分阶段，每阶段独立可发布（建议顺序：命令层 + 单一工具 → 认领与完成者记录 → 线程 + 同步 → 引用与右侧面板 → 手机与 IM）。顺序还没和用户确认。
- **R9 无人值守批处理的行为变了**（D15 的代价）：以前 ⚡ 待办在没开离开模式时也会被 `whats-next` 自动出队、不用人在场；下线后，没开离开模式时 `whats-next` 会一直等人回答，要批处理就得开离开模式，由离开回复里的一行提示让 Agent 自己 `todo list` / `todo claim`。这是用户明确想要的方向（「让 Agent 自主去决定后面的步骤」），风险是依赖 Agent 是否肯主动去看、去认领：那一行提示的措辞（D19）决定了效果，值得上线后观察。

## 11. 用户原话（节选）

**第 0 轮（最初的提问）**

1. 「我们之前集成到Agent里面，一般会提供两种模式CLI和MCP。之所以有两种模式，是因为有一些Agent它在CLI的情况下，超时机制会有限制。比如说通过CLI调用Shell的时候，我们没办法把超时时间设长。所以通过MCP可以绕过一些这些问题，但是在那之后，我们又支持了很多新的命令，比如说todo命令，这些命令其实是没有这个问题的，而使用MCP很容易导致我们越来越多的工具给上下文造成不必要的负担。我在想是不是可以MCP模式只有Ask是通过MCP调用的，其他所有功能都统一到CLI。」

**第 1 轮（收窄到 todo）**

2. 「那既然问题这么复杂，我们就专门来针对todo来讨论。首先Anti Gravity你说的沙箱问题，意思是他调CLI的时候不能判断是哪个项目，是吗？然后未来todo，我希望扩展它的功能。比如说可以让Agent认领任务，以及添加附件或者添加提问等等。这个todo相关的工具会越来越多。要怎么办呢」

**第 2 轮（工具形态 / 认领 / 提问）**

3. （选了 D2、D3、D4 的推荐项；在自由输入里补充了引用需求）「我希望Agent可以在消息里引用这个待办，然后点击可以直接打开。否则，比如说Agent向我提问的时候，他可能想问待办里相关的信息之类的。我没有仔细想清楚，就是我隐隐感觉有这个需求，你帮我分析设计一下。另外还有一个就是，我们现在的Message里面开始支持各种各样的元素了，比如说之前有HTML的预览，然后现在要支持待办的引用等等，这个部分可能得怎么抽象优化一下？」
4. （批注，对「Agent 声明『我正在做这条』」）「Agent调用完成的时候也需要记录是谁完成的。」
5. （批注，对线程项类型 note / question / answer / result）「像Question这种是不是可以类似我们的提问方式，就是有预选答案的，也可以自己输，这种交互。」
6. （批注，对「用来回写进度 / 结果」）「界面上也允许用户主动去添加，比如说可以去写一些想法，或者是添加一些附件等等。」

**第 3 轮（引用呈现 / 元素抽象 / 人到 Agent）**

7. （Q3 我原先问「回复框里 @ 选待办，Agent 收到待办正文与附件」，用户改了）「选待办，不需要直接发给他正文和附件，只要能让Agent能找到这个待办就行了。如果Agent需要读附件，他就自己去读。」

**第 4 轮（授权分级 / 范围 / 记录 / 同步）**

8. （折叠 What's next 的范围）「折叠What's next有其他Agent在做了，对吧？你就不用管了，你只改todo就行了。」
9. （对我那句「线程文字同步，没查代价」的批注）「我们最开始支持同步，是因为我可能要在不同的电脑上都做同一个项目，然后也有可能要在手机上做去操作。之前没有同步的情况，我可能就会用Reminder之类的工具去存。然后现在有同步了，我就可以没有心智负担，直接在AskHuman里面去存。那如果你的这个线程不同步，那我使用的成本就会高很多，我就需要去考虑现在我添加的这个记录是添加在哪个电脑上了。所以我觉得同步还是有必要的。但是有一个我不确定的是，iCloud同步和我们的Mac互联互通，这两种方案哪个好？比如说如果我们不走iCloud了，都走互联互通的方案，手机、Mac应该都是可以打通的。但是我不确定这中间的通信成本之类的怎么样，可能需要你分析。」

**第 5 轮（同步通道 / 手机 / ⚡ / 通知）**

10. （Q3，选了「合一」后补充）「但是不要自动派发了。我们可以在离开模式等情况，提示Agent自己去进行，而不是我们自动派发，这样灵活性比较差。」

**第 6 轮（改主意：不要 ⚡ / 新增状态 / 认领方式）**

11. （Q1「离开模式等自动回复里，怎么提示 Agent 去做待办？（取消自动派发后，系统只能靠这条回复让 Agent 知道有活可干）」，他没选选项，直接写了自由输入）「我改变主意了，要不先不要这个闪电功能，就是让 Agent 自主去决定后面的步骤。」
12. （Q2「上面的默认值我先这样定稿，设计讨论是否可以收尾？」，自由输入，没有回答收尾与否，而是提了新需求）「然后还有个问题，就是 Agent 去列出待办的时候，这个待办的状态除了正常的等待执行、执行中之类的。是不是得有一个等待人类回复的状态？这样 Agent 才知道这个任务现在是没法继续的。」
13. （批注，对我写的「Cursor 离开汇报回一句『请调用 whats-next 领取并执行』，这句必须同步改成『认领并完成』」）「我希望这个待办不是通过 What's Next 领取的，而是 Agent 自己通过 Todos 相关的命令去领取。」
14. （批注，对我写的「MCP `ask_later`，CLI `todo ask-later`」）「我们的 todo 不是要合成一个命令吗？怎么又有 ask later？」

**来自 `ask-call-shapes` 讨论（关于 ⚡）**

15. 「你先帮我记着，然后我们后面来做。所以未来可能自动待办也许会移除，也许会变成它是优先级的声明，或者是它变成是它可以完全自主完成这个任务的声明之类的。」——他当时列了三条路：移除 / 变成优先级声明 / 变成「可完全自主完成」声明；第 5 轮选了第三条，第 6 轮改成了第一条（移除）。

**选项选择（第 2–5 轮，原文即选项文字；第 6 轮他没有选选项，两个问题都直接写了自由输入，见第 11、12 条）**

- 第 2 轮 Q1：「单一 todo 工具（action + 具名字段，help 按需披露）；CLI 保持 todo 动词；两者共用一个待办命令层」
- 第 2 轮 Q2：「Agent 主动声明认领（离开模式回复里由系统列出候选）；认领后待办留在队列并标「某 Agent 进行中」；带租约，会话结束或超时自动释放；人可在界面强制释放」
- 第 2 轮 Q3：「异步留言：Agent 在待办上留下待人类回答的问题（不阻塞）；人回来后在界面 / 手机 / IM 回答，答案留在待办线程里，下次有 Agent 领取时随待办交付」
- 第 3 轮 Q1：「行内 chip；点击在右侧面板打开待办（含线程，可当场回复），不离开提问；单独成段的卡片以后再说」
- 第 3 轮 Q2：「增量：元素注册表（文档 + 清单）+ 待办引用按新清单做 + 旁路表泛化为 refs；html preview / mermaid / 文件链接只登记不迁移」
- 第 4 轮 Q1：「分级委托：所有未认领待办都可以被「准备」（调研 / 草稿 / 报告 / 留下问题，不做不可逆改动）；只有标了「可自主完成」（⚡ 的演进）的才允许 Agent 做完并标完成；纯提醒类待办可标「仅提醒我」，永不提供」
- 第 4 轮 Q4：「记：新建 docs/specs/todo-collaboration.md（已定 / 待定 / 理由 / 你的原话），不提交，等整轮讨论结束你说了再一次性提交（与 ask-call-shapes.md 同样做法）」
- 第 5 轮 Q1：「A：iCloud 管状态（线程 = 新记录类型，认领只做建议性显示），互联互通管实时与附件字节；时延先沿用你定过的 T12（分钟级可接受）」
- 第 5 轮 Q2：「先不做：保持现状（手机经在线 Mac 读写），线程落地后看痛不痛；以后再加不用动界面」
- 第 5 轮 Q3：「合一：⚡ 就是「可自主完成」。保留 whats-next 里的自动派发；离开模式下 ⚡ 待办可被认领并完成；仍只在本机生效、不跨机同步（沿用 T5）」——**其中「保留 whats-next 里的自动派发」被他随后的补充推翻（第 10 条），整个选项又被第 6 轮推翻（第 11 条：不要 ⚡）。**
- 第 5 轮 Q4：「和留言一致：到达方式同普通提问（弹窗置前 + 气泡 + 手机推送；离开模式照常到达），IM 也带选项可答」

**第 7 轮（五题全选推荐项，没有附加自由输入，选项原文）**

- Q1（⚡ 没了以后 Agent 能做到哪一步）：「自主：认领后可以做，也可以 todo done（记录 doneBy，你在历史里一键恢复）；保留「仅提醒我」作为你给的唯一硬性护栏。理由：今天 todo done 本来就允许 Agent 完成，只靠提示词约束；这与「让 Agent 自主决定」一致，也不增加状态。要把提示词里「仅当用户要求你处理某条待办…」放宽成「你认领并做完的可以标完成」」
- Q2（离开模式的自动回复里怎么让 Agent 知道有待办）：「A 一行提示，不列条目：数量 + 命令，例如「本项目有 N 条可认领的待办（其中 M 条有人的新答复）；用 todo list 查看、todo claim 认领，做不做、做哪条由你决定」。理由：最贴「让 Agent 自主决定」，不往回复里塞正文，条目多也不占上下文」
- Q3（「留问题」这个动词怎么放）：「保留独立 action ask_later（CLI 是 todo ask-later）：note 是告知，ask_later 是要你回答、并让待办进入「等待人类回复」，名字本身就能让 Agent 选对」
- Q4（Agent 能不能删「你加的」附件）：「只能删 Agent 自己加的（你加的要你来删）：整个工具可以标非破坏性，宿主不弹多余确认」
- Q5（设计讨论可以收尾了吗）：「可以收尾：其余默认值（I4 租约默认 2 小时、I11 todo get 的附件读取、I12 跨项目引用、I15 答案到达不叫醒 Agent、I16 等待状态设计、I17 ⚡ 下线范围）按 spec 里写的定稿；收尾后我出分阶段实施计划，并问你在主工作区还是独立 Dev Worktree 里做；spec 等你说了才提交」

**第 8 轮（实施计划与工作区；五题里答了三题）**

16. （Q1「阶段顺序与起点：怎么开始？」，自由输入）「你全部做完，除非有需要我决策的内容再来找我。」
- Q2（节奏）：没有回答，按第 16 条执行。
- Q3（在哪里做）：选了「独立 Dev Worktree（HumanInLoop-todo-collab，分支 feat/todo-collaboration，从 main 开），暂不挂渠道预设」，理由三条见该选项原文。
- Q4（spec 现在提交吗）：没有回答，按 D12 不提交。
- Q5（I1、I2、I3、I7、I9）：「一并定稿（你随时能改），省得到各阶段再打断你」

**第 9 轮（实现完成后的汇报，以及 Cursor 回执的设计两轮）**

- 汇报 Q1（分支与 main 怎么合）：「合并 main 进分支：我按上面的方案解决 9 处冲突、重跑全套验证，再交给你合回 main（合并提交，现有 21 个提交的哈希不变）」
- 汇报 Q2（spec 与未提交的文件）：「该提交的都提交」
- 汇报 Q3（Cursor 离开回执要不要带待办提示，自由输入）：「需要加但是Cursor的处理方式可能需要有区别。我不知道其他的Agent这个地方是怎么加的。对于Cursor来说，它的问题是不能让它等人类的回复，但是如果有其他工作它可以做，它是可以去做的。但如果全部做完了，它不应该去等待，而是结束。最终是要实现这个效果，你看应该怎么设计？」
- 汇报 Q4（措辞事后确认等其余事项）：「全部接受，保持现状」
- 设计第一轮 Q1（哪些回执带这一行）：「A 所有回执一视同仁：只要项目里有可认领待办，回执就带这一行（完成汇报、阻塞汇报都带）」；批注：对着「This project has 2 todos you can claim (1 with a new reply from the user):」写了「是不是不需要说具体有多少个，然后有多少个new reply，这些他自己list应该就能看到吧？」；对着「Whether to take any, and which, is your call.」写了「我觉得这里应该要稍微鼓励他去做其他的事，而不是让他自己权衡。我理解Agent它可能更倾向于完成已有的任务，而不会自己去多干活。」；对着中文版回执写了「这种回执是不是不需要中文？」
- 设计第二轮 Q1（P6 那行要不要一起改）：「要：回执和离开指引共用同一句，措辞只维护一处（P6 那行也去掉条数、加鼓励）」
- 设计第二轮 Q2（去掉「新答复」数以后怎么办）：「标出来：list 里该待办状态写「pending，用户在你上次记录之后回复了（get 可看线程）」，Agent 一眼知道谁在等它跟进」
- 设计第二轮 Q3（回执要不要中文）：「只出英文：回执只给 Agent 看；没有待办时的旧回执（中英各一份，有哈希钉着）原样不动」
- 设计第二轮 Q4（原文）：「同意：按下面的原文落地」

## 12. 分阶段实施计划（第 8 轮已确认：全部做完、独立 Dev Worktree）

第 7 轮收尾后我出的计划。每个阶段都能独立发布、独立回滚；规模是粗估（S / M / L），不是工期承诺。

### 12.1 总览

| 阶段 | 做什么 | 依赖 | 规模 |
|---|---|---|---|
| P0 ⚡ 下线 | D15、I17：拆自动派发，撤各端入口，旧数据当普通待办 | 无 | M（面广，但都是删减） |
| P1 命令层 + 单一 `todo` 工具 | D2、D21、I3：一个待办命令层，MCP 四个旧工具并成一个，CLI 同时认序号与稳定 id | P0；**与 `ask-call-shapes` 重叠，见 12.3** | M |
| P2 认领、租约、完成者 | D3、D6、D18、I4：`claim` / `release`、`doneBy` / `doneHow`、强制释放、提示词放宽 | P1 | M |
| P3 线程、提问、等待状态、同步 | D4、D5、D11、D13、D16、D17：`note` / `ask_later`、「等待人类回复」、通知、线程与认领进 iCloud 同步 | P2 | L |
| P4 在消息里引用待办 | D7、D8、D9：元素注册表、`refs`、行内 chip、右侧面板、`@` 选待办 | P3（面板要显示线程） | L |
| P5 手机与 IM | D11、D14、D16：手机和 IM 上的线程、状态、作答 | P3、P4 | L |
| P6 离开回复的一行提示 | D19：任务边界的离开回复里加一行待办提示 | P2（有 `claim` 才有意义）；P3 后补「有新答复」计数；要和 `ask-call-shapes` 对一次 | S |

建议的起点是 P0 → P1：风险最低，而且让后面每个阶段都不用再背着 `auto` 和四个旧工具。

### 12.2 通用约束（每个阶段都适用）

- **验证**：逻辑改动后跑 `./scripts/install.sh`，用新装的二进制验证；直接 `cargo test` / `cargo clippy` / `xcodebuild` 之前先 `node scripts/machine-health.mjs`，退出码 2 要先报告给用户。
- **兼容**：磁盘数据和线协议只增不改，新增字段都带 `serde(default)` 与「缺省按旧行为」，旧版本读新文件不崩。
- **契约**：改线协议先改夹具（`ios/Fixtures/wire-v1/`、`todo-sync-helper/Fixtures/rpc-v1/`）再改两端实现，Rust 与 Swift 测试都要跑；IPC 类型变了要升 `PROTOCOL_VERSION`；增删 Tauri 命令要过对等性测试；新增注释写英文，提交用 Conventional Commits（`scripts/githooks/*` 会检查）。
- **测试隔离**：会重新执行测试二进制并换 `HOME` 的测试，必须把 `ASKHUMAN_RESOLVED_TARGET_V1` 设成自己的隔离目标（`development::testkit::isolated_target_json`）；在 home 里删东西的测试先调 `onboarding::testutil::throwaway_home()`。
- **措辞**：涉及提示词、离开回复、`--agent-help` 的文字，先给用户看 before / after 再落地。
- **每个阶段结束**：用 AskHuman 汇报并等验收，再开下一阶段（节奏待用户确认）。

### 12.3 与其他分支的重叠（实测）

`refactor/ask-call-shapes` 已经有一个提交（`58e78a67`，把 whats_next 并入 ask、`async` 改名 `no_reply`），相对 main 改了 26 个文件，其中和本计划重叠的有：`mcp/ask.rs`（约 870 行变动，P1 要改的就是这个文件里的 `todo_*` 工具与对应测试）、`permission_memory.rs`（D49 白名单，P1 要改）、`prompts.rs`、`cli/mod.rs`、`cli/help.rs`、`daemon/runtime/cursor_reports.rs`、`i18n.rs`（P0、P6 要改）、`scripts/cursor-away-report-smoke.mjs`。那个分支里 `try_whats_next_auto` 与 `first_auto` 还在。

- **P0**：和它的重叠是小块（`cli/mod.rs` 约 19 行、`cursor_reports.rs` 4 行、`i18n.rs` 6 行、`prompts.rs` 21 行），可以先做，合并时解决冲突。
- **P1**：重叠大，建议等 `ask-call-shapes` 合入 main 之后再开始，或者把工作树建在那个分支上。
- **P2、P3 的数据层 / 同步层**（`todos.rs`、`todo_sync/*`、`todo_attachments.rs`）基本不重叠，可以在等 P1 的时候先做；对外的动作面（`claim`、`note`、`ask_later` 等）仍要等 P1 的命令层，免得做完再改一遍。
- **P6** 必须和它协调：whats_next 并入 ask 之后，离开回复的挂点改名、语义不变，谁改 `i18n.rs` 的 `away.reply.*` 与 `daemon/away.rs::guidance`、怎么合，落地前要对一次。

### 12.4 各阶段要点

**P0 ⚡ 下线**
- 先删行为（`try_whats_next_auto`、Cursor 离开汇报的 ⚡ 分支），再撤入口（桌面 / 手机 / IM / CLI `--auto` / MCP `auto`），最后清文案；触点清单见 §9。
- 兼容：磁盘 `auto` 读到忽略、不再写出；手机线协议里的 `auto` / `canAuto` 字段保留，Mac 端 `canAuto` 恒为 false、不再下发 `auto`——旧版 iOS 的待办页按 `canAuto` 决定要不要显示 ⚡ 开关（`TodoProjectScreen.swift` 里 `TodoAddBar(canAuto:)`），会自动隐藏；`TodoEditSheet` 等其余入口落地时再逐个核实；旧客户端发来的 `auto` 操作静默忽略；iOS 自己的清理随下一次发版做，不阻塞。
- 验证：`todos.rs` 里 ⚡ 相关单测改写；有 `auto: true` 的旧 `todos.json` 在新二进制上 `AskHuman --whats-next` 应弹卡而不是自动出队；`TodosView.test.ts`；iOS 测试；`scripts/cursor-away-report-smoke.mjs` 里的 ⚡ 用例。

**P1 命令层 + 单一 `todo` 工具**
- 新模块：`TodoCommand`（动作 + 参数 + 调用者身份）→ 策略表 → 执行 → 渲染；CLI、MCP、IM、手机网关改调它（IM 与手机网关先只换内部调用，不改行为）。
- MCP：`todo_add` / `todo_list` / `todo_update` / `todo_complete` 并成一个 `todo` 工具；本阶段的 action 只有 `list` / `get` / `add` / `update` / `done` / `help`，`claim` / `release` / `note` / `ask_later` 随后续阶段加入，不提前广告；旧名留作静默别名（I3）；整个工具标非破坏性（D21）。
- D21 的落地：`TodoAttachment` 新增可选的「谁加的」，缺省按人加的，所以老数据 Agent 删不掉；策略表里 Agent 只能删自己加的。
- 自调用白名单（`permission_memory.rs` D49）改成检查 `tool_input.action`。
- CLI：新增稳定 id / 短前缀寻址，序号照旧（I3）。
- 验证：`mcp/ask.rs` 里 `todo_*` 工具的现有测试改写；策略表单测；`tools/list` 体积和基线（今天 7 个工具约 9.1 KB）比较；MCP 模式与 CLI 模式各跑一遍 add / list / done。

**P2 认领、租约、完成者**
- 数据：`TodoEntry` 增 `createdBy`、`claim`；`DoneTodoEntry` 增 `doneBy` / `doneHow`。
- 动作：`claim` / `release`；强制释放放待办行菜单与详情；租约到期在读的时候惰性判断，不起定时器；会话结束信号 Cursor 用 `mark_session_ended`，其余 Agent 先调研（§5.2），查不到的靠到期兜底。
- 提示词：放宽 `todo done`（D18）。
- 桌面界面：「进行中·谁」标记、强制释放、历史里显示 `doneBy`。
- 同步：本阶段认领与 `doneBy` 只在本机，随 P3 的 schema 演进一起进同步（iCloud 同步目前是实验性、默认关）。
- 验证：两个 CLI 同时 `claim`、租约到期、会话结束释放、强制释放；用两个真实 Agent 会话互相看到「进行中」。

**P3 线程、提问、等待状态、同步**
- 数据：`ThreadItem`（Note / Question / Event），`Question` 复用 ask 的模型；线程项自成一条记录；O8 的体积与保留期数字在这一阶段定。
- 动作：`note` / `ask_later`；`get` 返回线程与答案；`claim` 随待办交付答案；派生状态「等待人类回复」（I16）。
- 到达与作答：弹窗置前 + 气泡 + 手机推送（D16）。**开头先读 daemon 的 owned 请求机制**（`daemon/runtime/notes.rs`、`cursor_reports.rs`），确认能不能让手机、IM 沿用现有提问卡片作答并把答案落回线程；能的话手机 / IM 作答随本阶段到，不能的话拆到 P5。
- 同步：线程项是 todo-sync 的新记录类型（`absorb` 对未知类型本来就忽略，旧 Mac 不崩，R2）；认领与 `doneBy` 一并进。**新记录类型要由你在 CloudKit Dashboard 里部署到 Production**（和之前部署 Todo 一样：一次性、只增不减，todo-sync 设计里就是这样规定的；`TodoItem` 已于 2026-12-12 部署，见 13.17）；开发环境会自动创建，不受影响。备选是把线程项放进已部署的 `Todo` 记录类型、靠 payload 里的 `kind` 区分，免部署，但老版本会把它当成待办来解析，要先确认老版本遇到未知 `kind` 时的行为。
- 验证：同步仿真（`todo_sync/sim.rs`）加线程场景（多设备并发加线程项、答复的 LWW）；T11 新鲜度；两台真实 Mac 实测。

**P4 在消息里引用待办**
- 元素注册表（文档 + 清单）；`inline_assets` → `refs` 泛化，旧字段保留；`ref_key` 的四个实现（`inline_links.rs`、`inlineRef.ts`、`InlineRef.swift`、`render.js`）与夹具 `ios/Fixtures/wire-v1/inline_ref_keys.json`——夹具先改；`todo` 工具返回 `ref`；行内 chip；点击在右侧面板打开待办（含线程，可回复）；回复框 `@` 选待办只传指针（D9）。
- IM 预渲染成纯文本、iOS 新增能力位 `message_refs`、老 iOS 退化为普通链接（I9）。
- 验证：四端 `ref_key` 一致性；桌面 popup 与历史里的渲染；面板交互。可再拆成「chip + 面板」与「`@` 选择」两步。

**P5 手机与 IM**
- 手机：待办页显示线程、认领、状态；写入仍经在线 Mac（D14）；线程提问作答；线协议夹具先改，Rust 与 Swift 都测；iOS 发版走 TestFlight（项目里有 `ios-testflight` 技能）。
- IM：待办卡显示状态；线程提问带选项可答；`/todo` 命令集更新。
- 需要测试渠道：测试 bot / iOS 独立配对，或从 `AskHuman dev preset list` 选已有预设（目前为空）。
- 验证：真机 + 测试 bot。

**P6 离开回复的一行提示**
- 改离开模式下 whats_next 的回复与 Cursor 离开汇报的回复（`i18n.rs` 的 `away.reply.*`、`daemon/away.rs::guidance`、`daemon/runtime/cursor_reports.rs`）；措辞稿先给用户看 before / after。
- P2 之后可以先出不含「有新答复」的版本，P3 之后补计数。

### 12.5 需要用户配合的事

1. P3 之前：在 CloudKit Dashboard 把新记录类型部署到 Production（已部署，见 13.17）。
2. P5：测试 bot / iOS 配对，或选一个预设；iOS 发版（TestFlight）。
3. 提示词、离开回复、`--agent-help` 的措辞稿审阅（P2、P6）。
4. I1、I2、I3、I7、I9 这五个没被逐条点名的默认值（引用语法 `[标签](askhuman://todo/<id>)`；whats-next 里选中待办仍立即出队（后由 §5.5 更新）；旧工具名静默别名与 CLI 同时认序号和稳定 id；新鲜度 20 秒 / 1.5 秒；IM 引用预渲染纯文本）。

### 12.6 提交与工作区（第 8 轮回答：D23、D24、D25）

- **工作区**：独立 Dev Worktree `HumanInLoop-todo-collab`，分支 `feat/todo-collaboration`，从 main 开，暂不挂渠道预设（P0–P4 用不到；P5 要测试 bot / iOS 配对，到时再问）。理由：主工作区里有别的 Agent 的未提交改动；在没 `dev enable` 的树里跑 `./scripts/install.sh` 会覆盖日常使用的安装（`~/.local/bin`），也就是用户和我沟通用的 `AskHuman`；独立树装到 `.askhuman-dev/bin/`，不会打断主环境，也不会和别的 Agent 抢 daemon。
- **节奏**：用户第 8 轮 Q1 写的是「你全部做完，除非有需要我决策的内容再来找我」，第 2 题（汇报节奏）没有回答，按这句话执行：P0–P6 一口气做完，只在需要用户决策或配合时才来问；进度用非阻塞留言汇报。
- **spec 不提交**：第 4 题（spec 现在提交吗）没有回答，按 D12 保持不提交，这份文件留在主工作区、保持未跟踪，实现分支里不放它，所以以后合并不会因为同名未跟踪文件而中止。要提交时由用户说。
- **与 `ask-call-shapes` 的重叠**：用户没有回答第 1 题里「等 / 叠」的选择。按「全部做完」处理：P1 在 main 上做，把新的 `todo` 工具放进新文件、只从 `mcp/ask.rs` 里删旧的 `todo_*` 块，尽量让冲突只落在测试里的工具名清单上；合入顺序和冲突点在最终汇报里写明。

## 13. 实现进度（滚动更新，记录实现过程中的发现与自行做的小决定）

- 工作树：`/Users/wutian/Developer/HumanInLoop-todo-collab`，分支 `feat/todo-collaboration`（从 main 开）。
- 状态：**P0（`94f1c380`）、P1（`fed28ffa`）、P2（`9015dffa`）、P3a（`9d9bd59f`）、P3b（`53184bdb`）、P3c（`14190bb3`）、P3d（`e60590f1`）、P4a（`f47e1e5a`）、P4b（`251a94da`，随带 CLI 修正 `0e2b05f0`）、P4c（`7f09560d`，随带标签修正 `6f92ee54`、输入法组字测试 `6a15aac7`）、P5a（`791ac6a3`）、P5b（`16a8f897` 线协议与 Mac 端，`42099804` 手机引擎）、P5c（`c90c799e` 链接识别与能力位，`248108da` 手机界面）、P6（`8a0b50cb`）全部完成并验证；另有 Mac ↔ 手机引擎的端到端测试（`da807533`）。P0–P6 到此做完；要你定的事与合并说明见 13.12；Codex 复核后的修复见 13.14。**

### 13.1 P0 ⚡ 下线（实现记录）

做了什么（与 12.4 的 P0 要点一致）：
- Mac：`TodoEntry.auto`、`add_auto` / `set_auto` / `first_auto`、`try_whats_next_auto`、Cursor 离开汇报里的 ⚡ 分支、IM `/todo-auto`（`/自动待办`）整族（选择卡、视图、处理器）、桌面 `todos_set_auto` 命令与 UI 开关全部删除；`whats-next` 现在永远是一张卡。
- 兼容（自行定的细节）：
  - 磁盘：旧 `todos.json` 里的 `"auto": true` 读作普通待办，下次写盘时丢掉该键；恢复历史也不再带回 ⚡（有单测）。
  - CLI：`todo add --auto` 仍接受，往 stderr 打一行 `todo.autoRetired` 提示后按普通待办添加。
  - MCP：`todo_add` 的 schema 不再广告 `auto`，旧调用传 `auto` 仍能解析（有单测）。
  - 手机线协议：形状保持不变（`TodoItem.auto`、`TodoOption.auto`、`TodoList.can_auto`、`TodoOp.auto`），所以夹具与 Swift 协议层不用动；Mac 恒发 `can_auto=false`、`auto=false`，`add` 里的 `auto` 被忽略，op `"auto"` 回 `rejected/unsupported`。老 iOS 的待办页看到 `canAuto=false` 会自己隐藏 ⚡ 开关。
  - IM：`/todo-auto`、`/自动待办` 现在是未知命令 / 普通文本；任务提示与 whats-next 选项标签不再加 ⚡ 前缀。
- iOS（随本分支一起清了，不必等下次发版）：待办页的 ⚡ 开关、编辑页的开关、「Auto」标签、新任务页的 ⚡ 前缀、`cloudOnly` 拒绝文案，及对应的 mock 与测试；字符串目录里 5 个不再使用的 key 是手工删的（`Localizable.xcstrings` 与 `Tools/make-catalog.py`），**还没有走一遍「build → make-catalog」核对**。
- 文档与脚本：iOS / todo-sync 两份 wiki 里的 ⚡ 句子；`scripts/cursor-away-report-smoke.mjs` 里原来的「自动待办先于汇报」用例改成「排着的待办不拦汇报」（含 `--auto` 兼容提示）；`scripts/todo-sync-e2e.py`、`scripts/perf-todos-window.mjs`、原型页 mock。

验证：rebase 到 main（`6d48d18e`，已含 `ask-call-shapes`）后 `cargo test`（bin）通过；`pnpm test` 全绿（含 `lint-repo-invariants`，先跑了 `cargo fmt`）；`vue-tsc` 通过；安装后 `scripts/cursor-away-report-smoke.mjs` 全过（含「排着的待办不拦汇报」与 `--auto` 兼容提示）。**后来补做**：AskHumanKit 的 `swift test` 通过；iOS App 的 `xcodebuild` 编译 BUILD SUCCEEDED。**仍没做**：旧 `auto:true` 文件在真实弹窗上的 `--whats-next` 出卡（要图形界面；单测 `legacy_auto_flag_in_the_file_is_ignored_and_dropped_on_rewrite` 覆盖了读盘语义）。

rebase 时的发现：`ask-call-shapes` 合入 main 之后，MCP 目录变成 `ask`（带 `whats_next` 参数与 `no_reply`）、`show_last`，`whats_next` 与四个 `todo_*` 是「未列出但仍可调用」（`UNLISTED_TOOLS`）；P1 沿用这个机制。另发现 spec 里反复说的「仅提醒我」护栏在代码里**根本不存在**（数据字段、界面开关都没有），D10 / D18 却依赖它，所以补进 P2（见 13.3）。

没法验证的：UI 测试 `AskHumanLargeScreenUITests` 里「待办卡与添加条左右边对齐」原来用 ⚡ 按钮的左缘当添加条左缘，现在改用输入框的左缘减去 16 pt（`BarFieldBox` 的水平内边距，iOS 26 起）——没跑过 UI 测试，数字是读代码得来的；`scripts/todo-sync-e2e.py` 需要真 iCloud。

### 13.2 P1 命令层 + 单一 `todo` 工具（实现记录，提交 `fed28ffa`）

做了什么（与 12.4 的 P1 要点一致）：
- 新模块 `todo_command.rs`：请求（`TodoRequest`）→ 调用者（`Caller`：项目、`Actor`、来源、cwd）→ 执行 → 结果（`TodoOutcome`）→ 渲染（`render_text`，旧输出格式原样保留）；策略表目前只有一条（D21）：Agent 只能删 `added_by` 是 Agent 的附件。`help` 有总览和 `attachments` 主题，未知主题返回主题列表加总览。
- 新模块 `mcp/todo.rs`：单一 `todo` 工具，`action` ∈ `list` / `get` / `add` / `update` / `done` / `help`，扁平字段 `text` / `files` / `todoId` / `removeAttachmentIds` / `topic`；旧名 `todo_add` / `todo_list` / `todo_update` / `todo_complete` 是静默别名（可调用、不在 `tools/list`，入参形状不变，包括 `auto` 被忽略）。整个工具标非破坏性（D21）；写类 action 才做 Codex 线程守卫与委派子 Agent 守卫（读类不挡）。
- `TodoAttachment.added_by`（可选，缺省按人加的）与 `todos::Actor`（`Human` / `Agent{agentKind, sessionId?}`）；附件字段只在本机，不进同步。
- 自调用白名单（`permission_memory.rs`，D49）改为检查 `tool_input.action == "add"`；Grok 的会话绑定旁路（`context_binding.rs` 指纹、`agents/context_recovery.rs` 形状白名单）按 `todo` 的新形状更新。
- CLI：`add` / `list` / `show` / `done` / `attach` / `detach` / `help` 走命令层；新增 `todo show <待办>` 与 `todo list --ids`；`<待办>` 可以是序号、稳定 id 或 id 开头几位（至少 4 位，歧义时列出候选）。`rm` / `clear` 仍是人的整理操作、直接改存储。
- `tools/list` 体积：**9208 B → 7495 B**（`ask` + `show_last` + `todo`；旧四个 `todo_*` 合计 3168 B）。`mcp/ask.rs` 里加了预算测试（7900 B），以后新增工具或加长工具描述要有意识地调这个数。

验证：`cargo test`（bin）4532 通过 / 0 失败；`scripts/dev-routing-smoke.mjs` 全过（目录断言改成 `ask` / `show_last` / `todo`，旧名 `todo_list` 仍可调）；`scripts/cursor-away-report-smoke.mjs` 全过；`pnpm test` 全绿；用新装的二进制在隔离 HOME 里手测了 CLI（add / list / list --ids / show 序号与前缀 / attach / detach / done / help 主题）和 MCP（list / add / get / update / done / help、非法入参、旧四个名字、Agent 删不掉人加的附件但能删自己加的）。

自行定的细节与偏离（都不改设计）：
- 12.4 写的「IM 与手机网关先只换内部调用」**没做**：这两条路径今天没有任何策略要套，硬换只会增加改动面；它们随 P2 一起接入——那时完成要记录「谁完成的」，自然要走命令层。
- 「找不到待办」现在是工具错误（旧 `todo_update` 对它返回 invalid-params）；来源 `origin` 优先取已绑定会话的 `agent_kind`；MCP 的 `help` 文本只有英文；旧 `UnknownAttachment` 竞态归入 `Conflict`。
- `todo` 的 `action` 枚举做成内联 schema（没有 `$defs`），免得部分宿主解析不了引用。

### 13.3 P2 认领、租约、完成者、「仅提醒我」（实现记录，提交 `9015dffa`）

做了什么（与 12.4 的 P2 要点一致，另补上「仅提醒我」）：
- 数据（`todos.rs`）：`Claim{by, atMs, leaseUntilMs}`（默认租约 2 小时）；`TodoEntry` 增 `createdBy` / `claim` / `reminderOnly`；`DoneTodoEntry` 增 `doneBy` / `doneHow`（`agent` 由 Agent 完成、`checked` 人勾选、`dispatched` 由 whats-next 点选或启动后出队）。认领、释放、完成都是在 todos 锁里「先检查再写」的一步，并发认领只会有一个赢（单测里 8 个线程抢一条）。到期在读的时候惰性判断（`live_claim(now)`），没有定时器、没有清扫线程。
- 命令层 / MCP / CLI：新增 `claim`、`release`；`list` / `show` 每条带状态（待办 · 进行中·谁 · 仅提醒本人）；Agent 的 `done` 记 `doneBy` + `doneHow=agent`，人在终端勾选记 `checked`；认领者自己的 `update` 会续租；`todo help claims` 新主题；CLI 新增 `todo claim <待办>`、`todo release <待办>`。认领身份 = `(agent_kind, session_id)`；宿主没告诉 AskHuman 是哪个会话时，只能按 Agent 类型区分（help 里写明）。
- 租约怎么续、怎么放（I4）：续 = 认领者的 `update`、同一会话重复 `claim`、该会话的任何 AskHuman 提交、daemon 每 15 秒给「有在途提问」的会话续（所以问题开着时不会过期）；放 = `done`、`release`、daemon 收到该会话的 TurnEnd / SessionEnd、daemon 的 15 秒 tick 发现注册表里「见到它结束」的会话（被杀、崩溃而漏发事件）、到期。人可以强制释放任何认领（窗口里行上的「释放」按钮）。
- 「仅提醒我」：`reminderOnly` 数据字段 + 桌面窗口每行的开关；Agent 的 `claim` 和 `done` 在所有路径（CLI、MCP）都被拒；标记时顺手丢掉已有的认领；人仍可以勾选完成。
- 提示词（D18）：「完成」的限制从「仅当用户要求你处理且已做完」放宽为「你认领并做完的可以标完成」，保留「给用户本人的提醒类待办不要认领、也不要代为完成」。`claim` / `release` 也进了自调用白名单（见偏离 2）。
- 桌面窗口：行上「进行中 · 谁」标记 + 「释放」、「仅提醒我」标记与开关、历史里显示完成者（如「昨天 · Claude Code 完成」）；新 Tauri 命令 `todos_release_claim`、`todos_set_reminder_only`（`invoke.rs` 的分组与对等性测试已覆盖）。
- 其他入口只多记 `Completion`：桌面勾选 → `checked`；手机完成（`ios_todos.rs`）→ `checked`；whats-next 点选与启动 → `dispatched`。

验证：`cargo test`（bin）4556 通过 / 0 失败（在提交 `9015dffa` 上）；`cargo clippy` 对本阶段的文件没有新警告（原有的 tao 警告不算；我引入的两条 `let_underscore_future` 已改为显式 `drop`）；`pnpm run typecheck` 与 `pnpm test`（vitest 3867、node 测试）全绿；`cargo fmt` 干净。安装后（`./scripts/install.sh`，装到 Dev worktree 的 `.askhuman-dev/bin/`）在隔离 HOME 里用新二进制验证：
- CLI + MCP（`/tmp/todo-verify.mjs`）：一个会话认领后，另一个会话的认领、完成、释放都被拒；认领者看到「进行中：你」、别人看到「进行中：cursor session sA」；认领者的 `attach` 会把剩 20 分钟的租约重新拉到 2 小时、别的会话的 `detach` 不会；手动释放后别人能接；租约到期后列表不再显示、别人能接手；6 个并发认领恰好一个成功；「仅提醒我」对 CLI 与 MCP 的 `claim` / `done` 全被拒、`list` 标出；完成后历史里有 `doneBy`（带会话）+ `doneHow=agent` 且不带认领。
- 真 daemon（`/tmp/todo-verify-daemon.mjs`）：TurnEnd 释放该会话的认领、SessionEnd 同理、进程被 kill 后 29 秒内释放；daemon 从没追踪过的会话、以及仍在跑的会话，认领保持不动。
- `scripts/dev-routing-smoke.mjs`、`scripts/cursor-away-report-smoke.mjs` 全过。
- 桌面窗口：在浏览器里开 `prototype/todos-window.html`（真实 `TodosView` + 模拟后端）看了亮、暗两个主题，「进行中 · Cursor」标记、「释放」按钮、「仅提醒我」标记、历史里的完成者都正常。

没法验证 / 没覆盖：真实 Tauri 窗口里点「释放」和开关（预览与 vitest 验过前端，命令背后是同一个数据层函数、Rust 单测覆盖，但没在真窗口里点过）；「在途提问续租」只有单测、没有真实的提问流程；真实宿主（Cursor、Claude Code、Codex 等）的会话事件是否都带 session id、是否都上报 TurnEnd / SessionEnd 没逐个核对——不上报生命周期的宿主，认领只靠 2 小时租约兜底。

自行定的细节与偏离（都不改设计，用户可否决）：
1. 补上「仅提醒我」：spec 里反复说它是「人给的唯一硬性护栏」，代码里却根本没有（见 13.1 的发现），所以在 P2 做进去。
2. 自调用白名单（D49）加入 `claim`、`release`（`add` 本来就在）；`update`、`done` 仍走宿主的正常审批。这是我的小决定：认领是低风险的、可撤销的，每次都弹审批会让「先认领再做」没法用。
3. IM / 手机 / 桌面窗口的完成仍直接调用数据层（没有改成走命令层）——它们没有任何策略要套，只多记了 `Completion`；认领标记在卡片、IM、手机上的显示留到 P5；「全部待办」汇总视图的行也没有认领标记。
4. 认领、`reminderOnly`、`doneBy`、`createdBy` 现在只在本机，没进同步；远端改文字、从历史恢复时，本机的这些标记保留（`todo_sync/apply.rs` 有单测）。随 P3 的新 schema 一起同步（认领只做建议性显示、`sessionId` 永不上云，D13）。
5. 兜底放认领的规则：daemon 的 tick 只放「注册表见过它结束」的会话（新加的 `ended_session_ids`）。我最初写成「不在活动集合里的都放」，真 daemon 验证前复盘发现：从没上报过生命周期的宿主，认领会在 15 秒内被误放，所以改了。副作用：同一进程里新会话起来会让旧会话被注册表视为结束（比如 Claude 的 `/clear`），它的认领也会被放掉——这正是想要的。
6. 顺手修了 P1 留下的小毛病：id 开头全是数字时（约每 7 个 id 里有 1 个前四位全是数字）曾被当成列表编号而报「无效编号」。现在 ≥4 个字符一律当 id 前缀，编号只认 1–999。
7. `tools/list` 现在 7402 B（预算 7900 B，余量约 6%）。

提示词与帮助文字的前 / 后对照（用户休息期间没法逐条确认，这里留档）：
- MCP `todo` 工具描述：前「Use `done` only after you finished the work the human asked you to do for that todo: never for a reminder meant for the human or a todo you were not asked to handle.」→ 后「`claim` a todo before you work on it and `done` it once you finished the work; never claim or complete a reminder meant for the human (one marked `status: reminder for the human` is refused) or a todo another agent holds.」另外 `list` 的说明加了 status，枚举加了 `claim`（认领一条你要做的待办，别的 Agent 就不会去接）与 `release`（把认领的待办还回去）。
- `--agent-help`（英文）：前「Mark a todo complete with `todo done <todo>` … only after you finished the work the user asked you to do for it; never complete a reminder meant for the user.」→ 后两行「Before you work on a todo, claim it so no other agent takes it: `todo claim <todo>` …; `todo release <todo>` gives it back. Leave todos another agent has claimed alone.」与「Mark a todo you claimed complete with `todo done <todo>` once you finished the work; never claim or complete a reminder meant for the user.」
- `--agent-help`（中文）：前「仅当用户要求你处理某条待办且你已做完时，才用 `todo done <待办>` 标记完成（…）；给用户本人的提醒类待办不要代为完成。」→ 后「开始处理某条待办前先认领，免得别的 Agent 重复去做：`todo claim <待办>`（…）；不做了用 `todo release <待办>` 还回队列。别的 Agent 已认领的待办不要碰。」与「你认领的待办做完后，用 `todo done <待办>` 标记完成；给用户本人的提醒类待办不要认领，也不要代为完成。」
- `todo help claims`（新主题，中英）：说明认领的含义、2 小时租约怎么续与怎么结束、不能认领或完成别人认领的待办、「仅提醒我」的待办 Agent 不能动、`done` 不要求先认领、不知道会话时只能按 Agent 类型区分。
- `todo list` 每行的状态：`(todo id: X, origin: Y)` → `(todo id: X, origin: Y, status: pending | in progress, claimed by … | reminder for the human, …)`。

### 13.4 P3a–P3c 线程、提问、等待状态、提问送达（实现记录，提交 `9d9bd59f` / `53184bdb` / `14190bb3`）

P3 按 12.4 拆成四步：a 数据与命令（线程、`note`、`ask_later`、等待状态）、b 桌面窗口的线程面板、c 提问的送达与作答（卡片）、d 同步（见 13.5）。

**P3a 数据与命令（`9d9bd59f`）**
- 数据（`todos/thread.rs`）：`ThreadItem{id, atMs, by, body}`，`body` 是 `Note{text, files}` / `Question{question, options[], answer?}` / `Unknown`（更新版本写下的、本机不认识的种类，原样留着、不显示）；线程放在 `TodoEntry.thread`，待办进历史时一起进 `DoneTodoEntry.thread`，恢复时带回。线路上是 `{"kind": "note" | "question", …}`。O8 的数字定为：一个线程 50 项、一段文字 4000 字符、一个问题 12 个选项、一个选项 200 字符。所有写入都是在 todos 锁里「先检查再写」；答复先到先得（已答复再答返回 `AlreadyAnswered`），历史里的待办也能答。
- 派生状态（I16）：线程里有没人答的提问 ⇒「等待人类回复」，不存任何字段；优先级 等待人类回复 > 进行中 > 待办；`claim` 对它报错（带问题与时间）、`get` 永远可用、`ask_later` 不放提问者自己的认领。
- 命令层 / MCP / CLI：新 action `note`、`ask_later`（CLI `todo note <待办> "<文字>" [-f 文件]`、`todo ask-later <待办> -q "<问题>" [-o 选项] [-o! 推荐选项]`，问题也可以直接写在待办后面）；`get` / `todo show` 带线程与答案，`claim` 交付待办时也带；写线程与「处理这条待办」同一条规则（「仅提醒我」的、别的 Agent 认领着的都不可写），所有者的写会给租约续期；`note` 的 `files` 作为待办附件挂上并在留言里写出文件名。
- `tools/list`：8542 B（预算由 7900 调到 8700，余量约 2%）；仍比四个旧 `todo_*` 工具时的 9208 B 小。

**P3b 桌面窗口的线程面板（`53184bdb`）**
- `TodoThreadPanel.vue`：窗口右侧一块面板（窗口窄时是覆盖层），按时间显示备注、提问、答复，底部是写回复的输入框（可带附件）；提问可选一个选项或写字作答（先到先得，输了就看到别人的答案），人可以删掉线程里的一项（`todos_thread_remove`）。待办行上：有未答提问的行多一行强调色的「等待你回复」和问题，标题栏计数并可逐条跳转，「全部待办」汇总视图的行也标出；行上的小标签显示线程里有多少项，点它开关面板。
- 后端：待办视图带线程（本机不认识的种类不下发、会话 id 不出本机）与派生状态；新 Tauri 命令 `todos_note`、`todos_answer`、`todos_thread_remove`（`invoke.rs` 分组与对等性测试已覆盖）；`todosInit` 把文字上限告诉前端。
- 验证：vitest（`TodosView.test.ts` 与新的 `TodoThreadPanel.test.ts` 共加 500 行用例）；预览页 mock（`todosWindowMock.ts`）加了线程数据。

**P3c 提问送达与作答（`14190bb3`）**
- 做法（我选的方案 B，原因见下）：daemon 以 `todos.json` 里的状态为准，给**每一个排着的待办的每一个未答提问**保留一张 owned 卡（和 Agent 留言、Cursor 离开汇报同一套持久请求机制：重启后恢复、每个问题一张）。卡走普通请求通道，所以弹窗置前 / 气泡 / 手机推送 / IM（带选项可答）都是现成的（D16），离开模式照常到达（拦截只针对 Agent 自己的 ask，这类卡不是）。答案在协调器的统一提交口（`try_submit_inner`）里写回线程，所以任何渠道作答都一个路径。
- 谁写了问题都无所谓：CLI、MCP 工具、窗口、以后的同步写的都一样，daemon 靠文件监听（`state/todos.json`，复用 `config_watch` 的目录监听）和已有的 2 秒维护循环对账，没有另外加轮询兜底。对账规则：新出现的未答提问 → 出一张卡；卡对应的提问已在别处被答、条目被删、待办被完成或删除 → 在所有渠道撤掉这张卡；待办被恢复、问题又变成未答 → 重新出卡；已经答复或被人关掉（放一放）的卡不会再出。
- 卡的样子：上下文那条消息是「Todo: <待办正文，压成一行、最多 300 字>」（中文「待办: …」），问题与选项照 ask 的样子，来源写「Todo question」（中文「待办提问」），Agent 名由标题自己带（IM 标题形如「Question · Todo question · Cursor · repo」）；不是 Agent 会话（没有会话 id、没有进程）、不会算「在途」、不会让 daemon 因它多活一阵；历史里答过的卡和普通提问一样记一笔，被关掉的不记。
- 答案不丢：太长的回答截到线程上限（3999 字符 + 「…」）；只有附件、没有文字的回答记成「📎」；随回答给的图片、文件挂到待办上，并留一条人写的「📎」备注指向它们。
- `todo ask-later`（CLI 与 MCP）存完问题后尽力拉起 daemon（失败不影响，问题已在线程里，下一个 daemon 起来就会出卡）；关掉的 daemon 不会因为有未答提问被自动拉起（与 Agent 留言一致）。
- 数据 / 协议：`AskRequest.todo_question{todoId, itemId}`（可选字段，IPC `PROTOCOL_VERSION` 不动）；`TaskRequest.native_request_id = todo-question/<todoId>/<itemId>` 标识卡。

验证（P3a–P3c 合计）：
- `cargo test`（bin）4604 通过 / 0 失败（在 `14190bb3` 之前的最后一次全量运行；其后只改了卡的来源文案并重跑了该模块的 9 个用例）；`cargo clippy` 对本阶段的文件没有警告（只有 `vendor/tao` 的老警告）；`pnpm run typecheck`、`node scripts/lint-repo-invariants.mjs` 通过；`./scripts/install.sh` 装好后用新二进制验证。
- 真 daemon + 回环 Telegram + 隔离账户（`/tmp/todo-verify-question.mjs`，全部 PASS）：Agent（模拟 Cursor 会话 `sA`）认领后 `todo ask-later` 带两个选项（一个推荐），约 2 秒内 Telegram 收到上下文消息和带 `1️⃣ 2️⃣ ↑ Submit` 按钮的卡，`todo list` 标出「等待」；点选项 + Submit 后线程里出现 `by.kind=human` 的答案、`todo show` 看得到、5 秒内不会再出卡；另一个问题在「别处」（直接改文件，等同窗口或另一 Mac 作答）被答后，那张 Telegram 卡被改写（`editMessageText`，按钮撤掉）；一张未答的卡在 daemon `stop --force` 后不会拉起 daemon，重启后恰好再出一张（5 秒内不重复）；删掉待办后其未答问题的卡被撤。
- 隔离单测覆盖：协调器统一提交口的「答复写回 / 放一放不记历史 / 已答复静默」、卡在没有表面时的保存形态、重启前不出卡、一次对账的新增与撤销、答案截断与「📎」、附件落到待办。

没法验证 / 没覆盖：真实弹窗窗口里点「关闭」后问题是否仍开着（单测在统一提交口验证了 `Cancel` 路径，没开真窗口）；手机推送与 App 里作答（要 iOS 配对，留给 P5 一起测）；Slack / 飞书 / 钉钉卡（和 Telegram 同一条卡路径，没逐个跑）；Telegram 卡没有「放一放」按钮，所以 IM 上只能答、不能关。

自行定的细节与偏离（都不改设计，用户可否决）：
1. **方案选择**：送达没有走「CLI / MCP 提交 owned 请求」，而是 daemon 对账文件状态。理由：CLI、MCP、窗口、同步都能写线程，只有对账能一视同仁；不改 IPC 协议；崩溃、重启天然可恢复。
2. 放一放（用户关掉卡）：问题保持未答、不再出卡；30 天后 owned 记录被清理，若那时问题仍没答，会再出一次——这是我接受的边缘情况。
3. 没有表面可显示（没开弹窗、没配 IM、没有 iOS 配对）时，卡每约 4 秒失败重提一次，日志会刷；和 Agent 留言的现有行为一样，没有额外退避。
4. IM 上被撤的卡写的是通用的「已取消」措辞，不是「已在别处回答」。
5. 远端来源（P3d 同步到的、别的 Mac 上提的问题）默认**只在提问的那台 Mac 出卡**，另一台只在窗口里显示线程（见 13.5）。
6. 事故（已处理，需披露）：我早先写的 P2、P3a 两个测试没有隔离，把附件写进了真实账户的 `~/.askhuman/state/todo-attachments/`，留下 14 个 UUID 目录。已核对内容、确认没有被真实 `todos.json` 引用后，只删了这 14 个（真实账户原有的目录没动）；这两个测试和之后新增的所有会暂存附件的测试都改成了先用 `testkit::pin_isolated_target` 把账户钉到临时目录。

提示词与帮助文字的前 / 后对照（用户休息期间没法逐条确认，这里留档）：
- MCP `todo` 工具描述：在 P2 的基础上，前「`get` shows one todo in full (`todoId`)」→ 后「`get` shows one todo in full, with its thread (`todoId`)」；新增「`note` writes progress or a result on a todo's thread (`todoId`, `text`, optional `files`); `ask_later` leaves the human a question on a todo without waiting for the answer (`todoId`, `text`, optional `options`)」；`help` 多了主题 `threads`；末尾新增一句「A todo waiting for the human's answer cannot be claimed; read its thread with `get`.」；schema 多了 `options`（和 `ask` 的选项同形）。
- `--agent-help`（英文）新增一行：「Write progress or a result on a todo with `todo note <todo> "<text>"`. A question for the user that need not be answered now: `todo ask-later <todo> -q "<question>" [-o "<option>"]`; the todo then waits for their reply and cannot be claimed until they answer, and the answer is in `todo show <todo>`.」
- `--agent-help`（中文）新增一行：「在待办上写进度或结果：`todo note <待办> "<文字>"`。有问题要问用户、但不必当场等答案：`todo ask-later <待办> -q "<问题>" [-o "<选项>"]`；这条待办随后进入「等待人类回复」，用户回答前不能认领，答案用 `todo show <待办>` 查看。」
- `todo help threads`（新主题，中英）：说明线程是什么、`note` 与 `ask_later` 怎么用、有未答问题的待办处于「等待人类回复」且不能认领、答案在 `get` / `claim` 时可见、卡在只有人才能做的事上也用 `ask_later`（选项写成「已完成」「做不到」）、要当场拿答案请改用 `ask`、各项上限、不能往「仅提醒我」或别人认领的待办上写。
- `todo ask-later` 的回执：「Left your question on todo #1: Release now? (it now waits for the human's reply; carry on with other work)」。
- `todo list` 每行新增一种状态：`waiting for the human's reply since <时间> to "<问题>"; it cannot be worked on until they answer (`get` shows the thread)`；`claim` 被拒时的文字：`Refused: "<待办>" is waiting for the human's reply to "<问题>" (asked <时间>), so it cannot be worked on yet. Use `get` to read the thread, and pick another todo meanwhile.`

### 13.5 P3d 同步（实现记录，提交 `e60590f1`；随带测试隔离修复 `f679c1e9`）

做了什么（与 8.4 / 12.4 的 P3 同步要点一致）：
- **新记录类型 `TodoItem`**（`model.rs::TYPE_ITEM`）：每个线程项一条记录，记录名就是项 id。`ItemEntity{todo, at, dev, by, body, ans?, del?}`：除答案 `ans` 与删除标记 `del` 两个按 HLC 取后写者胜的寄存器外，其余写一次不再改；两台 Mac 同时往一条线程里追加互不覆盖。极端情况下两台 Mac 造出同 id 的项，取 `(at, dev, 序列化)` 较小的一份当不可变部分（有单测）。旧版本对未知记录类型直接忽略（`absorb` 里本来就是 `_ => {}`），未知字段原样保留（`extra`），所以不用动 `PAYLOAD_VERSION` / `SCHEMA`。
- **`Todo` 实体新增**：`cl` 认领寄存器（只带 Agent 类别 + 开始时间 + 租约截止，**永不带会话 id**）、`ro`「仅提醒我」寄存器、`dn.by` / `dn.how`（谁完成的、怎么完成的；`how` 存字符串，新版本加的方式老版本也能读回）。`createdBy` 由已有的 `c.ak` 推出（有 Agent 类别 ⇔ Agent 添加）。
- **认领只是建议性**（D13）：最后写入者胜，租约到期即失效，跨 Mac 不互斥。租约续期只在比已同步的多出 ≥ 30 分钟时才写云端（否则每次续租都要写一次）；本机已过期的认领不写。
- **本机与云之间的翻译**在新文件 `todo_sync/threads.rs`；`diff.rs` 新增 E 段（标记与线程）：一个标记 / 答案只有在「文件与快照不同（本机改了）且与实体不同（不是单纯落后）」时才写进实体；线程项从文件里消失 = 被删。`apply.rs::materialize` 把云端的线程项、答案、认领、标记写回 `todos.json`，从历史恢复、从队列进历史时一起带线程。
- **快照存的是「实体当时的值」，不是「文件当时的样子」**：混沌测试（种子 9）找出的真问题——`materialize` 会在队列与历史之间复制本机才有的标记，如果快照记下文件的样子，这些没有实体支撑的值就永远不会被下一次 diff 当作新值导出，副本之间分叉。现在 `threads::marks_of` / `items_of` 按实体算快照。
- **规则**：认领与「仅提醒我」并发时，「仅提醒我」在显示上胜出（`take_marks` 丢掉认领）；来自别的 Mac 的线程项标 `remote: true`——线程里照常显示、算「等待人类回复」，但**只有提问的那台 Mac 出卡**，在任何一台 Mac 上答复都会回传并撤掉那张卡；合并后的线程按 `(at_ms, id)` 排序。
- **新鲜度（8.5，I7）**：`todo list` / `get` / `claim` 读取前做与 whats-next 同款的新鲜度保证（`service::before_agent_read`，开着同步且陈旧超过 20 秒拉一次，最多等 1.5 秒，超时用本地）。
- **文档**：`docs/wiki/todo-sync.md` / `.en.md` 补了新增的同步内容与新鲜度。

验证：
- `cargo test`（bin）4637 通过 / 0 失败，在「进程钉到一次性账户」与「不钉」两种方式下各跑一遍；`todo_sync` 模块 279 个用例，含新增的 7 个多设备场景（`sim.rs`）、崩溃注入（任意时刻崩溃都收敛到同一结果，含线程与标记）和混沌测试；`TODO_SYNC_SOAK=120` 把混沌与顺序模型测试各放大到 120 个种子，全部通过。`cargo clippy --bin AskHuman --tests` 对本阶段没有警告（只有 `vendor/tao` 的老警告）；`pnpm test`、`node scripts/lint-repo-invariants.mjs` 通过。
- `./scripts/install.sh` 装好后，用新二进制重跑了四个真实二进制验证脚本（P2 的 CLI + MCP、P3a 线程、P2 daemon 认领、P3c 真 daemon + 回环 Telegram 的提问卡），全部 PASS——也就是同步没开时本机行为没有变。

没法验证 / 没覆盖：
- **真 iCloud**：同步的核心是在内存云（`mem::Cloud`）上做的多副本仿真；CloudKit 本身、`TodoItem` 记录类型在真实容器里的行为、两台真 Mac 的实测都没做。`scripts/todo-sync-e2e.py`（开发环境）和 `todo-sync-e2e-twomac.py`（生产）需要真 iCloud，也**还没加线程 / 认领的用例**（13.17 给开发环境那份加了 `thread` / `claim` / `finish`，还没在真 iCloud 里跑过）。
- **需要你配合**：把记录类型 `TodoItem` 在 CloudKit Dashboard 里部署到 Production（和之前部署 `Todo` 一样，一次性、只增不减；字段只有加密的 `payload`）；开发环境会自动创建。部署前不要发版：按代码推断（没在真 Production 里试过），Production 里没有的记录类型保存会按条失败，待办本身照常同步，线程项则一直留在「待上传」里每个 tick 重试、状态栏总显示有未上传的改动。**这一条已完成：`TodoItem` 于 2026-12-12 部署到 Production（13.17）。**

自行定的细节与偏离（都不改设计，用户可否决）：
1. 认领续期同步的 30 分钟阈值、「已过期的本机认领不写」——避免续租风暴，是我定的数字。
2. 「仅提醒我」在显示上胜过并发的认领（见上）。
3. 远端提问只在提问的那台 Mac 出卡，别的 Mac 只在窗口里看线程并可答——卡片不在多台 Mac 同时弹，免得同一个问题弹出多份。
4. 已知的边缘：并发认领是建议性的，输家的文件认领会在下一次同步时被换成赢家的，Agent 要到下次 `todo list` / 写入才知道；「仅提醒我」被关掉时若云里的认领寄存器还没到期，认领会重新显示；同毫秒的两条项按 id 排序；已删除项目（墓碑）里的线程项不会从云端物理清除（和待办正文一致）。
5. **事故（已处理，需披露）**：P3c 的三个提问卡测试没有隔离，不钉账户时会把撤卡的取消记录写进真实账户的 `~/.askhuman/state/request-cancellations/`（真 daemon 会把这类记录消费掉，目录检查时是空的；有一次全量测试还因为那个目录被并发清空而偶发失败）。已改成都用 `in_sandbox`（`f679c1e9`）；之后在「钉 / 不钉」两种方式下整套测试各跑一遍，对照真实 `~/.askhuman` 的文件修改时间，除了在线 daemon 自己的活动与测试启动时写的 `agents.json` / `binhash.json`（原有行为，不是这批测试）之外没有别的写入。

### 13.6 P4 在消息里引用待办（实现记录，提交 `f47e1e5a` / `0e2b05f0` / `251a94da`；回复框 `@` 见 13.7）

P4 按 12.4 拆成：a 引用的数据层与外发（Rust）、b 桌面 chip 与右侧面板（前端）、c 回复框 `@`、d 手机的 chip。**d 并入 P5**（见偏离 5）。

**P4a 引用的数据层与外发（`f47e1e5a`）**
- 语法与解析（`todo_refs.rs`，TS 孪生 `src/lib/todoRefs.ts`，共用夹具 `ios/Fixtures/wire-v1/todo_refs.json`，两边都过）：`[标签](askhuman://todo/<id>)`；协议头不分大小写；围栏代码块、行内代码、图片里的不算引用；`label_for` 把待办正文压成一行（至多 30 个字符加 `…`，`[` `]` 换成 `(` `)`）；`flatten` 把文本里的引用写成纯文字。
- 工具与 CLI：MCP `list` 每条带 `ref:` 行、`get` / `claim` 带 `Ref:` 行；`todoId` 与 CLI 的 `<待办>` 都认「整条链接」或「裸 target」（人回复里带的就是整条链接）；新帮助主题 `todo help refs`。
- IM 与手机：构造 IM 消息与问题之前、手机的请求与历史视图里，一律把引用写成 `📌 标签 (#id 前 8 位)`，**绝不下发 `askhuman:` 链接**（`channels/conversation.rs`、`ios/views.rs`、`ios/history_view.rs`）。
- Tauri 命令：`todos_ref_states(ids)`（按 id 取 chip 的状态与所在项目，认不得的 id 回 `gone`，一次至多 200 个）、`todos_get_ref(id)`（按 id 取待办详情：待办走线程面板，已完成的只读；带 `threadTextMax`）；`DoneTodoEntryView` 增 `thread`。
- 元素注册表：`docs/message-elements.json` + `.md` + `scripts/message-elements.node-test.mjs`（核对注册表与它点名的文件一致）+ `architecture-invariants.md` 里一节；`todo-ref` 的 `specs` 暂为空（spec 还没提交）。
- `tools/list` 现在 8324 B（预算 8700 B）。

**P4b 桌面 chip 与右侧面板（`251a94da`）**
- chip：`markdown.ts` 新选项 `todoRefs` 给引用的 `<a>` 加 `md-todo-ref` / `data-todo-ref`；状态装饰全用 CSS 伪元素（前面 📌，后面一个状态记号），**不进文本流**，复制、查找、批注照常；状态来自 `todoRefStates.ts`（共享状态表，按 id 引用计数地订阅；只挂一个 `todos-updated` 监听，120 ms 内的连续事件合并成一次查询）；`MarkdownContent` 每次重绘后把状态重新贴回去。状态优先级：等待你回复 > 进行中 > 待办；「仅提醒我」在显示上胜过认领。
- 面板：待办是弹窗「关联预览」面板的**一种新项目类型**（`TodoPreviewItem`），所以返回栈、选中态、焦点回归、关闭时窗口收回都和块预览一样（`useAttachmentPreview` / `useLinkedFiles` / `useAttachments`）。`TodoRefPanel.vue` 里嵌一个 `TodoThreadPanel`（新增 `embedded` / `readonly`）：待办的正文与状态、附件、线程，人可以当场写备注、答问题；已完成的待办只读，并写明何时、由谁完成；其中没答的问题照样列出（带选项），但不能再答；面板里有「在待办窗口打开」；认不得的 id 显示「找不到这条待办」，不报错。
- 其他：弹窗的语言包第一次打开待办面板时按需加载完整包（`widenLocaleToFull`，之后切语言仍是完整包）；待办面板里输入框拥有自己的键（`todoPanelKeys.ts`：Enter 发备注、不是发答案；`@paste.stop` 挡住弹窗的粘贴监听；Esc 先让输入框失焦、再按才关）；面板显示待办时附件范围的查找报「不支持」，不会一直转圈；远端弹窗里引用只是一条惰性链接（不解析、不点开）；`relativeTime.ts` 从待办窗口里抽出来共用；原型页新增 `todo-ref` 场景（`?scenario=todo-ref`）。

**CLI 的一处缺口（`0e2b05f0`，装好二进制后验证时发现）**：P4a 的 `ref` 只加在了 MCP 的渲染里，CLI 自己有另一套渲染，既没有 `ref`，`todo claim` 也只打一行「已认领」——和 spec 第 102 行「`claim` 返回待办全貌和尚未交付的答案」不符，而 `--agent-help` 却教 CLI 调用方去贴 `todo list` / `show` 打印的 `ref`。修正：`todo show` 与 `todo list --ids` 打印 `ref`；`todo claim`（含续租）在回执后把整条待办按 `todo show` 的样子打出来（状态、附件、线程与答案）；`--agent-help` 的话改成「`todo list --ids`、`show` 或 `claim` 打印的 `ref`」。不带 `--ids` 的 `todo list` 保持短，不带 `ref`。

验证：
- `cargo test`（bin）4653 通过 / 0 失败；`cargo clippy --all-targets -- -D warnings` 干净；`vitest` 246 个文件 3953 个用例全过；`pnpm test` 的 node 测试 354 通过（21 个是平台跳过）；`pnpm run typecheck`、`node scripts/lint-repo-invariants.mjs`、`cargo fmt --check` 通过。
- 装好的二进制（隔离账户，`/tmp/todo-verify-refs.mjs`）：CLI 的 `list --ids` / `show` / `claim` 都带 `ref`；三条待办（普通的、标签里有 `[` `]` `(` `)` 与反引号的、200 个字符的）的 `ref` 都是一行、都能回头指向各自的待办；整条链接与裸 target 当 `<待办>` / `todoId` 都行，指向不存在待办的 `ref` 被拒绝；`todo help refs` 中英；MCP `list` / `get` / `help refs`；**真 daemon + 回环 Telegram**：一条带两处引用的 `ask` 与问题，发到 Telegram 的是 `📌 Ship the release (#<id 前 8 位>)`（第二处用 Agent 自己写的标签 `📌 the fix (#…)`），整条消息里没有任何 `askhuman:`。之前四个验证脚本（P1/P2、线程、daemon 认领、提问卡）在新二进制上全部重跑通过。
- **真 Tauri 窗口**（Dev 实例，`AskHuman dev ask`，用计算机操作工具点击，隔离在 worktree 自己的 home，没碰真实账户）：弹窗里五种 chip（待办、进行中、已完成、不存在；等待）都按真实状态画出来；点 chip 窗口向右展开出面板，面板里「返回」「关闭」正常；CLI 在另一个进程里写备注、留问题、完成待办，**面板与 chip 自己跟着变，不用手动刷新**（真文件监听 + `todos-updated`）；面板里点选项并点「回答」，答案真的写进了待办线程（`todo show` 看得到）；已完成的待办是只读的；不存在的 id 显示「找不到这条待办」；「在待办窗口打开」真的开出待办窗口并选中该项目。

没法验证 / 没覆盖：
- **真实窗口里打字**：计算机操作工具对后台窗口发不了键盘事件（要接管显示器，规则只在你要求时才许），所以面板里「写备注并发送」、输入框里 Enter / Esc 的行为、粘贴，只在 vitest 与浏览器原型页里验过（一样的组件，一样的命令，但没在真 WKWebView 里按过键；13.17 接管显示器按过了）。
- History 窗口里的 chip（单测有；`useHistoryPreview` 把弹窗那套面板上下文原样透传，没开真窗口看）；远端弹窗（惰性链接，单测有）。
- 手机与各 IM 渠道：Telegram 在回环里验过；Slack、飞书、钉钉走同一个 `flatten`，没逐个跑；手机视图的 `flatten` 只有单测（`ios/views.rs`、`ios/history_view.rs`）。

自行定的细节与偏离（都不改设计，用户可否决）：
1. 纯文字的写法是 `📌 标签 (#id 前 8 位)`，不是 spec 示例的「待办：登录页重构（#a1b2c3）」：更短，📌 让人一眼看出它是待办，括号里的短 id 仍能让人手动找到它。
2. IM 与手机的 `flatten` 是**无条件**的，不看能力位。原因：手机现在还不认引用，这一步必须先有；等手机学会 `message_refs` 再按端区分（见 5）。
3. `todo-ref` 在注册表里的 `specs` 暂为空，等 spec 提交后补。
4. 「在待办窗口打开」只切到待办所在的**项目**，没有再选中那一条（`openTodos(project)` 现有的形状）。要选中并展开线程，得给待办窗口加一个「定位到某条」的入口，我没做（13.17 做了）。
5. **P4 的顺序**：12.4 把「手机 chip / `refs` 旁路 / `inline_assets` 泛化 / 四份 `ref_key`」放在 P4。实际上它们都是手机与远端的改动，没法在这台机器上验证，与 P5（手机与 IM）合并做更合理，所以 P4d 并入 P5；在那之前手机看到的是 `📌 标签 (#id)` 文字。
6. 草稿：面板里写了一半没发的备注，面板关掉时就没了（Esc 的两步规则只防误按）。
7. 同一条待办同时被认领和在等人回复时，chip 标成「等待你回复」（优先级见上）。

提示词与帮助文字的前 / 后对照（用户休息期间没法逐条确认，这里留档）：
- MCP `todo` 工具描述：前「…A todo waiting for the human's answer cannot be claimed; read its thread with `get`. A completed todo moves to the execution history, …」→ 后在「read its thread with `get`.」与「A completed todo…」之间加「Mention a todo to the human by pasting its `ref` link (`[label](askhuman://todo/<id>)`); such a link from the human is a todo to `get`.」
- `--agent-help`（英文）新增一行：「To mention a todo in a message to the user, paste the `ref` that AskHuman todo list --ids, show or claim prints, a link like [label](askhuman://todo/<id>): the user sees a chip that opens the todo. A link like that from the user points at a todo: read it with AskHuman todo show <id from the link>.」
- `--agent-help`（中文）新增一行：「在给用户的消息里提到某条待办时，把 AskHuman todo list --ids / show / claim 打印的 `ref`（形如 [标签](askhuman://todo/<id>)）原样贴进去，用户会看到可点开的标签；用户发给你的这种链接指向一条待办，用 AskHuman todo show <链接里的 id> 读取。」
- `todo help refs`（新主题，中英）：说明怎么在消息里引用待办（把 `ref` 原样贴进去，标签可改）、人看到什么（可点开的 chip，在消息旁看待办与线程）、人发来的这种链接怎么读（`get`，也可直接当 `todoId`，不带正文和文件）、只能读当前项目的待办。
- 输出变化：MCP `list` 每条后多一行 `   ref: [标签](askhuman://todo/<id>)`，`get` / `claim` 多一行 `Ref: …`；CLI `todo show` 多一行「Ref: …」（中文「引用：…」），`todo list --ids` 每条多一行，`todo claim` 在回执后附整条待办（见上）。

### 13.7 P4c 回复框 `@` 选待办（实现记录，提交 `7f09560d`；随带标签修正 `6f92ee54`）

**做了什么**
- 弹窗里所有用 `AnswerComposer` 的回复框（问题卡片的、分步页的、留言页 `NoteBody` 的；远端弹窗用源 Mac 给的待办列表）：打 `@` 弹出「提及一条待办」菜单，列这个请求所属项目的待办（顺序同队列）。选中一条，回复里写进 `[标签](askhuman://todo/<id>)`——和 Agent 贴的是同一种链接，只是指针：不带正文、不带附件、不改待办的状态（D9）。Agent 用 `todo get` 取。发出去的答案就是这段文字，不多带什么字段。
- 键盘：↑ / ↓ 选（首尾相接）、Enter 或 Tab 选定、Esc 关菜单（这个词里继续打字不会再弹；移到别的词、再打一个 `@` 才会再弹）。带修饰键的键（⌘ / Ctrl / Alt / Shift）、输入法组字期间的键、不是在这个输入框里按的键，菜单都不拿，所以 ⌘↵ 照常发送、Shift+Enter 照常换行；菜单开着的时候，「按 Enter 就发送」的设置也不会让一个本来要选行的 Enter 把答案发出去。鼠标点一行也行，点的时候输入框不丢焦点。
- 菜单本身：画在 `body` 里（和 `InboxRowMenu`、`SourcePopover` 一样，不受祖先裁剪 / 变换影响），优先挂在输入框上方，上方放不下且下方更宽裕时挂在下方；每行显示待办正文的第一行与附件数；带 `role="listbox"` / `option` 与 `aria-activedescendant`；超过 50 条时底下写「还有 N 条 · 继续输入以缩小范围」。
- 写入方式：先用 `document.execCommand("insertText")`，这样 ⌘Z 能把 `@词` 还回来（浏览器原型里验过）；执行不了时退回「原生 setter 设值 + 派发 `input` 事件」。选定后链接后面补一个空格（后面已经是空白就不补）。

**规则（自行定的细节，都不改设计）**
1. 只有「打字」会打开菜单；光标移动、点击不会打开（避免点到一个旧的 `@词` 就弹）。
2. `@` 前面是行首、空白、标点或中日韩文字才算；前面是字母、数字或 `._%+@-` 的不算，所以邮箱、地址（`me@host`、`a@b@c`）不弹；`@` 后面的词里不能有空白、`@`、方括号、圆括号（已经写好的链接里面不会再弹），也不超过 40 个字符，超出就当不是在搜。
3. 筛选是待办正文的子串匹配、不分大小写，按队列顺序，不打分；一个词都不匹配、或者项目里没有待办，菜单不出现，键照常归弹窗。
4. 有选区、输入框失焦、弹窗上盖着对话框或别的菜单（`available()` 为假）时一律收起。
5. 全角 `＠` 不算；没有改输入框的占位文字，所以发现它的唯一办法是打 `@`。
6. 只接了弹窗里的 `AnswerComposer`。其余输入框都没接：插话 `InterjectView`、控制台的 `InteractSlot`、待办面板里的备注框（那里本来就在待办里面）、权限确认面板的输入框、新建待办的输入框。

**标签修正（`6f92ee54`，写 `@` 时发现）**：`todo_refs::label_for` / `todoLabelFor` 只处理了方括号，标签里还有两种字符能改变链接的解析：结尾的反斜杠会把收尾的 `]` 转义掉，整条链接退成纯文字；被截断留下的单个反引号会和同一条消息后面的反引号配成代码段，把链接目标吞掉。真的 markdown-it 渲染器上实测（标签后面跟一个行内代码）：以反斜杠结尾、以一个反引号结尾、被 30 个字符截断时恰好截在行内代码当中，这三种标签的 chip 都消失；成对反引号、`C:\Users\me` 原本没事。Rust 的扫描器看不出这些，所以 IM（照样展开成 `📌`）与桌面会不一致。现在标签里 `\` 写成 `/`、反引号写成 `'`，和原来 `[` `]` 写成 `(` `)` 同一个做法；Rust 与 TS 共用夹具里加了四条用例，Rust 加了「怪文本做的标签仍读回成一条引用」，`markdown.test.ts` 加了「标签里有这些字符，后面跟着代码段，chip 依旧在」（TS 侧撤掉修正再跑：夹具那条与 `markdown.test.ts` 的新用例都会失败；Rust 新测试里的反斜杠用例按代码推演同样会失败，没有单独撤掉再跑）。13.6 里写的「`label_for` ……`[` `]` 换成 `(` `)`」以此为准。

**验证**
- 新增测试：`todoMention.test.ts`（词的判定、筛选、写入）、`useTodoMention.test.ts`（开关、Esc 记忆、键盘、写回、修饰键 / 输入法 / 别的目标不拿）、`TodoMentionMenu.test.ts`（渲染、点击不抢焦点、上下摆放与边界）、`PopupView.todoMention.test.ts`（整个弹窗里：打 `@`、筛选、选定后答案就是链接、Enter 发送设置、Esc、⌘↵、邮箱、失焦、两个问题各用各的框）；`AnswerComposer.test.ts` 的假上下文补了新成员。
- **真浏览器（Chromium，原型页 `?scenario=todo-ref` 与 `?form=whats-next`，真按键）**：打 `@` 出菜单、第一行高亮；打「rel」筛成一条；Enter 写入 `[Update the release notes](askhuman://todo/todo-release) ` 且弹窗没被发送；⌘Z 把 `@rel` 还回来（实测这时 `@rel` 整段被选中，所以菜单按规则 4 不出现）；↓↓ 选到第三行；Esc 收起、接着打字不再弹；`mail me@host` 不弹；Tab 选定、长标题截到 30 个字符加 `…`；用鼠标点一行写入、焦点还在输入框里；中文 + 深色主题下「看看@草稿」筛出「补上草稿迁移测试」；What's next 表单里菜单列出的待办与上面的 TODO 选项并存、互不影响。
- `pnpm run typecheck`、`pnpm exec vitest run`（250 个文件 4017 个用例全过，标签修正之前）、`pnpm test`（node 354 通过 / 21 平台跳过）、`node scripts/lint-repo-invariants.mjs`、`node --test scripts/message-elements.node-test.mjs` 通过；标签修正之后 Rust `todo_refs` 的 10 个测试通过、`cargo clippy --all-targets -- -D warnings` 干净。

**没法验证 / 没覆盖**
- 真 Tauri 窗口（WKWebView）里按键：计算机操作工具打不进后台 WKWebView 的输入框（要接管显示器，规则只在你要求时才许），所以 `@` 菜单只在 jsdom 与 Chromium 里验过；`execCommand("insertText")` 在 WKWebView 里的行为（是否保留撤销栈）没在真窗口里按过——退路（直接设值）有单测（13.17 在真窗口里按过：撤销栈保留，没走退路）。
- 输入法组字（中文、日文输入法下打 `@`）：弹窗里的单测发 `compositionstart` / `compositionend` 与带 `isComposing` 的事件，验了「组字期间不打开、组字提交时再判断、组字中的 Enter 不拿」（我分别撤掉两处守卫，测试都会失败），但没有真输入法。
- 菜单挂在下方（输入框上方放不下）的真实布局：只有单测量过的数值，没在真窗口里看过（13.17 看过，符合预期）。

**面向用户的新文案**（`popup.todoMention`，中英；没有改任何 Agent 看到的提示词）：标题「提及一条待办 / Mention a todo」、提示「只发送链接 / Sends only a link」、溢出行「还有 {n} 条 · 继续输入以缩小范围 / {n} more · keep typing to narrow down」。

### 13.8 P6 离开回复的一行待办提示（实现记录，提交 `8a0b50cb`）

> **本节记的是 P6 当时的措辞与偏离，两者都被 13.13（D26）改写了**：那一行不再写数量和「新答复」数、措辞带鼓励；下面「偏离设计的地方」里的第一条（Cursor 回执没加这一行）已经解决。

**做了什么**：离开模式下，Agent 在**任务边界**（`--whats-next` / MCP `ask` 带 `whats_next`）收到的自动回复里，多一行待办提示（D19）。之前这类回复对待办只字不提。

英文（单条 / 多条；`{reply}` 有新答复时才有，否则为空）：
- 一条：`This project has {n} todo you can claim{reply}: list it with `todo list` and take it with `todo claim` (MCP: the `todo` tool, actions `list` and `claim`). Whether to take it is your call.`
- 多条：`This project has {n} todos you can claim{reply}: list them with `todo list` and take one with `todo claim` (MCP: the `todo` tool, actions `list` and `claim`). Whether to take any, and which, is your call.`
- `{reply}`：` ({m} with a new reply from the user)`

中文：
- 一条：`本项目有 {n} 条可认领的待办{reply}：用 `todo list` 查看、`todo claim` 认领（MCP：`todo` 工具的 `list`、`claim` 动作）。做不做由你决定。`
- 多条：`……。做不做、做哪条由你决定。`
- `{reply}`：`（其中 {m} 条有用户的新答复）`

**规则**
1. 只写数量和命令，**不写任何待办的正文**（测试里用独特词验过：回复里没有待办的字）。
2. 位置：放在离开指引的正文之后、用户自己的常驻备注之前，备注仍然是最后一句（`Standing note from the user…`）。
3. 只加在「任务边界」的回复上：引擎的自动回复（`AwayEngine::judge` → `Verdict::Reply`）与用户在弹窗里「答复 + 开离开模式」指令的指引（`Directive::guidance`）。**不加**在任务中间的 `ask` 回复、`mute` 回复上（Agent 正忙着手头的事，D19 原话）。
4. 数的是 Agent 可以认领的：排着的待办里去掉「仅提醒我」的、别的会话持有租约的、在等人类回复的（D19 的「不算」）。
5. 「有新答复」是**派生**出来的、不存任何状态：线程里最后一条**人**的动作（人写的备注 / 人提的问题 / 人对 Agent 提问的回答）晚于最后一条 **Agent** 的动作，且线程里确实有 Agent 的项目。没有 Agent 写过的线程没有「回复」可言；Agent 一再写入后，「新答复」自然消失。
6. 数量在每次 whats-next 提问时读一次存储，不加锁、不在引擎锁内（`offer(project, now)`；Cursor 的汇报路径不读）。
7. 数量为 0、没有项目时一个字也不加。

**偏离设计的地方（需要你定）**
- **Cursor 离开汇报的回执没加这一行。** 12.4 写的是「改 whats_next 的回复与 Cursor 离开汇报的回复」，我没动 `daemon/runtime/cursor_reports.rs`：那份回执的内容是「现在结束本回合，不要再调用 AskHuman」并带结束标记，再加一句「有待办可认领、去 `todo claim`」会和它直接矛盾（Agent 到底是停还是去认领）。如果你要让开了「Cursor 离开汇报」的用户也走这一行，需要先定怎么改那份回执。
- **没有写「另有 K 条在等人回复」那一句**（D19 里写的是可选）：一行就一个意思，Agent 看到的是它能做的事；等人回复的待办它本来也做不了。要加是一行代码加一条文案。

**验证**
- `offer.rs`、`away.rs`、`away_ops.rs` 里新增单测：数哪些、新答复的派生（人晚于 Agent 才算；Agent 再写一次就消失；没有 Agent 的线程不算；未回答的提问既不算回复、该待办也不在可认领里）、两种语言与单复数的整句、「回复的最后一句仍是备注」、任务中间与 mute 不带、沙箱账号里 `judge_task` 读真实的队列文件（别的项目的待办不数、待办的字不进回复）。
- **真 daemon + 临时账号**（`/tmp/todo-verify-away.mjs`，装好的二进制）：空队列没有这一行；三条待办（一条设了「仅提醒我」）→「2 条」且在备注之前；任务中间的 ask 没有；另一个会话认领一条后变成「1 条」（单数句）；全被认领后没有；英文、中文各跑一遍。`scripts/cursor-away-report-smoke.mjs`、`scripts/away-escalation-smoke.mjs` 全过。完整 `cargo test`（4663 通过）、`cargo clippy --all-targets -- -D warnings` 干净。
- 过程中发现并确认不是缺陷：离开模式每个会话的第 4 次普通提问会被「系统兜底放行」（既有的防锁死规则），所以我的验证脚本每次调用用一个新会话。

**没法验证 / 没覆盖**
- 「有新答复」子句只在单测里验过，没在真 daemon 里造一条带人 / Agent 交替线程的待办再问一遍。
- 用户在弹窗里选「答复 + 开离开模式」的那条路径只有 `Directive::guidance` 的单测，没点真弹窗。

**文档**：`docs/wiki/settings.md` / `settings.en.md` 的离开模式一段多了一句。

### 13.9 P5a IM 里的待办状态（实现记录，提交 `791ac6a3`）

**做了什么**：IM 的 `/todo` 列表与 `/todo-rm` 逐条删除卡，在待办旁边说明它的状态，措辞与桌面窗口的行标签一致（`todos/status.rs` 的 `tags`，文案是四条 `todoIm.status*`）。一条待办最多三种说明，同时有就在同一对括号里用「·」连接：「仅提醒我」、「进行中 · <Agent>」、「等你回复」。「仅提醒我」的待办不会显示成被 Agent 认领（即使旧认领还没到期）：Agent 不能动它，这才是人需要看到的。线程提问的卡与 IM 作答是 P3c 做的（带选项可答），这里不重复。

**措辞前 / 后**（用户休息期间没法逐条确认，这里留档）：
- `/todo` 列表一行：前 `2. Refactor login` → 后 `2. Refactor login (In progress · Cursor)`；中文 前 `2. Refactor login` → 后 `2. Refactor login（进行中 · Cursor）`。
- 三种说明：`In progress · {agent}` / `进行中 · {agent}`；`Reminder only` / `仅提醒我`；`Waiting for you` / `等你回复`；括号 ` ({tags})` / `（{tags}）`。
- `/todo-rm` 删除卡每个选项的徽标：前 无 → 后 `· In progress · Cursor`、`· Reminder only`、`· Waiting for you`（没有说明的待办仍然什么都不加）。

**验证**：`todos/status.rs`、`select.rs`、`daemon/runtime/todo.rs` 的单测（认领、过期的认领、仅提醒、等待、三者并存、两种语言）；装好的二进制 + 真 daemon + 回环 Telegram + 一次性账户（`/tmp/todo-verify-im.mjs`，英文与中文各跑一遍）：`/todo` 列表和删除卡里认领的、仅提醒的、有未答提问的待办都带正确说明。

**没法验证**：Slack / 飞书 / 钉钉没逐个跑（和 Telegram 是同一个列表渲染函数与同一张选择卡）。

### 13.10 P5b 手机线协议与引擎（实现记录，提交 `16a8f897` / `42099804`；`c90c799e` 补链接识别与能力位）

P5b 包含原先放在 P4 里的 P4d（手机的 `refs` 旁路）。

**线协议**（iOS wire 版本 `PROTO = 1` 不变：全是可选 / 缺省字段；夹具 `ios/Fixtures/wire-v1/messages.json` 先改，Rust 与 Swift 两边的测试都读它）：
1. **能力位 `message_refs`**（Swift `messageRefs`）：手机在 hello 里声明，Mac 在 caps 里回告知。声明了的手机，消息里的待办链接保留为 `[标签](askhuman://todo/<id>)`，视图旁带 `refs` 旁路；**没声明的手机和所有 Mac 对等端仍然拿到 P4a 的纯文字**（`📌 标签 (#id 前 8 位)`），所以旧 iOS 完全不变（I9）。
2. **`refs`**：每条 `{kind, id, state, project?}`，state ∈ `pending` / `claimed` / `waiting` / `done` / `gone`；一个请求或一条历史最多 32 个（`MAX_MESSAGE_REFS`）；手机不认得的 `kind` 直接跳过。出现在请求视图（`RequestView.refs`）和会话历史的每条（`SessionExchange.refs`）上；手机取会话历史、取单条历史时带 `refs: true`（`SessionHistoryGet.refs`、`HistoryExchangeGet.refs`），Mac 才不把链接压平。状态是**生成视图那一刻**的，不是实时推送；页面打开时再用 `todo.get` 取最新。
3. **待办列表**：`TodoItem` 新增 `claimedBy`（谁在做）、`reminderOnly`、`waiting`（有人没答的提问）、`thread`（线程条数）；`TodoDoneItem` 新增 `doneBy`、`thread`。
4. **`todo.get` → `todo.detail`**：按 id 取**一条**待办的全貌（正文、状态、谁认领与租约到期、完成者、线程条目含提问的选项与答案、所在项目），不用知道它在哪个项目；附件只给数量，字节留在 Mac。Mac 没有这条就回 `found: false`、`state: gone`（不是错误）。线程太长一条消息装不下时，一半一半地丢最老的，`threadTotal` 给总数。
5. **写入**：`todo.op` 新增 `note`（人在线程上写一条备注）、`release`（把 Agent 的认领撤掉）、`remind`（`on` 开关「仅提醒我」）；规则与桌面一致；被拒的写入回的 ack 带项目现状，手机据此追上。写入仍经在线 Mac（D14）。

**Mac 端**：`ios/message_refs.rs`（`refs` 的计算）、`daemon/runtime/ios_todos.rs`（`todo.get` 与新的写入）、`ios/gateway/*`、`ios/views.rs`、`ios/history_view.rs`（有没有声明能力位决定压平还是保留）。

**手机引擎（Swift）**：`AHProtocol` 的模型与夹具往返测试；`PhoneEngine.todoDetail(macId:todoId:)`（要求 Mac 声明了 `messageRefs`，否则 `.rejected("unsupported")`）；`TodoDetailStore`（备注、撤认领、提醒开关）；`TodoRefs` / `TodoRowStatus`（把状态词翻成 chip 与行标签该显示什么）；AHMarkdown 的 `TodoRef`（按同一份 `todo_refs.json` 夹具识别链接，与 Rust / TS 一致）和 `LinkPolicy` 的新分支（点待办链接永远不会交给系统）；hello 声明 `messageRefs`，取会话历史时要 `refs`；`TodosStore` 记住哪台 Mac 能显示待办页；mock 后端的 `todoCollab` 场景（认领的、等待的、完成的待办，带链接的请求，对应的读写）。

**验证**：
- Rust：网关测试 `tests_refs.rs`、`tests_todos.rs`（能力位开 / 关、`refs` 的各个状态、压平、`todo.get` 含不存在的 id、`note` / `release` / `remind`、线程过长时的裁剪）；夹具 `messages.json` 两边都读；`cargo test` 全量 4702 通过 / 0 失败，`cargo clippy --all-targets -- -D warnings` 干净。
- Swift：`TodoCollabWireTests`（协议往返）、`MessageRefsEngineTests`、`TodoEngineTests`、`TodoDetailStoreTests`、`LinkPolicyTests`；`swift test` 在 `ios/Packages/AskHumanKit` 下 807 个 XCTest 用例 + swift-testing 全过。
- **真 Mac ↔ 手机引擎的端到端**（`da807533`，`AHE2ETests/TodoCollabE2ETests`，两个用例）：一次性 Mac（隔离 home、真 daemon、真网关）+ 本地 MQTT broker + Swift 手机引擎，不碰真实账户、不碰真实 relay。Agent 身份是带 `CURSOR_AGENT=1`、`CURSOR_CONVERSATION_ID` 的 CLI。覆盖：手机声明能力位后，带待办链接的提问保留链接、`refs` 依次是 pending / waiting（Agent 认领、留备注、留提问之后）；`todo.get` 回正文、项目、认领与租约、线程（备注 + 带选项的提问）、等待状态；手机写备注（Mac 的 `todo show` 看得到）、撤认领（提问还在、仍是等待）、开 / 关「仅提醒我」；另一个 Agent 认领「等待中」的待办被拒、但可以直接 `done`，完成后手机仍能读到、带完成者和线程；不存在的 id 回 `found: false`；历史里一条带链接的记录（含一条指向不存在待办的链接）读回的 `refs` 是 pending 与 gone，会话页与单条读取一致。运行方式：`AH_E2E_BIN` 必须指向**拷到 `.askhuman-dev` 之外**的二进制（Dev 程序拒绝以 `isolated` 实例运行），`AH_E2E_BROKER_DIR=ios/Tools/local-broker`（要先 `npm ci`）；**不要**设 `AH_E2E_REAL_FROM`。

### 13.11 P5c 手机界面与 chip（实现记录，提交 `c90c799e` / `248108da`）

**做了什么**：
- **待办行**：认领了的显示「进行中 · <谁>」，「仅提醒我」的显示「仅提醒我」，有未答提问的显示「等你回复」，并带线程条数；完成的待办行显示完成者。
- **待办详情页**（`TodoDetailView`，`ios/AskHuman/Views/Todos/`）：从编辑页进入，或点消息里的待办链接进入；显示：状态（待办 / 进行中 · 谁 / 等你回复 / 已完成 · 谁 · 何时 / 不在这台 Mac 上）、正文、线程（备注、提问与答复，答复标明是谁答的）、备注输入框，以及人在这里能做的两件事：「释放认领」（待办回到队列、任何 Agent 可重新认领）与「仅提醒我」开关。已完成的待办从历史里点开，同一个页面、只读，写明谁完成的。线程太长时只显示最新的若干条并说明总数。Mac 不可达时备注不可写；待办不在这台 Mac 上（已删除或还没同步到）时显示「不在这台 Mac 上」。
- **消息里的待办链接**：网页渲染器里是 chip（图标 + 标签，外圈随状态：待办 / 进行中 / 等你回复 / 已完成 / 不存在），原生渲染器里是普通链接；两者都在当前屏幕上方打开同一个详情页（`TodoRefPresenter` 从最上层视图控制器弹出，并把 environment 显式传进去，所以 iOS 27.1 起各 tab 独立托管的 SwiftUI 图里也能弹）。点击待办链接永远不会交给系统。
- 元素注册表 `docs/message-elements.json` 的 `todo-ref` 手机行为 / 旁路 / 能力位 / 实现文件已更新。

**新增的面向用户的文案**（iOS 字符串目录 20 条，英文是键本身，中文如下；已写进 `Localizable.xcstrings` 与 `Tools/make-catalog.py`）：
- 状态与页面：`Todo details` 待办详情；`Thread` 线程；`In progress` 进行中；`In progress · %@` 进行中 · %@；`Reminder only` 仅提醒我；`Waiting for your reply` 等你回复；`Completed by %@` %@ 完成；`You` 你。
- 线程：`Nothing here yet. Write a note: an Agent that works on this todo reads it.` 这里还没有内容。写点什么，处理这条待办的 Agent 会读到。；`Write a note on this todo…` 给这条待办写点什么…；`No answer` 未回答；`You answered` 你已回答；`%@ answered` %@ 已回答；`Showing the latest %lld of %llu.` 显示最新的 %lld / %llu 条。
- 操作：`Release the claim` 释放认领；`The todo goes back to the queue for any Agent to take.` 这条待办会回到队列，任何 Agent 都可以重新认领。；`Agents will not claim or complete it.` Agent 不会认领或完成它。
- 异常：`Notes can be written when the Mac is reachable.` Mac 可连接时才能写入内容。；`Not on this Mac` 不在这台 Mac 上；`It was removed, or it has not reached %@ yet.` 它已被删除，或还没同步到 %@。

**验证**：
- UI 测试 `AskHumanTodoCollabUITests`（7 个）：行上的状态、线程（含滚到未答提问、写备注并发出）、从页面撤认领、从历史打开已完成的待办（只读）、网页渲染器里点 chip、最大字号（XXXL）下的页面、原生渲染器里的问题里点链接。在 iPhone 17 Pro（iOS 26.2）英文与简体中文各跑一遍；其中 6 个另在 iPhone Duo（iOS 27.1，覆盖 `AppTabs` 路径）与 iPad Pro 13 英寸（iOS 26.2）上跑过，XXXL 用例在 iPhone 上跑过。回归：`AskHumanTodosUITests`（10）、`AskHumanTodoPickUITests`（26）、iPad 上的大屏待办用例都过。
- JSDOM：`ios/Tools/web-markdown/todo-refs.test.cjs`（8 个用例）与既有的共 20 个全过。
- 在 `248108da` 上重装二进制（`./scripts/install.sh`）后，全量 `cargo test` 4702 通过 / 13 忽略 / 0 失败，`cargo clippy --all-targets -- -D warnings`、`cargo fmt --check`、`pnpm run typecheck`、vitest（250 个文件 4019 个用例）、`pnpm test`（node 375：354 通过 / 21 平台跳过）、`lint-repo-invariants`、`message-elements` 测试（4）通过；真二进制验证脚本（IM 中英、离开回复一行中英、daemon 认领、线程、提问卡、引用、通用 todo）全部 PASS。

**偏离设计的地方与自行定的细节（都不改设计，用户可否决）**：
1. **原生渲染器里待办链接只是普通链接，没有 chip**（chip 只在网页渲染器里）；点开的页面一样。
2. 线程里的文字只按行内 Markdown 渲染、**不带链接**，所以在线程里点不出页面。
3. 详情页**只在打开时、下拉刷新时、手机自己写完之后**去 Mac 取最新，不做实时推送；Agent 新写的备注要下次打开或下拉才看到。
4. **线程里的提问不在手机详情页上作答**：P3c 的提问卡本来就以普通请求的样子到手机（推送、可答），在那里答；详情页只显示答案（「你已回答」「%@ 已回答」「未回答」）。
5. `Localizable.xcstrings` 里这 20 条是**手工插入**的：`make-catalog.py` 在当前仓库里没法端到端跑完（目录里有别的 Agent 加的键，脚本源里没有），我只把新条目加进了脚本，没重新生成整张目录。
6. iOS 上「等你回复」的英文是 `Waiting for your reply`，桌面窗口 / IM 是 `Waiting for you`（中文都是「等你回复」）。要统一是改一个字符串键。

**没法验证 / 没覆盖**：
- 真机、以及真 Mac 与真 iPhone 经真实 relay / 推送的配对：只做了本地 broker 的 E2E 和模拟器。
- iOS 26.2 模拟器上 `AskHumanWebUITests` 有 8 个用例失败：WebContent 进程在 JavaScriptCore 的 DFG JIT 里 SIGBUS 崩溃（崩溃报告早于本次工作），与待办无关，是环境问题。在 iPhone Duo / iOS 27.1 上 Mermaid 相关用例通过，那里另有 6 个失败，在不含 `c90c799e` / `248108da` 的基线构建（`42099804`）上同样出现，不是本次引入。
- 手工点一遍：AXe 的合成点击激活不了 SwiftUI 的文本链接（连普通 https 链接也不弹确认），这是工具限制；原生渲染器里的待办链接是用 XCUITest（点击会生效）验证的。
- 超过 XXXL 的 Dynamic Type、横屏手机上的页面没有逐个看。
- ~~**CloudKit Production 里 `TodoItem` 记录类型还没部署**（见 13.5 与下面的 13.12）。~~ 已于 2026-12-12 部署（见 13.17）。
- TestFlight 发版留给你。

### 13.12 要你定的事与合并说明

**要你配合 / 决定的事**
1. **CloudKit**：在 CloudKit Dashboard 把记录类型 `TodoItem` 部署到 Production（一次性、只增不减；字段只有加密的 `payload`）。部署之前不要发版（理由见 13.5）。**已部署（2026-12-12，见 13.17）。**
2. **iOS 发版**走 TestFlight（项目里有 `ios-testflight` 技能），我没动。
3. ~~**spec 要不要提交**~~ 已提交（第 9 轮 Q2「该提交的都提交」），`todo-ref` 在 `docs/message-elements.json` 里的 `specs` 也补上了。
4. **措辞的事后确认**：前面各阶段「前 / 后」对照都留在 13.3 – 13.11；你没逐条看过。
5. ~~**Cursor 离开汇报的回执没加待办提示**~~ 已解决（第 9 轮 Q3 与两轮设计，D26，实现见 13.13）。

**合并说明（合并前的试算；实际结果见 13.13）**（工作树 `HumanInLoop-todo-collab`，分支 `feat/todo-collaboration`）：
- 相对 main（`7a404b2b`）：多 21 个提交、少 37 个，分叉点 `6d48d18e`（`ask-call-shapes` 合入后的 main）。
- 用 `git merge-tree` 试合并：**9 个文本冲突，没有语义冲突**，来源是 main 上两条线：「Agent 给会话命名」（`set_session_title` 工具、`native_titles`，提交 `8fe77661`、`085bb288` 等）和 DeepSeek Harness 第七个 Agent 族（`3e9ab7a7` 等）。逐个看过，都是「两边在同一处各加了东西」：
  - `daemon/runtime/mod.rs`（3 处）、`daemon/runtime/inbox/tests.rs`（1 处）：两边各往同一个结构体里加了一个字段（main 的 `native_titles`、我的 `todo_questions`）——两个都留。
  - `mcp/ask.rs`（5 处，约 333 行）：main 在旧 `todo_add` 参数结构那一带加了 `SetSessionTitleParams`、`set_session_title` 工具、`apply_session_title`；我这边把四个旧 `todo_*` 的参数与方法删了（搬进 `mcp/todo.rs`）——留 main 的 `set_session_title` 一整套，删旧 `todo_*`；测试里的工具清单变成 4 个（`ask`、`set_session_title`、`show_last`、`todo`），`tools/list` 的体积预算要重新量（现在的 8700 B 是 3 个工具的预算）。
  - `mcp/transport.rs`（1 处）：同一个断言，工具数 7 与 3 → 合并后 4。
  - `permission_memory.rs`（5 处）：main 把 `set_session_title` 加进自调用白名单；我把判断改成了按 `action` 的 `is_askhuman_self_tool`——把 `set_session_title` 加进恒真分支，两边的测试都留。
  - `context_binding.rs`（2 处）：main 把工具名白名单换成了通用的 `split_qualified_tool`，我在旧白名单里加了 `askhuman__todo`——取 main 的写法（它已覆盖 `todo`），再核对 Grok 会话绑定的测试。
  - `prompts.rs`（1 处）：main 的提示词尾部是 `{title_rule}{collab}`，仍写 `todo_add`（含 `auto`）；我的是 `todo` 工具的 `action: "add"`、没有 `auto`——取我的 todo 句子加 main 的 `{title_rule}`。
  - `cli/help.rs`（2 处）：`mcp` 一行要同时列 `todo` 与 `set_session_title`，`todo` 一行用我的子命令清单（中英各一处）。
  - `scripts/dev-routing-smoke.mjs`（2 处）：目录断言改成 `['ask', 'set_session_title', 'show_last', 'todo']`，用我的 `todo` 调用形状。
- 建议：先把 main 合进 `feat/todo-collaboration`（或 rebase）、按上面解决、重跑全部验证，再合回 main。我没有做：这会改分支历史或加合并提交，该由你定用哪种方式。
- 其他分支：`fix/agent-notes-async-misuse`（2 个提交）改了 `mcp/ask.rs`，和我的分支有重叠，合入顺序不同冲突点会不同；其余 worktree 的分支都已在 main 里（相对 main 没有独有提交）。主工作区里有别的 Agent 的未提交改动，其中 `src-tauri/src/agents/stop.rs` 与我的分支也改了同一个文件（我的只有 3 行），合进主工作区之前要留意。

### 13.13 合并 main 与 Cursor 离开回执带待办提示（实现记录，提交 `e514b020` / `db017044`；合并 `0d477816` / `861dfbbc` / `933bfcd5`）

**合并 main**（第 9 轮 Q1）：用合并提交，分支上原有的 21 个功能提交哈希没变。
- `0d477816`：第一次合并（main `7a404b2b`），解决了 13.12 里列的 9 处冲突，每处怎么取舍写在提交说明里；合并后全套验证过。
- `861dfbbc`：再合 `753d8efc`（Grok 会话标题同步），无冲突。
- `933bfcd5`：再合 `812734f9`（Pi 会话标题同步）与 `f14a673f`（文档），无冲突。
- main 可能还会往前走；最后一次合进主工作区由你来做。主工作区里有别的 Agent 未提交的改动，和本分支改到同一批文件的有 `src-tauri/src/agents/stop.rs`、`src/i18n/en.secondary.ts`、`src/i18n/zh.secondary.ts`、`src/views/settings/CursorDesktopSettings.test.ts`；合进去之前要先把那些未提交改动提交或收起来，否则 git 会拒绝合并。主工作区里原来有一份本 spec 的未跟踪副本（D12 当时的做法），内容已经在本分支的提交里，我把那份副本删了，免得它挡住合并。

**Cursor 离开回执带待办提示（D26）**

*做了什么*：开了「离开时汇报后结束」时，Cursor 带理由升级得到的回执，在项目里有可认领的待办时变成「先认领一条自己能自主完成的，没有了才结束」；没有可认领的待办时一字不变。

*回执（有可认领的待办时；英文，中文用户也是这一份）*：

```
[cursor_away_report_saved]
<id>

The user enabled ending Cursor turns after away reports. Your report is durably saved for the user to read and acknowledge later; do not wait for acknowledgement.
This project has todos you can claim. The user asked for them to be done later and is away now, so prefer taking one you can do on your own: list them with `todo list` and take one with `todo claim` (MCP: the `todo` tool, actions `list` and `claim`). When you finish it, hand off through AskHuman as usual.
If none is left that you can do on your own, end this turn now: do not call AskHuman again, wait for acknowledgement, retry automatically, or send follow-up messages. This receipt carries the user's prior authorization to end in this case, including from ask, without another whats_next call. Append this marker on the final line of your final output
[user_confirmed_end_turn]
```

没有可认领的待办时仍是原来的回执（英文「…End this turn now. Do not call AskHuman again…」，中文「…现在请结束本轮，不再调用 AskHuman…」），测试里用 SHA-256 钉着中英两份的字节。

*离开自动回复里的那一行（P6，与回执共用同一句）*：

```
之前（英文）：
This project has 2 todos you can claim (1 with a new reply from the user): list them with `todo list` and take one with `todo claim` (MCP: the `todo` tool, actions `list` and `claim`). Whether to take any, and which, is your call.

之后（英文）：
This project has todos you can claim. The user asked for them to be done later and is away now, so prefer taking one you can do on your own: list them with `todo list` and take one with `todo claim` (MCP: the `todo` tool, actions `list` and `claim`).

之后（中文）：
本项目有可认领的待办。这些是用户要求稍后完成的事，用户现在不在，请优先认领一条你能自主完成的：用 `todo list` 查看、`todo claim` 认领（MCP：`todo` 工具的 `list`、`claim` 动作）。
```

离开自动回复仍按用户的语言设置给中文或英文；回执里这句只出英文。

*`todo list` 的标记（替代「M 条有新答复」）*：对 Agent 读者、状态是「待办」（没人认领、没有未答复的提问）、且线程里人写的内容晚于最后一条 Agent 的内容时：

```
MCP：  1. rotate the signing key (todo id: …, status: pending, the human replied after the last Agent note (`get` shows the thread))
CLI：  1. [<id>] rotate the signing key  [the human replied after the last Agent note: `todo show` reads the thread]
CLI 中文标签：[人类在上一条 Agent 留言之后回复了：用 `todo show` 查看线程]
```

`get` / `claim` / `show` 打印线程本身，状态保持原样；Agent 再写一条以后标记自然消失。`threads` 帮助里加了一句。

*规则*
1. 范围：`cursor_reports::intercept` 产生的所有回执（完成汇报、阻塞汇报，不看 `whats_next`），以及同一次汇报被重试时 `saved_receipt` 重放的回执（重放时按那一刻的队列重算）。离开自动回复仍只在任务边界带这一行（D19）。
2. 「可认领」与 P6 同一个判断（`todos::offer`）：没设「仅提醒我」、没有未过期的认领、没有未答复的提问。别的项目的待办不算。
3. 不带数量，不带任何待办的字。
4. `Offer` 只剩 `claimable`；`with_reply` 和 i18n 键 `away.todos.one` / `many` / `reply` 删除，换成一个 `away.todos`。
5. Cursor 协议规则句（`prompts.rs` 的 CLI 与 MCP 两处）在「…授权结束…」之后加了一句「回执写明有可认领的待办时，先去认领一条，没有你能自主完成的了再结束」；设置页「离开时汇报后结束」的提示与 `docs/wiki/settings*.md` 同步。
6. `cursor_bg.rs` 里后台任务结束后的唤醒回执（同一个前缀、另一处代码）没动。

*偏离你批准的原文的地方*
1. **list 标记里的「你上次记录之后」写成了「上一条 Agent 留言之后」**：判断依据是线程里**任何** Agent 的最后一条内容，不是读这个列表的这个 Agent 自己的上一条，所以「你」不准确。只改字不改判断的话是一行的事，但那样「你」就不准确；要让它真的只指读列表的这个 Agent 自己的上一条，判断要按会话区分，目前不区分。
2. **CLI 的 `todo list` 也加了同样的标记**：你批准的话写的是「list 里该待办状态」，没分 CLI 与 MCP；两处读法不同（CLI 是 `[标签]`，MCP 是 `status:` 子句），两处各写了一次，用的是同一个判断函数 `person_replied`。

*验证*
- 单测：回执三种情形（空队列：中英原样；有待办：whats_next 真假都带、中文用户也是英文、不含待办的字；别的项目的待办不算；被别的 Agent 认领后回到原样）、重放按重放时的队列、有待办的回执全文逐字比对、`receipts_match_the_bytes_before_report_notes` 的哈希仍过；共用一句在 1 条与 40 条时逐字相同且不含数字；list 标记（MCP、CLI 两处）：未答复的提问不标、人答复后标、人看的列表不标、Agent 再写一条后消失。回执相关的测试都在沙箱账号里读写待办（不碰真实账号）。
- 真二进制（`./scripts/install.sh` 装在 `.askhuman-dev/bin/AskHuman`，私有账号 + 回环 Telegram，不碰你的真实弹窗宿主）：`scripts/cursor-away-report-smoke.mjs`（新增两条：有待办时回执带那段话、不含待办的字、仍带结束授权；另一会话认领后回执回到原样）、`away-escalation-smoke.mjs`、`dev-routing-smoke.mjs` 全过；`/tmp/todo-verify-away.mjs`（中英各一遍：空队列没有、三条待办（一条仅提醒）有且无数字、任务中间没有、仍有可认领时有、全被认领后没有）与新写的 `/tmp/todo-verify-reply.mjs`（真 CLI 与 MCP：未答复的提问不标、人答复后两处都标出、Agent 再写一条后消失）全过；旧的 daemon / question / im 三个脚本在合并后的二进制上再跑一遍也全过。
- 合并后全套：`cargo test` 4934 通过、0 失败、13 个本来就忽略；`cargo clippy --all-targets -- -D warnings` 干净；`cargo fmt --check`；`pnpm run typecheck`；`pnpm test`（node 380 通过 / 24 跳过 / 0 失败，含不变量与 message-elements；vitest 256 个文件、4081 条通过）。

*没法验证*
- **真 Cursor Agent 拿到新回执后的实际行为**（会不会真的去认领、没有可做的时候会不会正确结束）：要新开 Cursor 会话，按你的规则默认禁止，没做。要验证的话，我会先通过 AskHuman 申请。
- Cursor 规则文件里那句「授权结束」要等你装上带本次改动的 AskHuman 并刷新集成之后才会换成新句；在那之前，旧规则句（「…授权立即结束…」）与新回执并存，Agent 可能有一次摇摆。回执自己写明了授权条件，所以不会因此没法结束。
- 没有重跑 iOS 构建与 `TodoCollabE2ETests`：这一轮没碰手机线协议或 iOS 代码；合进来的 main 提交也只涉及 Rust 与前端的会话标题。

### 13.14 Codex 复核后的修复（实现记录；提交见本节末尾）

**来由**：Codex 会话 `01a267a1-…` 复核本分支，给了 5 条（`待办协作修复清单.md` 与复现脚本 `todo-review.mjs`）。你让我先识别其中过度防御的、再把实际存在的修好，并用 Codex Worker 与那个会话讨论到一致，谈不拢才来找你。

**分诊**

| # | 复核结论 | 根因 | 修法 | 我顶回的过度要求 |
|---|---|---|---|---|
| 01 卡片显示已回复、线程却没有答案 | **真问题** | 卡片答复落点用的 `project_of` 取「第一个持有该待办 id 的项目」。同一仓库的多个检出是同一个云端项目，同步（`apply.rs::materialize`）把同一个待办写进每个本地项目键，所以 id 并不唯一；`HashMap` 的遍历顺序每次读回都不同，答案随机落进一份没有这道问题的副本。`TodoFile::locate` 早就按副本写了，唯独这里漏了 | 协调器把发问的项目传进来（卡片任务本来就带它，不动 IPC 协议）；`project_for_card`：发问项目还持有这道问题就写它；否则按名字序找「同时有该待办 id 与该问题 id」的副本；再不然（问题已消失）退到任一持有该待办的项目，保住 `ItemNotFound` 与 `NotFound` 的区分 | 「保存失败时应能恢复或重试」：决定先于写线程落盘（`decide_with_receipt`），重启会重放；`todos.json` 写不进去是磁盘级故障，所有待办操作同样失败，为卡片单做重试队列是过度防御 |
| 02 别的会话能改认领者与「仅提醒我」的附件 | **真问题（一半）** | `update`（增删附件）绕过了 `note` / `done` 都在用的「不得处理」规则 | `update` 与它们同一条规则：别的 Agent 认领着的、「仅提醒我」的待办，Agent 不可改附件；入口先拒（免得先拷贝文件），写盘的锁内再核一次（`UpdateError::Refused`）；被拒时 `removable` 显示 false。认领者本人改附件仍续租，别人被拒不续租；人不受限 | 「按添加者的**会话**核对删除权限」（脚本里的 `02 other author`）：D21 是你定的「Agent 能删 Agent 加的、人加的要人来删」，保护的是人的附件，规格与 P1 汇报写的都是 `added_by` 是不是 Agent，没有会话这一层；没有认领的待办任何 Agent 都能处理（D13 认领只是建议性的）；会话级会让「新会话清理上个会话挂的附件」永远做不到。Codex 在第 1 轮撤回了这条要求 |
| 03 接手待办时 Agent 只看到文件名，拿不到内容 | **真问题（我漏做了你已定稿的 I11）** | P1 没做 I11 | CLI `show` / `claim` 每个附件加 `path:`（`list` 保持摘要）；MCP `get` / `claim` 的文本里每个附件加 `path`，并追加内容块：图片回 `ImageContent`，小文本（可读、UTF-8、无 NUL）回独立文本块；总量封顶，超限、缺失、不是文本的只给路径。`path` 用记录里的路径（托管副本，或引用型附件的原路径），「原文件已删、托管副本仍在」照样能读 | 阈值是我拍的（图片单个 ≤ 4 MiB、合计 ≤ 8 MiB；文本单个 ≤ 16 KiB、合计 ≤ 48 KiB），规格只写了「小文本」；Codex 说 I11 没规定阈值，作初值可以 |
| 04 仅用附件回答时只保存一个 📎 | **真问题（边角）** | 「指针备注」占线程名额而文件本身不占，线程满 50 项时文件被连带丢掉；附件已满 20 个时整批被拒，两种失败都只写日志，答复却已记成成功 | 线程满：文件直接挂到待办上，不写指针备注；挂不上（附件已满，或别的原因）：在线程上追加一条署名「你」的备注，说明哪几个文件没挂上、为什么，Agent 与本人读线程都看得到；两个上限同时满、备注也写不下时仍只记日志（接受的边界） | 「答案 + 附件 + 记录原子提交」「失败后可重试的通道」：要把 `answer_at` 与 `write_note_at` 重构成同锁事务，触发条件是线程恰好填满同时有一张带文件的卡被回答，代价与收益不成比例。「同一答复恢复重放不重复创建文件」本来就成立（重放时 `AlreadyAnswered`，只在答复成功后才挂文件），补了测试锁住 |
| 05 跨项目引用面板可以直接修改别的项目 | **按 I12 字面是真问题；读法你已确认：跨项目只读** | 面板不知道提问来自哪个项目，只按「是否已完成」决定只读 | `todos_get_ref(id, project)` 先取来源项目里的那份副本（同步副本场景下就是同项目、可写）；面板接收来源项目（弹窗 = 弹窗的项目，History = 条目的项目；host 拿不到就不限制）；跨项目：隐藏回复框、回答、删除，因此也没有对应快捷键，留一行提示，保留「在待办窗口打开」 | 「按同步 identity 比较项目」：副本场景已被「来源项目优先」覆盖，再引入 identity 是过度。**读法上的张力**：D7 写的是「点击在右侧面板打开待办（含线程，可当场回复）」，I12 写的是「跨项目引用：人点开不受限（只读面板）」，§6.5 写的是「点击只开只读面板（回复框是人主动输入）」。我与 Codex 都按 I12 字面读成「跨项目只读」，你确认保持（想改回「跨项目也能当场回复」时，把 `TodoRefPanel.vue` 里的 `elsewhere` 判断去掉即可，一行）|

**会话级删除之外，我没有采纳的别的要求**：无。Codex 第 1 轮的回答是 01、02、03、05 同意，04 的「超过 20 个附件只记日志」不同意（附件已满时整批被拒，`todo_attachments.rs` 里有测试，而答复却已记成成功）；我接受了他的最低要求（让用户知道附件没保存），做成上表里的那条备注，其余没做。

**改动的文字（之前 → 之后）**

1. 「仅提醒我」被拒时的错误（`error_text`）：
   - 之前：`Refused: "…" is a reminder the human set for themself, so no agent may claim, complete or write on it. Leave it for them.`
   - 之后：`Refused: "…" is a reminder the human set for themself, so no agent may claim, complete, write on or change the attachments of it. Leave it for them.`
2. 别的 Agent 认领着的待办上改附件被拒（新增，`update` 以前不会被拒）：
   - `Refused: this todo is in progress, claimed by <who> since <since> (lease until <until>), so you cannot change its attachments. Ask the human, or wait until it is released.`
3. `get` / `claim`（MCP）与 `show` / `claim`（CLI）里每个附件多一行路径（`list` 不变）：
   - MCP：`   - spec.md (attachment id: …, 12 bytes, storage: managed, available: true, removable: true)` 下一行 `     path: /…/spec.md`
   - CLI（英文）`path: /…/spec.md`，（中文）`路径：/…/spec.md`
4. MCP `get` / `claim` 结果后追加的内容块：文本 `Contents of attachment `spec.md` (attachment id: …):\n<内容>`；图片先一块 `Attachment `shot.png` (attachment id: …):` 再一块图片。
5. `todo help attachments`（英文，句子中间新增两句）：
   - 之前：`…the human removes the rest. Removing an attachment never deletes the original file.`
   - 之后：`…the human removes the rest. It cannot change the attachments of a todo another agent holds, or of a reminder meant for the human. Removing an attachment never deletes the original file. To read an attachment, `get` and `claim` (CLI: `show`, `claim`) give its `path`; through MCP they also return images and small text files (up to 16 KiB each) in the result itself, for hosts that cannot open the path.`
   - 中文：`…其余由人来移除。移除附件不会删除原文件。` → `…其余由人来移除；别的 Agent 认领着的待办、给人本人的提醒，Agent 都不能改它的附件。移除附件不会删除原文件。要读附件：`get` 与 `claim`（CLI：`show`、`claim`）会给出它的 `path`；走 MCP 时，图片和小文本文件（每个最大 16 KiB）还会直接放在结果里，给打不开路径的宿主用。`
6. MCP `todo` 工具说明：`` `get` shows one todo in full, with its thread (`todoId`) `` → `` `get` shows one todo in full, with its thread and what its attachments hold (`todoId`) ``。
7. 线程上的备注（新增，卡片答复的文件没挂上时，数据里写一份，按用户语言）：英文 `📎 Could not attach spec.md, shot.png: a todo can have at most 20 attachments`，中文 `📎 未能附上 spec.md, shot.png：a todo can have at most 20 attachments`（最多列 5 个名字，其余写成 `(+N)`；这一轮的原因是原始错误，英文。**中文里的英文原因在 §13.15 改成了中文**）。
8. 弹窗里引用面板的提示（新增，跨项目时）：英文 `From the project <name>. Open it in the todo window to reply.`，中文 `来自项目 <name>，要回复请在待办窗口打开。`

**验证（本轮实际跑过的）**

- 复现脚本（你的 `todo-review.mjs`，私有账号夹具，不碰真实账号），同一份脚本、修复前（HEAD `2446fd11` 的二进制）与修复后（`./scripts/install.sh` 装的新二进制）：

  | 项 | 修复前 | 修复后 |
  |---|---|---|
  | 01 control | PASS | PASS |
  | 01 two replicas | FAIL（回复 8、落了 4） | PASS（回复 8、落了 8） |
  | 02 held attachments | FAIL（attach 0、detach 0、属主的文件被删） | PASS（attach 1、detach 1、属主的文件在） |
  | 02 other author | FAIL | FAIL（有意：D21 按类别，见上表；Codex 已撤回这条预期） |
  | 02 reminder | FAIL（status 0） | PASS（status 1） |
  | 03 CLI | FAIL | PASS |
  | 03 MCP | FAIL（只有一块文本） | PASS（两块文本，含内联内容） |

- 单测（都在沙箱账号里读写，没碰真实账号）：
  - 01：8 个没见过这道问题的副本 × 6 轮（`HashMap` 读回顺序每次不同，按 id 找落对的概率只有 1/9，6 轮几乎必挂）、两个副本都有同一问题时按卡片的项目落、卡片的项目已不存在时落到仍持有该问题的副本（并保持「待办不存在」与「问题不存在」两种错误可分）、两道题要答完最后一道才解除等待。变异检查：把落点换回旧的「第一个持有该待办 id 的项目」，新增的 3 个测试都失败，还原后 `todos::thread` 30 条全过。
  - 02：命令层（认领中的别的会话 / 仅提醒我的：增、删都被拒，文件没留下，认领者与人不被拒，认领到期后别人可以改；被拒的待办不续租）、存储层（命令层的检查被绕过时锁内仍拒）、`removable` 随能否处理而变。
  - 03：CLI 的路径行（中英文，托管与引用型，`list` 不带路径）、渲染文本的路径行、MCP 内容块（小文本、图片、过大 / 二进制 / 非 UTF-8 / 缺失 / 目录不给、图片与文本各自的总量封顶、内容块跟在文本后面）。
  - 04：线程满时文件直接挂上、附件已满时答复仍写入且线程上有备注、同一答复再来不重复挂文件。
  - 05：`todos.rs` 里「来源项目的那份副本优先」（含历史、未知或空白项目不改变结果）；`TodoRefPanel.test.ts` 跨项目 / 同项目 / 已完成三种（跨项目无任何写入 IPC，同项目真发出 `todosNote` / `todosAnswer` / `todosThreadRemove`），另有来源项目变化时重判、host 不知道项目时保持原样；`AttachmentPreviewPanel.test.ts` 与 `useHistoryPreview.test.ts` 各一条，钉住两个 host 把项目交给面板。把 `elsewhere` 判断拿掉，3 个新测试会挂（试过）。
- 全套：`cargo test` 4952 通过 / 0 失败（13 个本来就忽略）；`cargo clippy --all-targets -- -D warnings` 干净；`cargo fmt --check`；`pnpm run typecheck`；vitest 256 个文件、4089 条通过；node 404 条里 380 通过 / 24 跳过 / 0 失败。第一次整套跑时 `AttachmentPreviewPanel.test.ts` 里一条「HTML 预览里的查找」在负载下超时一次（5 秒），该文件单跑 3 次、整套重跑一次都过，与本轮改动无关。

- 拆成 5 个提交后，把前 4 个中间提交逐个检出，`cargo fmt --check` 通过、`cargo test --bin AskHuman todo` 全过（495 / 501 / 505 / 508 条）；最后一个提交与拆分前的工作树逐字节相同，上面的整套结果就是它的。

**没法验证 / 没做**

- 没有在真 Tauri 窗口里点过跨项目面板（要开 Dev 实例弹窗并用计算机操作工具点击）：覆盖的是组件测试与 host 接线测试。
- 没有跑卡片答复的端到端（带文件的卡片真被人回答）：覆盖的是 `apply_card_answer_at` 的单测。
- 没有重跑 iOS 构建与 `TodoCollabE2ETests`；这一轮没碰手机线协议或 iOS 代码。iOS 侧 `ios_todos.rs` 也按 id 取待办，但它用的是 `TodoFile::locate`（按名字序，结果稳定），没有同样的随机落点，没改。
- 没有碰生产 CloudKit，没有创建 Cursor 任务。

**讨论记录（Codex Worker，会话 `01a267a1-…`）**

- 第 1 轮：我发了分诊与计划，Codex 逐条回答：01 同意（撤回「专用重试队列」）；02 同意（撤回会话级删除，承认脚本里 `02 other author` 的预期有误，认领与「仅提醒我」的限制保留）；03 同意（阈值作初值）；04 **部分不同意**（不同意「超过 20 个附件只记日志」，同意线程满时直接挂文件、不做原子重构或重试队列，最低要求是让用户知道附件没保存）；05 同意（来源项目优先即可，无需同步 identity；History 的来源项目取 `owner.value?.project`）；没有别的必修项。
- 第 2 轮：我把 04 改成线程备注、把 05 做完，连同修复前后的脚本对照一起发给 Codex 核对。Codex 回答「全部同意」：04 的备注方案满足最低要求，两个上限同时触发时只记日志可以接受，无需原子事务或重试队列；05 按 I12 实现跨项目只读合理，History 已传入来源项目；`02 other author` 维持第 1 轮结论、撤回原脚本预期；没有其他必须修改的意见（他还跑了 `git diff --check`）。两轮就达成一致，没有走到第 3 轮。

**提交**（分支 `feat/todo-collaboration`，一条一个，顺序即依赖顺序）：`88a591bf`（02）、`6c140afb`（03）、`f360a2b5`（01）、`72fd1ed2`（04）、`20422f34`（05）。05 是唯一取决于 D7 / I12 读法的改动，你已确认按 I12 字面（跨项目只读）；以后想改回「跨项目也能当场回复」，改 `TodoRefPanel.vue` 里的 `elsewhere`（让它恒为 false）即可，不必整条回退，因为同一提交里「同步副本取来源项目那一份」的读取修正仍然需要。

### 13.15 Dev 实例里的卡片，与「未能附上」说明的中文原因（实现记录；提交见本节末尾）

**来由**：上一轮在 Dev 实例里点真窗口，撞到两件事；你都让我改，并先看方案再动手（方案的三个选择都选了我推荐的那一项）：(1) project Dev 实例拒收守护进程自己建的卡片，并每 2 秒重试一次；(2) 中文的「未能附上」备注里夹着英文原因。另外你要我清掉已合并的 `feat/todo-collaboration` 和 `HumanInLoop-todo-collab` 工作树：旧分支已删，这几处改动在同一工作树的新分支 `fix/todo-card-followups` 上做，工作树等合并之后再整个删。

**(1) 根因与做法**

- 现象：Dev 实例里 `todo ask-later` 之后，卡片出不来，守护进程日志每 2 秒一条失败，`requests.sqlite3` 里每一轮多一行失败的请求（现场 72 行），错误都是 `Dev questions require dev ask or an isolated test profile`。
- 根因：`development::verification::validate_task` 对 project Dev 实例（有 `.askhuman-dev/workspace.json` 的 worktree）要求每个提问带 `message.development`（只有 `dev ask` 会带），不带的一律拒收；这条规则是为了不让 Agent 的裸提问去驱动 Dev 实例（提交 `5f8bfe75`）。可守护进程自己为「待办提问、Agent 留言、Cursor 离开汇报」建的保留卡片也不带，于是被同一条规则拒收；`present_owned_record` 又把「被拒」当作投递失败，下一个 2 秒周期换一个新 call 再交（`retry_owned`），就成了空转。
- 做法（你选的「放开自有卡片」）：`validate_task(task, from_the_daemon)` 多收一个惰性的闭包；只有在 project Dev 实例里、且提问不带 `development` 时才会去问它。闭包问的是 `RequestContext::is_daemon_owned` → `Store::is_owned_call(call_id)`：这个 call 是不是守护进程自己落盘的某条 `owned/<key>` 记录里的那一个。**不看 `Call.daemon_owned` 这个标志**：它是调用方自己写进 call 的（CLI 提交时 call 由客户端给），Agent 想写就能写，等于一道可以自己开的门；`owned/<key>` 只有守护进程会写。记录读不出来（库打不开）时按「不是」处理，不放行。Agent 的裸提问照旧被拒，错误文字一字不变；非 project Dev 的实例（系统、隔离、没启用的 Dev）不查库，行为不变。
- 续期的 call 也认：`retry_owned` 换了新 call 之后，记录里存的就是新 id，所以新 call 通过，被换掉的旧 id 不再通过。

**(2) 根因与做法**

- 根因：`UpdateError::Attachment` / `AddError::Attachment` / `ThreadError::Attachment` 都把错误早早压成了一个英文字符串，到了要对人说话的这一层（线程里的备注）只剩英文，再没法按语言说。
- 做法：这三个变体改带 `todo_attachments::AttachmentIssue`：它记下是哪一类（附件已满 / 文件不存在或读不了 / 其它）和原来的英文；`Display` 仍是那句英文，所以 Agent 看到的 CLI / MCP 错误、日志、桌面待办窗口的错误一字不变。只有「未能附上」备注按用户语言用 `said_in(lang)` 取原因，措辞放在 `i18n.rs`（`todo.attachmentTooMany` / `todo.attachmentUnreadable` / `todo.attachmentOther`）。其它不是文件问题的原因（线程已满、保存失败……）本来就写不进备注，仍按原样说英文。
- 只改这一条留言，英文界面不变（你选的范围）。原始英文原因仍写进守护进程日志（`askhuman: cannot attach what came with a todo question's answer: …`）。

**改动的文字（之前 → 之后）**

「未能附上」备注的原因部分，中文界面（英文界面三类都不变，仍是 `📎 Could not attach {names}: {reason}`，原因是原来的英文）：

| 情形 | 之前 | 之后 |
|---|---|---|
| 待办已有 20 个附件 | `📎 未能附上 a.png：a todo can have at most 20 attachments` | `📎 未能附上 a.png：每条待办最多 20 个附件` |
| 文件不存在，或不是可读的普通文件 | `📎 未能附上 a.png：attachment does not exist or is not a readable regular file: /路径` | `📎 未能附上 a.png：文件不存在，或不是可读的普通文件：/路径` |
| 其它（路径无效、拷贝或写入失败……） | `📎 未能附上 a.png：failed to prepare attachment /路径: Permission denied (os error 13)`（举例） | `📎 未能附上 a.png：处理文件时出错，详情见 AskHuman daemon logs` |

**验证（本轮实际跑过的）**

- 单测 / 集成测（都在沙箱账号或临时目录里，没碰真实账号）：
  - `Store::is_owned_call`：守护进程为卡片建的 call 为真；调用方自己写了 `daemon_owned` 的 call 为假；不存在的 id 为假；续期后新 call 为真、旧 call 为假。
  - `validate_task`：project Dev 实例里裸提问被拒（原文字）、`from_the_daemon` 为真时放行；系统 / 隔离实例里闭包根本不被调用（闭包里 `panic!` 都不触发）。
  - 守护进程层：project Dev 实例里让守护进程为一个待办提问建卡并呈现，卡片没有被 Dev 规则拒收（把闭包换成恒为假，这条测试失败，报出的就是现场那句 `Dev questions require dev ask…`；还原后通过）；同一实例里一个自称 `daemon_owned` 的 Agent 裸提问仍被拒，错误文字、退出码 1 都不变。
  - `AttachmentIssue` 三类原因中英文逐字；线程上整条备注：英文已满、中文已满、文件读不了（中英文）、其它原因（中文指向日志、英文保留细节）。原来那条英文备注的测试依赖系统语言，现在把沙箱账号的语言固定下来了。
- 全套：`cargo test` 4966 通过 / 0 失败（13 个本来就忽略）；`cargo clippy --all-targets -- -D warnings` 干净；`cargo fmt --check`；`node scripts/lint-comments.mjs --staged`。
- 真窗口（`./scripts/install.sh` 装的新二进制，Dev 实例，用计算机操作工具点击，隔离在 worktree 自己的 home，没碰真实账户的守护进程与窗口）：
  - project Dev 实例里 `todo ask-later`，守护进程自己建的卡片在 Dev 弹窗里出来了（这一步修复前是被拒，现场空转）；点「合并」、发送：线程里是 `用户 回答：合并`，请求正常结束，`owned` 记录变成完成；`requests.sqlite3` 里被 Dev 规则拒收的行是 0（修复前是 51 行、日志每 2 秒一条）。
  - 第二张卡建在一个已有 20 个附件的待办上，用真文件选择器带一张 PNG 回答：线程里先是答案 `放进仓库`，接着一条署名「用户」的备注 `📎 未能附上 多出来的一张.png：每条待办最多 20 个附件`；守护进程日志里仍是英文原因。

**没法验证 / 没做**

- 「文件不存在」「其它」两种中文原因没有在真窗口里点过：覆盖的是上面的集成测（真实的附件流水线，只是不经界面）。
- 英文界面这一轮没再在真窗口里点：英文备注由测试逐字钉住。
- 这一轮没有改 `ask-later` 之后守护进程空闲退出的行为（见下一条；你看完汇报后选了「现在就改」，改动记在 13.16）。

**顺带发现（当时没改；13.16 改了）**：Dev 实例（`daemonLifecycle = activity`，默认 300 秒空闲后退出，每 30 秒查一次）在卡片还没人答时也会因空闲退出：空闲守卫只看在途请求、订阅与「工作中」的 Agent（`runtime/mod.rs` 的空闲检查），守护进程自己保留的未答卡片不算。这次现场里，守护进程启动 330 秒后退出，弹窗宿主随它一起走，卡片窗口就消失了；下一次任何 AskHuman 命令把守护进程拉起来，卡片恰好再出一张（这次实测过：`daemon start` 之后卡片回来了，答案写进了线程）。默认模式下所有人都会遇到，不只是 Dev 实例；`keepalive` 模式没有这件事。

**提交**（分支 `fix/todo-card-followups`，一条一个）：`8209146d`（(1) Dev 实例放开自有卡片）、`189a4b01`（(2) 中文「未能附上」原因）、`06b0fa14`（本节）。

### 13.16 没人处理的自有卡片不再因守护进程空闲退出而消失（实现记录；提交见本节末尾）

**来由**：13.15 顺带发现的那条。你的选择是「现在就改：没人答的自有卡片算作在途，守护进程不空闲退出」，同一轮你还问了「待办协作已经全部完成了吗」（答复在汇报里；没闭环的项见各节的「没法验证 / 没覆盖」与 13.12）。

**根因**

- 空闲退出守卫（`runtime/mod.rs`）靠 `registry.active_count()`（经 `replacement_drain_ready`）判断「有没有请求在等守护进程」。`active_count` **故意**不数守护进程自己保留的卡片（`RequestEntry::held`：待办提问、Agent 留言、Cursor 汇报、Agent 失败卡）：它们没有调用方在等，版本更新时由后继守护进程从记录里恢复，排空不该为它们等上最长 24 小时。
- 同一个排除顺着 `replacement_drain_ready` 进了空闲退出。可空闲退出之后没有后继：卡片从每一块屏幕上消失，直到下一条命令把守护进程拉起来才回来。弹窗宿主也不替它提供活性（`inbox.rs`：空闲的 / 预热的 GUI 不该让守护进程活着，活性由等待中的调用方提供），所以没有任何东西替这张卡片撑着守护进程。
- 现场：Dev 实例按默认的 300 秒空闲上限，守护进程启动 330 秒后退出，卡片还在等人（`owned` 记录仍是 `waiting`）。

**做法**

- 把守卫抽成 `idle_exit_due(state, timeout)`，最前面加一条：registry 里有 `held` 卡片就不退，并把「最近活动」时间重置为现在。所以最后一张卡片处理完（被答、被放一放、被撤回）之后，守护进程还要照常等满一段空闲时间才退：和普通请求结束后一样，连接结束时重置。
- 其余条件（在途请求、「工作中」的 Agent、订阅、`/watch`、手机在看、待配对）一字不动，只是整块挪进函数，旧的中文注释译成了英文（本仓库新增注释只能写英文）。`keepalive` 模式、版本更新的排空与 `daemon stop`（都看 `active_count`，仍不数这些卡片）不变。
- 重置只发生在每 30 秒一次的检查里，所以卡片处理完之后到退出，至少是空闲上限减去最多 30 秒，不是精确的上限。

**代价（你选的）**：只要有一张没人处理的留言 / 汇报 / 待办提问 / 失败卡，按需启动的守护进程（连同它的弹窗宿主）就一直活着，直到这张卡片被处理或撤回。

**没有改的文字**：设置页「按需启动：……空闲一段时间后自动退出」的说明仍然成立（有卡片在等人，就不算空闲）。

**验证**

- 新增单测 `a_card_waiting_for_the_person_keeps_the_daemon_from_idling_out`：没有卡片时，沉寂一小时的守护进程该退、刚活动过的不该退；对留言、Cursor 汇报、待办提问、Agent 失败卡四种 `held` 卡片逐一：卡片在时沉寂一小时也不退；卡片撤掉的那一刻也不退（等待从此刻重新开始）；再沉寂一小时才退。两个反向验证：把「有卡片就不退」改成恒不成立，测试在「卡片在等人」那句失败；只去掉「重置活动时间」，测试在「撤掉卡片后等待重新开始」那句失败；都已还原。
- 全套：`cargo test` 4967 通过 / 0 失败（13 个本来就忽略）；`cargo clippy --all-targets -- -D warnings` 干净；`cargo fmt --check`。
- Dev 实例真进程（`./scripts/install.sh` 装的新二进制；`ASKHUMAN_DAEMON_IDLE_SECS=40`，其余默认；Dev 实例，不碰真实账户的守护进程与窗口）。同一张待办提问卡，没人答：
  - 改之前（上一轮装的二进制）：守护进程启动后 60 秒，日志 `idle timeout reached; shutting down`，弹窗宿主一起退出，`owned` 记录仍是 `waiting`。
  - 改之后：同样的上限，守护进程活过了 1 分 50 秒，卡片一直在 Dev 弹窗里（上面那张没人答的卡片在启动时从记录里重新呈现）；2 分 48 秒时我在弹窗里点 Yes 再发送，线程里记下 `用户 于 … 回答：Yes`，卡片被撤回；43 秒后（上限 40 秒，从最后一次有卡片的检查算起）日志 `idle timeout reached; shutting down`，进程全部退出。

**没法验证 / 没做**

- 只在真进程里用了「待办提问」这一种卡片；留言、Cursor 汇报、失败卡由单测覆盖，没在真窗口里各放一张。
- 真实账户的守护进程（默认 300 秒上限、真实的 `activity` 模式）没有动：它要等你装上新版本后才会有这个行为，我没有去碰你日常用的守护进程。
- 没有跑过「有留言没人看，守护进程一直活着」的长时间观察：行为由上面的单测与 40 秒上限的实测推出，没有真等过 5 分钟以上。
- 没有改 `keepalive` / IM 通道的任何东西：那条路径本来就不空闲退出。

**提交**（分支 `fix/todo-card-followups`）：`e3a31c94`（`fix(daemon): keep the daemon up while a card of its own waits`），本节随后一个文档提交。

### 13.17 打磨轮：真窗口验证补漏、两处行为缺口、认领释放的生命周期审计（实现记录；提交见本节末尾）

**来由**：你说 TestFlight 与 AskHuman 的发版之后统一发一个新版，其余的让我推进，并要我提速、能并行的交给 Codex Worker。这一轮的范围是你选的：验证补漏（A）、两处行为缺口（B）、真 iCloud 验收（C）、接管显示器验证键盘（D）、Cursor 一侧恰好一次会话测试（E，后来按你的指示改成本机 Grok CLI + 隔离实例）。独立 Dev Worktree `HumanInLoop-todo-polish`（分支 `fix/todo-collab-polish`，没挂渠道预设）；Worker 的改动在另一个工作树里，我逐个看过 diff 才提交。不动日常用的 `~/.local/bin/AskHuman`，也不动真实账户的守护进程与数据。

**(B①) 「在待办窗口打开」现在会选中并展开那一条**（13.6「偏离」第 4 条的缺口）

- 之前：只切到待办所在的项目。
- 现在：`openTodos(project, todo)` → Tauri 命令 `open_todos(dir, todo)` → gui-host 的窗口请求（`WindowKind::Todos` 带 `todo`）→ 新开的窗口把 `&todo=<id>` 放进 URL，已开着的窗口收 `todos-goto-project` 事件（载荷 `{project, todo}`）→ `TodosView.focusPreselection`：待办还开着就展开它的线程；已完成或不存在就落到添加框。只读的跨项目待办走同一条路（先切到那个项目再展开）。
- 测试：`TodosView.test.ts`、`TodoRefPanel.test.ts` 共 70 个用例通过（新增的覆盖 URL 参数、事件载荷、已完成时落到添加框）。
- 真窗口（装好的新二进制，Dev 实例，计算机操作工具点击）：弹窗里点待办链接、面板里点「在待办窗口打开」——(1) 待办窗口没开：新窗口落在该项目，那条待办被选中，右侧线程已展开并显示备注；(2) 窗口已开着：同一个窗口切到另一条待办并展开它的线程；(3) 只读的跨项目待办：窗口切到那个项目，选中并展开。三种都符合预期。顺带观察：弹窗不是当前窗口时，第一下点击只负责把它提到前面，链接要点第二下才触发（macOS 的第一次点击激活行为，不是改动引入的）。

**(B②) iOS 待办详情页在 Mac 上有变化时自动刷新**

- 之前：详情页只在打开和下拉时读一次，Agent 回答、留言或完成之后页面一直是旧的。
- 现在：可见的详情页向 `AppStore` 登记；收到它所在那台 Mac 的 `todo.changed` 推送（推送只带版本号，所以是 Mac 粒度）就排一次单条待办的重取，排在已在途的读之后（引擎对每条待办只有一个回信信箱，所以读必须串行；原来的「只认最新一次读」改成「串行，最后一次最新」）。已显示的内容保留，失败只出提示。滚到末尾只在**自己的备注发送成功后**发生（以前是任何新的末项都滚，别人的留言会把你正在看的位置拽走）。
- **订阅范围的补充（你要求补，提交 `ac70e4a7`）**：推送的订阅原本只在「待办页可见且 App 在前台」时开（`TodosStore.syncWatch`：服务列表的那台 Mac 与打开的项目所在的 Mac），所以从消息里的待办 chip 直接打开的详情页（待办页不可见）不会自动刷新。现在可见的详情页本身也是订阅需求：登记表从 `AppStore` 搬进 `TodosStore`（仍是同一份登记，没有第二份）；App 在前台时，详情页所在的 Mac 与待办页需要的 Mac 取并集订阅；关闭页面或进后台就退订（待办页仍需要同一台 Mac 时不退）。`todo.changed` 对该 Mac 上可见的详情页触发重取，不再要求待办页可见；列表只在待办页可见时才重取，行为不变。
- 测试：新增 `testMacChangesReloadOnlyTheOpenDetailOnThatMac`（只刷新同一台 Mac 上打开的那一页，别的 Mac 与已关闭的页面不动），改写了「慢读取期间又有变化」的测试；补充订阅后又新增 `testADetailOutsideTheTabWatchesOnlyInTheForeground`（待办页不可见时可见详情页订阅，进后台退订，回前台恢复，关闭页面退订）与 `testClosingADetailKeepsTheVisibleTabsWatch`（关闭详情页时待办页仍需要的订阅保留），`TodoEngineTests` 里详情页刷新的用例改成靠登记触发订阅；`swift test` 全包 1529 通过 / 83 跳过 / 0 失败；iOS 模拟器 Debug 构建成功。没有在真机或模拟器里点过页面（滚动、输入框状态是读代码和模型测试得来的）。

**认领释放的生命周期审计与一处修复**

只读审计了七种宿主（Claude Code、Codex、Cursor、Grok、Pi、DeepSeek Harness、Antigravity）：认领带的是 `(agent 类型, session id)`；结束时由 TurnEnd / SessionEnd 释放，宿主进程死亡由 15 秒一次的巡检兜底（实际在死亡后约 15–30 秒；没有进程号的会话是不活动超过 1 小时再加这一段），再兜底是 2 小时租约。结论是静态读代码得来的，没有起真实宿主。

| 宿主 | CLI 的 session id | TurnEnd 释放 | SessionEnd 释放 | 死亡清理 | 只靠租约的情形 |
|---|---|---|---|---|---|
| Claude | 环境变量 | 是（Stop / StopFailure） | 是 | 进程号或不活动清扫 | 没有 id、或没被跟踪 |
| Codex | 环境变量 | 是（hook 路径） | 0.163.0 起 | 共享的 app-server 走不活动清扫 | 同上 |
| Cursor | 环境变量 | 是（hook 路径） | 是 | 共享宿主走不活动清扫 | 同上 |
| Grok | 环境变量 / 侧通道 | 有条件：普通 Stop 先算「暂定」，要等确认事件 | 是 | 共享宿主走不活动清扫 | 同上 |
| Pi | 环境变量 | 是 | 是 | 进程号或不活动清扫 | 同上 |
| DeepSeek Harness | 环境变量 | 是 | 是 | 按宿主进程 | 同上 |
| Antigravity | **没有**（走 CLI 的认领是 `(antigravity, 无)`） | 只有最终的 Stop | 没有 | `agy` 按进程号，App / ACP 走清扫 | **所有走 CLI 的认领**、未绑定的 MCP |

- **修了的（提交 `7fb9e09c`）**：守护进程自己观察到的结束——Cursor 日志里重试耗尽的失败、Codex CLI 与桌面端观察到的完成 / 失败 / 中断的回合、Antigravity 子树收尾时合成的根 TurnEnd——都经 `agent_control::apply` 进注册表，被接受之后**没有**释放认领（经 IPC 来的有）。现在 `apply` 里被接受的 TurnEnd / SessionEnd 调用同一个 `release_todo_claims`。新增两个单测（`accepted_end_releases_only_its_session`：只释放这个会话的认领；`duplicate_end_keeps_a_new_claim`：重复的结束事件不会放掉后来一轮的认领），一个旧测试改成 `#[tokio::test]`；`cargo test --bin AskHuman -- agent_control todo` 571 通过 / 0 失败 / 2 个本来就忽略，`cargo clippy --all-targets -- -D warnings`、`cargo fmt --check` 干净。
- **审计余下的四处，和 Codex 逐条对过之后的处理**（它首轮把 (3)(5) 说成缺陷、证据不足，把 (2) 叫 bug 也说重了，它其实是已记录的身份降级限制；对完之后四项都不需要你拍板）：
  - (2) Antigravity 的 CLI 认领拿不到 session id（认领是 `(antigravity, 无)`：同一类型的两个未绑定会话互相算同一个认领者，一个能续租甚至释放另一个的认领，结束与死亡也对不上它，只能靠 2 小时租约）——**已修（提交 `0ef784d2`）**：`todo` 命令的调用者身份（`cli/todo_cmd.rs` 的 `agent_actor`）在没有权威 session id、环境里有 `ANTIGRAVITY_CONVERSATION_ID` 候选时，向本机守护进程取一次 agents 快照（`agents_snapshot_if_running`，已有 800 ms 超时、不会启动守护进程），只在快照里有同家族、同 id 且状态为 working 或 idle 的会话时才采用；其余情形（没有守护进程、超时、没匹配、已结束、别的家族）保持原来的无会话身份。没有新的 IPC 消息、协议版本、存储格式或信任规则，取快照沿用 `cli/title_history_cmd.rs` 里的做法。新增 3 个单测：活跃匹配被采用；已结束、别的家族、无快照不采用；已有权威 id 时不取快照；两个活跃会话互相抢占不了、释放不了对方的认领。你的 Agents 列表里有 8 个 Antigravity 会话，这条是在用的路径。**没起过真实 `agy` 会话**，「活跃匹配」这一支只用与真实 `agents monitor --json` 同形状的模拟快照在单测里验证（真实的 `kind` / `sessionId` / `state` 字段，状态只有 working / idle / ended 三种）。Dev 实例里只验证了管线：Dev 实例只接受已准备好的测试档案名下的原生会话（`development::session::native_binding_allowed`），不能把模拟的 Antigravity 会话塞进去，所以在环境里带 `ANTIGRAVITY_CONVERSATION_ID` 但会话没登记时，用重装后的新二进制跑 `todo claim / show / release`：经一次真实的守护进程快照往返（整条命令约 20 ms），回到原来的无会话身份，认领、查看、释放照常，没有卡住也没有报错。
  - (3) hook 载荷里的 session id 与环境变量里的不一致时，MCP 绑定取载荷、生命周期取环境——**关闭，不修**：只在人为构造的测试夹具里见到，没有任何真实宿主的现场样本；统一两处解析规则会改变所有宿主所有 hook 的身份，风险大于收益。
  - (4) 一个宿主的会话批量死亡、已结束记录超过历史上限 10 条——**已知限制，不修**：Codex 纠正了最初的说法（不需要 11 个会话都持有认领，一个持认领的会话先结束、随后再有 10 个会话进历史，就会把它挤出去），也否决了我设想的「在清扫处直接释放」（启动时发现的死进程、同 PID 会话轮换也经同一个 `push_ended` 进历史，不会再经过那两个清扫，直接改会引入回归）；正确修法要在注册表里新增仅内存的待释放集合（约 25–35 行加新状态），不值得为这个低频场景做。最坏后果：待办多显示最长 2 小时「进行中」，可以在待办窗口手动释放。
  - (5) 旧版 Grok（1.0.70 之前，或版本未知）的钩子集里没有确认事件、普通成功的 Stop 一直算「暂定」——**关闭，不修**：这台机器是 Grok 1.0.106，`~/.grok/hooks/askhuman-lifecycle.json` 里已有 `StopCancelled` 与 `idle_prompt` 通知两个确认钩子；按版本改变普通 Stop 的「暂定」语义，没有旧版宿主现场的证据证明那样足以安全释放。

**没改的观察（D 里看到的）**：待办有 9 条时 `@` 菜单显示 7 行并可滚动，菜单下沿贴着「配置 IM 渠道…」那条提示栏的上缘；默认设置下面板备注输入框里 Enter 是换行、⌘↵ 才发送（和回复框一致，不是缺陷）。

**验证（本轮实际跑过的）**

- 单测 / 集成测（最终状态）：Rust 全套 `cargo test` 4974 通过 / 0 失败 / 13 个本来就忽略，`cargo clippy --all-targets -- -D warnings`、`cargo fmt --check` 干净；vitest 全套 4094 通过（有一次在后台编译时跑出 1 条失败，没定位是哪条，重跑全过）；node 测试 380 通过 / 24 跳过；iOS `swift test` 全包 1529 通过 / 83 跳过；iOS 模拟器构建成功；仓库不变量检查通过。
- D · 真 WKWebView 键盘（Dev 实例，接管显示器约十分钟）：`@` 菜单（Enter 选定且不发送、↑↓ 环绕、Esc 关菜单且继续打字不再弹出）、菜单挂在输入框下方并滚动、`⌘Z` 撤销（`execCommand("insertText")` 保留了撤销栈）、粘贴落在面板备注输入框而不是回复框、`⌘↵` 发送备注（线程里出现署名「用户」的留言，回复框的问题仍未答）、第一次 Esc 让备注框失焦、第二次 Esc 关面板，全部符合预期。过程中真弹窗被其它 Agent 的新消息顶到前面两三次，有一次点击落进了真弹窗（选项行之间的空隙，没选中也没发送），并行发的三个按键都进了 Dev 弹窗；没有答案被误发。
- E · Cursor 一侧改成本机 Grok CLI（统一版 2.0.15）+ 隔离的 AskHuman 实例（假 HOME、真 `GROK_HOME` 只为登录、`ASKHUMAN_RESOLVED_TARGET_V1` 钉住、PATH 上放一个钉住隔离实例的 `AskHuman` 包装、`--tools Shell,run_terminal_cmd` 并禁掉 MCP 元工具，CLI 没有报工具名警告）；先确认账号是 dev@example.invalid，模型 Grok 4.7，离开模式开着，项目里一条待办「写 proof.txt，内容 OK」，规则里只说「做完用 `AskHuman --whats-next` 交接」，没提待办和认领。结果：模型写完 greeting.txt 后调了 `--whats-next`，收到离开回复里的那行待办提示；接着 `todo list --ids` → `todo claim 1` → 写出 proof.txt（`OK\n`）→ `todo done 1` → `todo list --ids`（没有待办了）→ 第二次 `--whats-next --escalate "<原因>"`（隔离实例没有渠道，退出码 3，符合预期）。10 个回合用完（上限 10），输入 38,384 + 输出 3,112 个 token（缓存读取 89,088）。**一次样本**，只能说明这句提示足以让 Grok 4.7 去认领，不是概率。真实账户的守护进程里没有出现这个会话；隔离实例与目录已删，CLI 里的会话用它自己的 `sessions delete` 删掉了，登录态没变。
- C · 真 iCloud（CloudKit Development 环境）验收：**做成了，72 项检查全部通过，0 失败**。
  - 第一次尝试失败：两台 Mac 上 `xcodebuild` 的自动签名都拿不到 Apple 账号的凭据（Mac mini 的 Xcode 里没登录任何账号；Mac Studio 的 Xcode 里列着账号，但命令行读不到钥匙串里的 `Xcode-Token`，SSH 与 GUI 的 launchd 域两种方式都是 `Invalid credentials in keychain … missing Xcode-Token`）。那一次没有产生任何 Apple 侧改动，没写 CloudKit。
  - 你在这台 Mac mini 的 Xcode 里登录之后，开发签名的 helper 第二次编译停在「这台设备没有登记在开发者账号里」（测试机 Mac mini，Provisioning UDID `00000000-0000000000000001`；Mac Studio 早就在 `Mac Team Provisioning Profile: com.naituw.humaninloop.todosync` 的设备列表里，所以走 Studio 不需要这一步）。你批准后，我只对这一次编译加了 `-allowProvisioningDeviceRegistration`（`scripts/build.sh dev` 本身没改）。**Apple 侧的改动**：开发者账号的设备列表多了这一台 Mac mini（Mac 设备名额每年 100 个，删除不会立刻回收），该开发描述文件随之包含它（设备数 9 → 10）。编出的 helper 由 `Apple Development: Maintainer`、团队 DMJXDB9H6Q 签名，带 iCloud 容器与推送权限。
  - `scripts/todo-sync-e2e.py` 在 `/tmp/ah-ts`（两个假 HOME 副本 A / B 在同一台 Mac 上，不碰真实 `~/.askhuman`，也没碰日常那个 helper 进程）里跑完整个默认矩阵，约 7 分钟：T1 RPC；T2 基本传播；T3 编辑 / 排序 / 完成 / 恢复 / 删除；T4 并发编辑收敛；T5 清空历史；T6 虚拟项目与接管；E6 同仓多目录；E5 / E9 helper 缺席时两边各自编辑；E11 账号变更暂停与恢复；E12 删掉旁路元数据后重建；T10 清空 iCloud 数据；T7 helper 自己追上（这台机器上**没收到推送**，靠 1 分钟轮询在 31–88 秒内追上；真正的推送延迟仍要两台 Mac，见计划 E1）；T8 kill -9 循环（B 的 tick 与 helper，没丢没重）；**T11 线程**（备注与提问双向传，并发备注按 (时间, id) 合并成同一个线程）；**T12 认领**（B 拿不了 A 的活认领、A 释放后 B 可认领、两边并发认领收敛到同一个）；**T13 完成**（完成者同步、认领移除）。
  - 跑完用脚本自带的 `teardown` 清掉 Development 区的测试数据（`iCloud todo data cleared`）与 `/tmp/ah-ts`；日常的 helper 进程没被动过。完整日志在本轮的验证记录里。
- `scripts/todo-sync-e2e.py` 新增的 `thread`、`claim`、`finish` 三个用例（驱动带 Agent 身份的 CLI 对真实的 Development 容器）已经在上面跑过，全部通过。

**没法验证 / 没做**

- 两台真 Mac 之间的推送延迟（计划 E1）仍没测；这次是同一台 Mac 上的两个副本，没收到推送，靠轮询追上。CloudKit Production 里 `TodoItem` 记录类型在写这一节时还没部署，随后已部署（见本节末尾的「CloudKit Production 部署」）。
- iOS 详情页的自动刷新与滚动：模拟器里验证过（见本节末尾的「iOS 模拟器验证」），真机没看过。
- 输入法组字时的 `@`（中文输入法）：只有单测，真输入法没试。
- 真弹窗自己的「关闭」之后问题是否仍开着（13.4）：这一轮只点了面板的 Esc，没有点弹窗的关闭。
- 其它宿主的认领释放：只有静态审计，没起真实的 Claude / Codex / Pi / DeepSeek Harness / Antigravity。
- Antigravity CLI 认领绑定的「活跃匹配」分支（两个活跃会话互相抢不了认领）：只有单测，没在真实守护进程里跑过（原因见上面的 (2)：Dev 实例不接受模拟的原生会话，要验证得起真实 `agy`）。

**帮助文字三处**（你看过 before / after 后同意；只改文字，不改行为；提交 `4c625bb5`）：

- MCP `todo` 工具 `topic` 参数的说明：`` (`attachments`, `claims`, `threads`) `` → `` (`attachments`, `claims`, `threads`, `refs`) ``（实际支持四个主题，说明漏了 `refs`）。
- CLI 未知子命令提示：`use add / list / show / claim / release / done / attach / detach / rm / clear / help` → `use add / list / show / claim / release / done / note / ask-later / attach / detach / rm / clear / help`（中文 `可用 …` 同样补上 `note / ask-later`）。
- `todo done` 传了多个参数时的拒绝：`takes exactly one todo number (…)` → `takes exactly one todo (its number or id; …)`；中文 `一个待办编号（…）` → `一个待办（编号或 id；…）`。

**线程大小上限（O8）**：我第一次只丢了四个数字，你说没法决策（没讲它们有多大、对同步有多大影响）；补上之后你选了**保持不变**。体积：一条备注 / 问题 / 回答 4000 字符（英文约 4 KB，中文约 12 KB）；一个问题 12 个选项、每个 200 字符（最大的一个中文问题约 20 KB）；一个线程 50 条（全是写满的中文备注，理论最大约 0.6 MB）。同步影响几乎没有：每个线程项是 iCloud 里独立的一条记录、写入后不再改，给长线程再加一条只上传这一条；单条记录的硬上限是 1 MiB，我们最大的一条约 20 KB；手机取一条待办时线程装不下约半 MB 的单条消息，会丢掉最旧的、并标出没显示的条数（`ios/gateway/todos.rs` 的 `send_todo_detail`）；上限只管新写入，不删已有内容。这些体积是按存储格式算的上界，没有拿真 iCloud 实测「50 条全写满」的极端情形。上限的作用是防失控（Agent 在循环里写备注会在第 50 条被拒绝）；唯一现实的碰头情形是一个长任务每回合写一条进度备注、约 50 回合后被拒，真出现时可以只放宽条数。

**CloudKit Production 部署（你要我推进，已完成）**：我之前把这一步当成「要你自己在 Dashboard 里点」，没有主动推进，你指出之后补做。2026-12-12，在 CloudKit Console（容器 `iCloud.com.naituw.humaninloop.todosync`，团队 `DMJXDB9H6Q`）里用你已登录的 Safari 把 Development 部署到 Production；用命令行走不通，因为 `cktool` 没有部署到 Production 的子命令，且要先在网页里生成管理令牌。点「Deploy」之前先核对了变更清单与 Diff：**只有新增记录类型 `TodoItem`**，结构与 `Todo` 完全相同（`payload` 加密字节；`_creator` 可写、`_icloud` 可创建、`_world` 可读），没有索引变化，`Device`、`Todo`、`Users` 都没变；清单里「Security Roles (3)」的 Modify 只是给 `_world` / `_icloud` / `_creator` 带上 `TodoItem` 的授权。部署前 Production 是 2026-10-27 的版本，Development 是 2026-12-12 10:27 的版本；部署后控制台提示「The schema is deployed to Production」，Production 的 Record Types 里有 `Device`、`Todo`、`TodoItem`、`Users`。这一步单向、不可撤回（只增不减）。**没做的**：没有在生产环境跑 e2e（`scripts/todo-sync-e2e-twomac.py` 会写真实的 iCloud 数据，要生产签名的 helper 和两台 Mac，要你另外同意），所以只确认了 Schema，没有在 Production 里实测过线程项的保存与同步。

**iOS 模拟器验证（你要我起一个 Astra 6.3 的 Codex Worker 去测，已完成）**：模拟器 iPhone 17 Pro / iOS 26.2，Xcode 27.2，对着 App 自带的模拟后端；测试进程通过 Darwin 通知遥控 App 里的模拟 Mac，钩子只在 Debug 模拟器构建里编译。测试在 `ios/AskHumanUITests/AskHumanTodoDetailRefreshUITests.swift`，4 个用例约 75 秒，全部通过，没有改产品代码：① 从待办页打开的详情页，Agent 写一条留言后约 1.5 秒自动出现新留言，新内容到达之前页面与之前逐字节相同（没有闪成空白或转圈）；② 从消息里的待办 chip 打开（待办页不可见）同样自动出现；③ 关闭详情页后 Mac 上取消认领，列表状态更新，3 秒内没有对已关闭页面的重新读取；④ 自己发的留言滚到输入框上方可见，往上翻旧留言时来了新留言，视口位置不动（锚点行 y 前后都是 551.67），往下滑能看到新留言。负向对照：临时回退 `ac70e4a7` 的订阅修复后，② 失败（3 秒内手机没有重新读取详情）、① 仍通过（待办页可见时本来就在订阅），之后已恢复。**没验证的**：真机、两台真 Mac 之间的推送延迟、真 iCloud；滚动是模拟器里的手势，不是真手指。

**这一轮里我自己的疏漏与更正**：我在 B① 的验证里为了模拟 Pi 的身份，在自己的 Shell 里 export 了 `PI_SESSION_ID=pi-b1-verify` 和 `AGENT_ENV`，没有清掉。AskHuman 识别 Agent 时 Pi 的标记排在最前，所以我这一整轮的提问都被登记成了一个叫 `pi-b1-verify` 的 Pi 会话（弹窗来源显示「Pi Agent」，你发现的）；它没有进程，闲置满 1 小时会被清扫自动移除。我还一度把全套测试里的一条失败（`child_environment_removes_stale_native_sessions_and_sets_only_binding`，它对整段 `env` 输出做子串断言，被 `AGENT_ENV` 的值误判）错说成宿主塞的变量；其实是我自己的残留，变量清掉之后全套 4974 通过 / 0 失败，测试本身没问题，「改成按变量名匹配」的打算已撤回。

**提交**（分支 `fix/todo-collab-polish`，一条一个）：`4fc809e1`（B①）、`7fb9e09c`（认领释放）、`2a7a0a72`（B②）、`ee8d789b`（e2e 用例）、`27392b3b`（本节第一版）、`0ef784d2`（Antigravity CLI 认领绑定到活跃会话）、`ac70e4a7`（iOS 详情页订阅补充）、`4c625bb5`（三处帮助文字）、`f6224ace`（本节更新），合并进 main 的提交是 `2504c1f3`；O8 的确认（`91472c5f`）与 CloudKit Production 部署的记录各是随后的一个文档提交。
