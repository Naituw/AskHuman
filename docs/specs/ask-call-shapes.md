# ask 调用的形状：whats_next 是特殊 Question，留言改叫 `no_reply`（设计讨论记录）

> 状态：**设计与逐字措辞都已由用户确认（D1–D18），已在独立 Dev Worktree `../HumanInLoop-call-shapes`（分支 `refactor/ask-call-shapes`）里实现，单元测试与用新装二进制做的验证都通过（§9.1–9.3）；Codex 与 Grok 的真实 agent 验证已完成（§9.4）；用户决定其余 agent（Claude Code、Antigravity、Cursor）不验，记为已知未验证（§8-19），进入最后一次性提交（D10）。** 之后追加了 D19（§10）：兼容 agent 把 `AskHuman help` 当「看用法」的误用，已实现并验证（待办 #7，2026-12-16）。 又追加了 D20：HTML 预览的按需说明（CLI 的 `help html`；MCP 不设入口），已实现，待用户复核（2026-12-16）。 · 日期：2026-12-11 · 关联项目待办 #5
> **现行默认说明（2026-12-31）**：留言开关 `experimental.agentNotes` 现已改为**默认开启**（[`config.rs`](../../src-tauri/src/config.rs)），入口位于 **设置 → Agents → 行为**（[`AgentNotesCard.vue`](../../src/views/settings/AgentNotesCard.vue)）。下文保留 2026-12-11 设计讨论时的历史记录。

> 目的：记下这一轮讨论的脉络、已定的决定和没定的问题，免得后面遗忘。「已定」都来自用户在 AskHuman 里的回答（原话见 §8）；我推出来、用户没有单独确认的写成「推论」。
> 标记：✅ 用户已定 · 🔶 推论（由已定模型推出，用户尚未单独确认）· ❓ 未决

## 0. 一句话

一次 AskHuman 调用由 **message（可带文件）** 和一种**回复请求**组成。回复请求只有三种形状：

1. **一个或多个普通 Question**：等回答；任务继续。
2. **一个特殊 Question——whats_next**：独占；等回答；回答的是任务边界（新任务 / 批准结束）。
3. **没有 Question，不等待**——留言；面向 agent 的名字由 `async` 改为 `no_reply`（CLI `--no-reply`，旧名仍可用，D13）。

形状决定语义。`async` 与 Question 互斥、whats_next 与普通 Question 互斥，都是形状的自然结果，不是额外规则。

## 1. 起因与脉络

- **起因**（Codex 实测，仅作线索）：MCP 里 Codex 常把完成报告当留言（`async: true`）提交，再另调 whats_next 结束（25 次交接里 21 次）；CLI 里 Codex 偏爱把报告放进 `--whats-next`，却很少带建议选项（4/21），而 Cursor、Antigravity 几乎都带（§7.3、§7.4）。
- **用户最初的倾向**：whats_next 不再用来传报告；规则改成「结束前必须 ask 一次」而不是「whats_next 一次」；弱化让 agent 用 next 传报告的提示词，把 predefined options 的提示词与 ask 同步。
- **转折**：用户追问「既然 whats next 功能和 ask 完全一样，拆成两个命令的意义是什么？它为什么不是 ask 的一个特殊参数？」具体措辞与实验方案随即暂缓：上层逻辑还有分歧，先对齐逻辑（D2）。
- **对齐**：用户把 whats_next 定位成「特殊的 Question」，得到 §3 的模型；随后他的结论是：既然如此，它就是 ask 的一个特殊参数，不需要再讨论（D9），并让我继续推进、把需要讨论的拿出来（D11）。
- **方法论**见 §2，**模型**见 §3。

## 2. 方法论 ✅

- **D1 逻辑优先**：设计先从逻辑上说通，再看 agent 行不行；逻辑成立而某个 agent 做不到，是 agent 自己的问题，不反过来迁就它。agent 行为只在验证阶段用，且**所有 agent 一起验**，不只测 Codex。
- **D2 讨论顺序**：① 上层逻辑（§3）→ ② 表达形式与命名（§3.5、§5）→ ③ 规则与提示词措辞（给用户逐字看 before / after）→ ④ 实现（先问 worktree）→ ⑤ 全 agent 验证。前一步没对齐，不提后一步的具体方案、措辞和实验。

## 3. 逻辑模型

### 3.1 三种形状 ✅

| 形状 | 等待 | 回复的含义 | 写法（CLI / MCP；括号里是改动前的写法，现在仍可用但不再展示，D13） |
|---|---|---|---|
| 一个或多个普通 Question | 等 | 答案；任务继续 | `-q …` / MCP `questions`。只有 message 时，CLI 把它提升成唯一的、无选项的 Question（`cli/args.rs`） |
| 一个特殊 Question：whats_next（独占） | 等 | 任务边界的决定：新任务 / 批准结束 | `--whats-next [-o …]` / MCP `ask` 的 `whats_next: { options }`（改动前：独立的 `whats_next` 工具） |
| 没有 Question | 不等 | 无需回复；人的回复是插话 | `--no-reply` / MCP `no_reply: true`（改动前：`--async` / `async: true`）。实验开关 `experimental.agentNotes`，默认关 |

### 3.2 whats_next 是一种特殊的 Question ✅

用户的表述：whats_next 是 Question 的一种；用了它就不能再用别的 Question；它也可以有 Options；因为是特殊的 Question，所以还有一些预置的 Option。展开：

- **题干固定**：「接下来做什么？」（按界面语言本地化），agent 不写。
- **选项**：agent 的建议（与普通 Question 的 Options 是同一个概念，可标推荐）+ 系统预置项（项目待办；内置「结束」项恒在末位）。
- **独占**：同一次调用里不能再带别的 Question。
- **回复契约**：自由文本、选建议、选待办 ⇒ 新任务；只选结束项（没有文字、批注、文件）⇒ 批准结束。

### 3.3 与现状一致 ✅（已核对代码）

- CLI 里 whats_next 本来就是构造**一个** `Question`（`cli/mod.rs::whats_next_question`）；请求上的 `whats_next` 布尔位只是派生标记。
- 独占在代码里已经存在：`-q`、`--single`、`--select-only`、`--output` 与 `--whats-next` 互斥（`cli/args.rs`，`cli.whatsNextConflict`）。
- 留言是唯一**不产生 Question** 的形状：非 async 时 CLI 总会把 message 提升成 Question（`cli/args.rs` 的归一化），async 跳过这一步；MCP 在启动子进程前就拒绝 `async` 与 `questions` / `escalate` 同用。
- 提示词里已有同一条逻辑：whats_next 用于「完成当前任务之后，且绝不用于任务内的问题、决定、下一步」（`prompts.rs` 的 end-of-task handoff 规则）。

所以三种形状不是新发明，是现有结构的明说：现在用 `whats_next`、`async` 两个布尔位去表达它。

### 3.4 推论 🔶

- **独占的理由**：whats_next 的含义是「任务完成了，下一步做什么」，普通 Question 的含义是「任务还在继续，需要你回答」，两者不能同时成立。
- **报告 = 持有 whats_next 的那次调用的 `message`**：ask 的 message 本来就是该次调用所有 Question 共享的描述，不需要为 whats_next 另设报告字段或规则。用户说过「其实放完整报告也行，前提是 What's Next 和 Ask 的功能一样」，D9 让这个前提成立；已确认（D14）。
- **「结束前必须 ask 一次」与「结束前必须 whats_next 一次」是同一条规则**：whats_next 是 ask 的一种。
- **阻塞却没有决定要做的调用是坏味道**：没有决定就该是留言（`no_reply`）。
- **自动执行（⚡自动待办）= 系统代人回答了 whats_next 这个 Question（委托）**。委托的是决定，不是阅读，所以此时 message 退化为留言（见 D7）。

### 3.5 表达形式：whats_next 是 ask 的一个特殊参数 ✅

用户的结论（D9）：whats_next 是 ask 的一个特殊 Question，所以它应当是 ask 的一个特殊参数，而不是单独的工具；不需要再讨论。

随它推出的设计（D15 + D16 已由用户确认；其余是我随之定的，实现时按此办）：

- **形式（D15 + D16 ✅）**：`ask` 多两个参数：`whats_next`（对象，只有一个可选字段 `options`）和 `no_reply`（布尔）。`questions`、`whats_next`、`no_reply` 三者至多出现一个——哪一个出现，就是哪种形状。选项只属于问题：普通问题的选项写在 `questions[].options`，特殊问题的选项写在 `whats_next.options`，两处是同一个类型、同一句说明；**没有顶层 `options`**。CLI 本来就是这个形状（`--whats-next` 旗标 + 后面的 `-o`，`-o` 总是跟在某个问题后面），所以两边对齐。MCP 参数名沿用该工具已有的 snake_case（`whats_next`、`no_reply`），与 `todo_*` 工具里的 camelCase 字段（如 `todoId`）风格不一，这是原有的不一致，不在本次改动里统一。
  - 曾设想过顶层 `options`（与 CLI 里 message 后面的 `-o` 同义），被用户否掉：「不要搞一个内层的和一个顶层的」（D16）。
  - 另一种也能统一选项的写法是把特殊问题放进 `questions` 数组（带一个 `whats_next` 标记）。没选它：`question` 文字要变成可省略，普通问题的 schema 会变松；用户的心智模型也是「用了 whats_next 就不能用 Question」，即两者并列互斥，而不是 whats_next 在 Question 里面。
- **名字**：沿用 `whats_next`；不变的是 CLI 的 `--whats-next`，变的是 MCP：独立的 `whats_next` 工具并进 `ask`。
- **`message` 的含义随形状**：普通 Question = 共享描述（没有 Question 时它本身成为唯一的问题）；whats_next = 完成报告；`no_reply` = 留言正文。
- **options 是同一个概念、同一处说明**：`questions[].options` 与 `whats_next.options` 同类型同句说明（后者只多一句「不要加结束项」），不再有「whats_next 的 options 提示词要和 ask 同步」的问题，由构造消解。
- **MCP 路由句的矛盾也由构造消解**：「reports … MUST go through the AskHuman `ask` tool」不再与 whats_next 并列，因为 whats_next 就是 `ask`。
- **校验**：三者互斥；`no_reply` 要有 message 或 files；`whats_next` 不接 `-q` 等（现有规则保留）。
- **MCP 的两个处理器合一**：现在 `ask` 与 `whats_next` 除了拼 argv 之外几乎逐行相同（同样的 guard、会话绑定、子进程、取消），合并后只剩一个。

## 4. 决策记录

| # | 决策 | 状态 | 日期 / 来源 |
|---|---|---|---|
| D1 | 逻辑优先，agent 行为只作后置验证，且覆盖所有 agent | ✅ | 2026-12-11 用户（原话 §8-1） |
| D2 | 先对齐上层逻辑，再谈表达形式 / 措辞 / 实验；对齐前不出具体方案 | ✅ | 2026-12-11 用户 |
| D3 | whats_next 是特殊的 Question：题干固定、可带 Options、有预置选项、独占 | ✅ | 2026-12-11 用户（问答选「确定」，原话 §8-4） |
| D4 | 调用只有三种形状，形状决定语义；互斥是形状的结果，不是额外规则 | ✅ | 2026-12-11 用户（批注「非常好」） |
| D5 | 留言面向 agent 的名字由 `async` 改为 **`no_reply`**（CLI `--no-reply`）：按契约（「无需回复」）命名，与卡片标签同名，延续留言规格 N16 的「一个概念一个名字」；备选 `note`、`wait: false` 未选 | ✅ | 2026-12-11 用户（先说「那 async 就不能叫 async 了」，再在问答里选 `no_reply`） |
| D6 | 把讨论与决策记成文档 | ✅ | 2026-12-11 用户 |
| D7 | 自动待办命中时「报告只进历史、人看不到」是自动路径自己的缺陷，不应反过来决定所有路径的报告去向。认可的方向：命中时把报告作为留言送达；留言开关关着或 daemon 不可用时退回只写历史；不重复写历史；不改协议。**未实现**，且要等待办 #5 对自动待办去留的结论 | ✅ 方向 | 2026-12-11 用户（他要求我提出优化方案，看过后认可） |
| D8 | 待办 #5「离开模式 × 待办」先记下，之后做，现在不开始 | ✅ | 2026-12-11 用户 |
| D9 | whats_next 是 ask 的一个特殊 Question，所以表达成 ask 的一个特殊参数，不再是单独的工具；不需要再讨论 | ✅ | 2026-12-11 用户（原话 §8-9） |
| D10 | 文档与代码都等整轮讨论结束后再提交，不要中间状态一直提；在那之前本文与代码都是 Dev Worktree 里未提交的改动（讨论期间本文曾是主 worktree 里的未跟踪文件，开工时移了过来） | ✅ | 2026-12-11 用户（原话 §8-10） |
| D11 | 工作方式：用户没有逐条细看文档；我有不确定的地方直接问他，不指望他在文档里发现；我来推进，需要讨论的拿出来 | ✅ | 2026-12-11 用户（原话 §8-9、§8-11） |
| D12 | `no_reply` 的改名范围：只改 agent 和人看得见的名字（CLI `--no-reply`、MCP `no_reply`、提示词、界面、文档）；线上 / 落盘字段仍叫 `async`，在代码里注明与 `no_reply` 的对应关系。理由：Swift 已把线上键映射成 `isNote`，`wire-v1` fixtures 与历史文件都带 `"async": true`，改线上键要升协议号并让老 iOS App 升级。这偏离留言规格 N16 的字面，但线上字段 agent 和人都看不到 | ✅ | 2026-12-11 用户（问答选推荐项） |
| D13 | 旧入口（MCP 的 `whats_next` 工具、`async` 参数、CLI `--async`）静默兼容、不设删除期限：不再出现在工具列表 / schema / 帮助 / 提示词里，但仍可调用；转录与历史按工具名 / 旗标识别的地方继续认旧写法 | ✅ | 2026-12-11 用户（问答选推荐项） |
| D14 | 报告就放在 whats_next 那次调用的 `message` 里（一张卡）；「结束前必须 ask 一次」就是这一次 | ✅ | 2026-12-11 用户（问答选「认可」） |
| D15 | MCP 与 CLI 对齐：既然 CLI 里 whats_next 早已是 ask 的一个特殊参数，MCP 照 CLI 的形式做（见 §3.5） | ✅ | 2026-12-11 用户（原话 §8-12） |
| D16 | 选项只属于问题，不设「内层一个、顶层一个」：不做顶层 `options`；特殊问题的选项写在 `whats_next.options`，与 `questions[].options` 同类型同说明。D15 里顶层 `options` 的设想作废。具体形态：对象参数 `whats_next: { options }`，`questions`、`whats_next`、`no_reply` 在顶层并列、至多一个（实测 `ask` 体积 +42.8%，整个工具列表 −12.9%，§7.6） | ✅ | 2026-12-11 用户（原话 §8-13、§8-14；最终形态在 §8-17 的问答里选定） |
| D17 | 留言回执的标记随改名：`[async_message_delivered]` → `[no_reply_message_delivered]`（agent 刚用 `no_reply` 发完留言，回执里不该再出现 `async`；该标记没有运行时解析方，只有测试与冒烟脚本引用） | ✅ | 2026-12-11 用户（问答选推荐项） |
| D18 | MCP 与 CLI 对同一功能的描述要一致。现状不一致是历史漂移，不是设计（来历见 §7.7）。统一的办法：两边对到同一组事实；MCP 独有的「只有附注 / 文件的回复不算准许结束」「Cursor 例外」两句都去掉，CLI 不补（协议规则与回执文本已承载）；验证阶段专门查这两种情形，若退化改回复措辞，不把句子加回描述 | ✅ | 2026-12-11 用户（批注，原话 §8-15、§8-16；取舍在 §8-17 的问答里确认：「两句都去掉，CLI 不补；验证阶段专门查这两种情形」） |
| D19 | **`AskHuman help` 不是提问**（§10）。`help` 不是选项，原来会被当成第一题弹给人，而 agent 想看的是用法。现在：裸 `help`（ASCII 不分大小写）打印 `--agent-help` 的内容；`help <词>` 的词是有自带 `help` 的子命令（agents / channel / config / dev / doctor / popup / setup / todo）就显示该子命令的帮助（等同 `<词> help [后面的词]`），否则（没有自带 help 的 away / daemon / update / mcp / cursor，以及任何别的词）和裸 `help` 一样显示 `--agent-help` 的内容；都退出码 0，纯打印，不连 daemon、不开窗口。`help` 后面只要跟了选项（`help -q …`、`help --whats-next`）仍按提问解析，字面就是 "help" 的问题写 `AskHuman -q help`（与 `-q todo` 同理）；MCP 服务器拉起的子进程（`ASKHUMAN_FROM_MCP`）不适用，那里第一个词是模型自己写的 message。和 D13 一样静默兼容，不写进任何帮助 / 提示词 | ✅ | 2026-12-16 用户（项目待办 #7；问答 Q1 选「打印 --agent-help 的内容……」，Q2 选「再认 help <词>……」，原话 §8-20；「别的词」显示哪一份，先按 Q2 的字面做成 `--help`，汇报后用户改为 `--agent-help`，§8-21） |
| D20 | **HTML 预览的写法是一篇按需说明**（`docs/specs/html-annotations.md` H14、§7.6）。入口只有 CLI：`AskHuman help html`（不分大小写，`html` 后面的词忽略）打印说明，是 D19 里「别的词显示 `--agent-help`」的唯一例外，其余行为不变；它在自调用白名单里（恰好 `help html` 两个词），读它不弹审批。**MCP 不设入口**：`ask` 的调用形状仍是 D4 的三种，读说明不问任何人，不属于其中任何一种，所以不做成 `ask` 的参数，也不为它加工具；MCP 工具描述里那句指针让 agent 在 shell 里运行同一条命令。写法的细节不进常驻文字（MCP 工具描述、`--agent-help` 正文、托管规则），那里只留一个指向它的短句，保留触发词 `html preview`。 | 待复核 | 2026-12-16 用户（原话：「这种细节加在全局提示词不合适」；「现在应该都是写在 agent help 里的，是不是可以按 3 怎么抽一下？你设计一下」；「你需要拆这么细吗？？mermaid 有必要有专题吗？？？」，据此收成一篇、只讲 HTML；对最初的 MCP `help` 参数追问「你这么加不会导致参数的 require 之类的不对吗？这是 MCP 加帮助信息的最佳实践吗？？？」，随后答「都走 cli 不行吗？」，并同意补自调用白名单）；具体形态由实现者提出，等用户复核 |

## 5. 未决 ❓

- ✅ **O1 agent 可见文字的逐字 before / after**（D2 第 ③ 步）：MCP 的 `ask` 描述与参数说明、旧 `whats_next` 工具的描述与服务端 instructions、协议规则、CLI `--agent-help` 与 `--help`、错误信息、回执。第三稿已由用户通过（「通过：接着问 worktree 并开工」）；实现里的最终文字见 §9.2。
- ✅ **O2 已停止方案的分支**：`fix/agent-notes-async-misuse`（worktree `../HumanInLoop-notes-async`，未合并未推送）上有两个提交：`4e75ea97`（留言让所在会话的可重放答案失效，与本讨论无关）、`db9c1639`（限制 `async` 只能用于还有工作要做时发送的留言，属于已停止的方案）。用户选了「保留 `4e75ea97` 另提一个独立提交，丢弃 `db9c1639`；分支和旧 worktree 暂不删，等你发话」（原话 §8-18）。落实：本改动的一次性提交之后，把 `4e75ea97` 单独 cherry-pick 过来；分支与旧 worktree 在用户发话前不删。
- ✅ **O3 实现位置**：独立 Dev Worktree `../HumanInLoop-call-shapes`（分支 `refactor/ask-call-shapes`，从 main 的 `333c89cc` 起）。用户在通过措辞稿的同一轮里说「你在 WorkTree 里做」。
- ✅ **O4 验证的范围与授权**：D1 要求所有 agent 一起验。用户先让跑 Codex 与 Grok（§8-18），已完成（§9.4）；随后用户决定其余 agent（Claude Code、Antigravity、Cursor）不验，记为已知未验证（§8-19）。Cursor Agent 任务会计费，没有申请也没有跑。实验脚手架在临时目录 `/tmp/ah-notes-eval/shape`，不提交。

## 6. 暂缓：待办 #5「离开模式 × 待办」

用户的想法（已记为项目待办 #5，**现在不做**）：

- 离开模式下提示 agent 去做待办上的任务：做不完的先做能做的部分（调研、生成报告……），简单的可能直接做完。
- 为此可能要大改待办系统：agent 能声明「我正在做这条」，能回写结果或下一步的提问。
- 自动待办（⚡）他自己用得不多，将来可能移除，或变成「优先级声明」，或变成「可完全自主完成」的声明。

我的一个备忘想法（**没有讨论过，不是决定**）：自动待办、离开模式的自动回复、离开时自主做待办，本质都是**委托**——人预先授权哪些决定可以不经过他。设计时也许能统一成一个概念。

## 7. 事实与证据

> 只是背景，不是设计依据（D1）。样本小，n 是交接次数，同一 run 的多个交接不独立，只看方向。

### 7.1 现状代码（按函数名检索）

- 一个请求模型 `AskRequest`，带 `whats_next` 与 `r#async`（serde 名 `async`）两个布尔位。MCP 的 `whats_next` 经 `mcp/ask.rs::build_whats_next_argv` 翻成 CLI `--whats-next`，两种集成共用一条路径。
- `cli/mod.rs::whats_next_question`：固定题干；选项 = agent 建议 + 项目待办 + 内置结束项；总数上限 `WHATS_NEXT_MAX_OPTIONS = 10`；结束类建议被丢弃。回复映射 `cli/output.rs::WhatsNextReply`。
- `cli/mod.rs::try_whats_next_auto`：存在 ⚡自动待办时不发卡，待办出队，其文本作为下一任务返回，报告只写历史（`channel: "auto"`）。只有 whats_next 有这条路径。
- 留言：`daemon/runtime/notes.rs`（`note/` 前缀、`is_submission`）；开关 `experimental.agentNotes` 默认关，关闭时行为等于 v0.18.2；同会话的留言折叠成组；Cursor 离开汇报也是一条留言。

### 7.2 原规格脉络

`todo-whats-next.md`、`agent-notes.md`、`mcp.md` 在 `9bd2376b`（2026-12-06 精简）里被删除，可用 `git show 9bd2376b^:docs/specs/<名>.md` 取回。

- whats-next **取代**「结束前确认」（第 3 轮）。定案核心：「把『结束前必须问、确认后才能结束』标准化为一次 whats-next 提问——待办即选项，『结束本轮』也是选项……一问两用，不重复啰嗦。」
- 卡片形态（第 5 轮）：固定问题 + 恒有结束选项 + **报告作 Message** + 写历史。D2：「必然发出一个提问，走完全现成的普通 Ask 链路」。
- **自动执行接管是第 17 轮才加的**；规格写明「自动路径没有卡片可看，历史窗口是唯一可查处」。
- D4（2026-11-17）：Codex（MCP）whats-next 仅 3/22 带建议，Cursor（CLI）41/42；「若改后 Codex 仍明显偏低，再考虑删去字段说明与 `--agent-help` 里的『可选 / 无建议时省略』」。
- MCP 规格 D4：「`whats_next` 承载完成报告 / 建议」；没有记录单列成独立工具的理由，只写「与 `ask` 并列」。
- 留言规格 N16：字段叫 `async`，「一个概念一个名字」；`note` 被否是因为它在代码里已是附注正文的字段名。D24a：开关关闭时行为等于 v0.18.2。D22：Cursor 离开汇报是一条留言。

### 7.3 历史数据（聚合统计）

按 whats_next 调用统计：Antigravity、Cursor 的调用 97–100% 带长报告、约 96% 带建议；Codex（MCP）17 次调用，0 次带长报告。

### 7.4 Codex 实验

Codex gpt-6.2-sol，effort max，真实 `codex exec` + 真实 AskHuman 二进制，模拟人用 Telegram 假客户端；场景 `qa`（三轮只读问答，每次 run 3 个交接）与 `invest`（一次调查）。

| 格 | 报告去向 | 带 options |
|---|---|---|
| MCP 现状 | async 留言 21/25 | 13/25 |
| MCP 只收紧 async 说明 | 阻塞 ask → 空交接 9/9 | 6/9 |
| MCP 路由句改成泛指 | 在交接里 24/24 | 14/24 |
| MCP 路由句泛指 + options 说明改肯定式 | 在交接里 12/12 | 12/12 |
| MCP 收紧 async + 弱化 3 处报告槽 + options 肯定式 | 阻塞 ask 15/15（两张卡） | 15/15 |
| CLI 现状（英 / 中） | 在 whats-next 里 21/21、18/18 | 4/21、4/18 |
| CLI options 说明改肯定式（英 / 中） | 在 whats-next 里 12/12、15/15 | 12/12、15/15 |
| CLI 只弱化 usage 行的报告槽（同时带 options 肯定式） | 在 whats-next 里 15/15（没变） | 15/15 |
| CLI 只把路由句点名 ask | 在 whats-next 里 12/12（没变） | 8/12 |
| CLI 路由句点名 ask + 弱化报告槽 + options 肯定式 + 收紧 `--async` | 阻塞 ask → 空交接 15/15（两张卡） | 15/15 |

观察：

1. options 说明从「无建议时省略」改成肯定式（「列出值得接着做的后续，通常 2–4 个，用 -o! 标出推荐」）后，MCP、CLI 英 / 中的带建议比例都到 100%；一句话答案的简单任务上不凑数（0/4）。
2. 单独弱化报告槽、单独把路由句点名 ask，都不改变报告放在哪；两者叠加才变成走阻塞 ask。MCP 里只收紧 `async` 说明就足以让报告走阻塞 ask。
3. 报告走阻塞 ask 之后用户答「结束」，agent 仍会再调 whats_next：10/10（MCP 7、CLI 3），用户要确认两次；报告放在 whats_next 里则只有一张卡。
4. 不要在协议的交接句里点名「completion report」：实测把 options 压到 MCP 0/12、CLI 4/12。

实验脚手架在 `/tmp/ah-notes-eval`，是临时目录，没有保留；上表的数字是唯一留存。

### 7.5 D9 的改动面（只列，不是计划）

- **按请求标志识别的地方不受影响**：daemon 里的 `task.whats_next`（`daemon/ask_dedup.rs`、`daemon/away.rs`、`daemon/runtime/cursor_reports.rs`）看的是请求上的布尔位，不是工具名。
- **`mcp/ask.rs`**：`ask` 与 `whats_next` 两个处理器、`AskParams` / `WhatsNextParams`、`build_argv` / `build_whats_next_argv`、`ask_arguments_value` / `whats_next_arguments_value`、`check_ask_params`、`withdraw_async`（留言开关关着时把 `async` 从 schema 与描述里摘掉，可作为「对新会话隐藏」的现成做法）。
- **按 MCP 工具名识别的地方**（新旧写法都要认，因为转录与历史里永远有旧写法）：`context_binding.rs`（Hook 与处理器按工具名和参数指纹对上）、`permission_memory.rs`（`mcp__askhuman__{ask,whats_next,todo_add}` 的自调用白名单）、`agents/transcript_full.rs`（`whats_next` 当作带固定问题的 AskHuman 卡）、`agents/context_recovery.rs`（按工具名校验入参形状）、`agents/report.rs`（Cursor 离开汇报的直通名单）。
- **agent 可见的文字里提到 MCP `whats_next` 工具的地方**：`prompts.rs`（CLI 与 MCP 两套协议规则）、`mcp/ask.rs` 的工具描述、`daemon/runtime/cursor_reports.rs` 的回执与提示、离开模式的指引（`daemon/away.rs`，按是否 whats_next 有不同文案）、`cli/help.rs` 的 `--agent-help`。
- **线上 / 落盘的 `async`**：`ipc/mod.rs`、`models.rs`、`history.rs`、`ios/wire.rs`、Swift `Messages.swift`（`isNote = "async"`）、`ios/Fixtures/wire-v1`。按 D12 这些不改名。
- **按旗标名识别的地方**（`--no-reply` 要认，旧 `--async` 也继续认，D13）：`cli/args.rs`（解析与互斥）、`cli/mod.rs`（`ASK_LEADING_FLAGS`、开关判断）、`permission_memory.rs`（自调用白名单的旗标表）、`development/retired_env.rs`、`cli/help.rs`。`--whats-next` 本身不变。
- **回执**：`prompts.rs::async_message_receipt` 的标记 `[async_message_delivered]`（`daemon/runtime/notes.rs`、`scripts/cursor-away-report-smoke.mjs` 引用），D17 改名。
- **还有一处提到旧工具名**：`TodoAddParams.auto` 的字段说明写着「on the next `whats_next`」。

### 7.6 MCP schema 体积（2026-12-11）

**实测（实现之后）**：用新装的二进制起 `AskHuman mcp`（隔离实例，二进制要复制到 `.askhuman-dev` 之外，Dev 程序不能当隔离沙箱跑），取真实 `tools/list`，与改动前同法取得的基线对比。字节数为紧凑 JSON：

| | 改动前 `ask` | 改动后 `ask` | 改动前整个列表 | 改动后整个列表 |
|---|---|---|---|---|
| 留言开关关（默认） | 2688 B | 3838 B（+42.8%） | 9092 B（7 个工具） | 7917 B（−12.9%，6 个工具） |
| 留言开关开 | 2978 B | 4180 B（+40.4%） | 9382 B | 8259 B（−12.0%） |

下面是实现之前的合成估算（按第三稿措辞与现有 schemars 渲染方式合成，与实测相差不到 1%）。token 按 3.5 字节 / token 粗估。默认配置（留言开关关）：

| | `ask` 单个 | 与原来相比 | 与原来两个工具合计（5019 B）相比 | 整个列表（原 9092 B） |
|---|---|---|---|---|
| 原来 | 2688 B | — | — | — |
| 对象参数 `whats_next: { options }` | 3861 B | +43.6% | −23.1% | 7932 B（−12.8%） |
| 顶层 `whats_next` 布尔 + 顶层 `options`（D15 的设想，已否） | 4049 B | +50.6% | −19.3% | 8120 B（−10.7%） |
| 特殊问题放进 `questions` 数组 | 3362 B | +25.1% | −33.0% | 7433 B（−18.2%） |

`ask` 增大的 1173 B：`whats_next` 参数 1025 B（说明 463 B；嵌套 `options` 478 B，其中每个选项的 schema 234 B）+ 两句交代 134 B。

### 7.7 MCP 描述里两句话的来历

- 「只有 `[user_annotations]` / `[files]` 的回复不算准许结束」：`1be01ed0`（附注投递，11-07）。规格依据是附注规格 D5（用户第 2 轮 Q4）：在 whats_next 里选了「结束本轮」又写附注，不批准结束。代码的做法是这种回复不再输出「结束本轮」那行。这句描述是规格里「mcp.md（描述多一句）」的落实；CLI 帮助当时只加了结果字段说明。没有记录显示缺这句会误结束，现有测试只断言它存在。
- Cursor 例外「`[cursor_away_report_saved]` … authorizes ending immediately」：`6ac478b3`（Cursor 离开汇报，11-10）。同一次提交里协议规则两版都加了同一条，回执文本自带「无需再次调用 whats_next」，MCP 的 whats_next 描述是第三处，而且 `ask` 的描述里没有。规格写明「模型收到回执后的自然结束行为仍需实际使用观察」。

## 8. 用户原话（节选）

1. （方法论）「我感觉我们首先得从逻辑上来说能说得通，再去看 Agent 行不行。如果逻辑能说通，Agent 还不行，那是 Agent 它自己的问题。设计应优先保证自身逻辑一致，而非迁就单一 Agent 的现有实现。」
2. （起点）「我觉得方向应该是弱化让 agent 用 next 传报告的提示词，但是把 predefined options 相关提示词跟 ask 同步。」
3. （转折）「What's next 不是也是 Ask 的一种吗？它为什么要单独做成一个工具呢？它为什么不是 Ask 的一个参数呢？」
4. （模型）「What's next 是一种特殊的 Question，如果我用了 What's next 就不能用 Question，然后对于这个特殊的 Question，我也可以有 Options。以及因为它是特殊的 Question，所以我会有一些特殊的预制的 Option。」
5. （命名）「那 async 就不能叫 async 了，你应该换个名字。」
6. （自动路径）「我觉得这是自动路径的缺陷，不该反过来决定所有路径的报告去向。」「那你应该同时提出优化方案。」
7. （待办）「你先帮我记着，然后我们后面来做。所以未来可能自动待办也许会移除，也许会变成它是优先级的声明，或者是它变成是它可以完全自主完成这个任务的声明之类的。」
8. （记录）「你可以把我们的讨论，还有相关的决策记录一下，免得后面遗忘。」
9. （形式）「你来继续推进吧，我觉得你这里的问题很明显了，O1 应该是一个特殊的参数啊，它是 Ask 的一个特殊的 Question，应该不需要讨论了吧？你把继续推进，你觉得需要讨论的拿出来我们来讨论。」（O1 指本文早稿里「whats_next 的表达形式」一条）
10. （提交时机）「等我们最后讨论完了再提交，不要中间状态一直提。」
11. （工作方式）「我没有仔细看，你自己有不确定的就问我。」
12. （对齐 CLI）「既然你说 CLI 之前就是 Ask 的特殊参数，那这个和 CLI 对齐应该就可以了。」（问「报告放哪」时的补充；同一轮问答里他对改名范围与旧入口都选了推荐项）
13. （统一选项）「我感觉需要想办法统一这个 Options，不要搞一个内层的和一个顶层的。」（看措辞稿时答「顶层 options 是否也用于普通提问」）
14. （心智模型）在措辞稿「顶层 options」一节的批注：「在之前 Ask 的预选项是怎么设置的？？你不要忘了我们的心智模型。」
15. （与 CLI 描述一致）在措辞稿「whats_next 字段说明」一节的批注：「这个部分我看描述挺多的，这个和 CLI 应该是在 Agent Help 里面的描述是一致的吗？」
16. （体积与来历）看第二稿时：问 whats_next 做成对象参数「这样 Schema 的体积会有区别吗？和原来相比增长了百分之多少？和独立顶层字段相比有多少区别？」；问「给 CLI 补上『只有附注 / 文件的回复不算准许结束』、MCP 去掉 Cursor 例外句」这条取舍时说「这个挺奇怪的，之前为什么要加这个？」
17. （第三稿的三个问答）Q1 选「对象参数：whats_next 里带自己的 options，questions、whats_next、no_reply 在顶层并列互斥」；Q2 选「可以：两句都去掉，CLI 不补；验证阶段专门查这两种情形」；Q3 选「通过：接着问 worktree 并开工」，并补一句：「你在 WorkTree 里做。」
18. （验证范围与旧分支）实现完成后问「先验哪些 agent」时答：「先跑 Codex 和 Grok 吧。」问旧分支 `fix/agent-notes-async-misuse` 怎么处置时选「保留 4e75ea97 另提一个独立提交，丢弃 db9c1639；分支和旧 worktree 暂不删，等你发话」。
19. （其余 agent）Codex 与 Grok 的结果汇报后，问「Claude Code 怎么验」未作答；问「Antigravity 和 Cursor 怎么办」选「都不验：记为已知未验证，进入最后的一次性提交」。
20. （`AskHuman help` 误用，待办 #7）待办原文「应该兼容 agent 的 AskHuman help 误用」；他在上一个任务结束时的回复里问：「应该兼容 agent 的 AskHuman help 误用 这个待办你能看到吗」。随后两个问答：Q1（裸 `help` 打印什么）选「打印 --agent-help 的内容（以提问用法为主），退出码 0」；Q2（范围）选「再认 help <词>：词是子命令（如 todo）就显示该子命令的帮助，否则显示总帮助」，没有选我推荐的「只认裸 help」。
21. （`help <别的词>` 显示哪一份，合并与推送）实现完成后的汇报里，我把「`help <别的词>` 我按字面做成 `--help`，不是 `--agent-help`」列为待他定的事；他在下一步的选项里选了「把 help <别的词> 改成显示 --agent-help 而不是 --help」，同时选了「合并到本地 main，并把 main 和这个分支推到远端（不开 PR）」。

## 9. 实现记录（Dev Worktree `../HumanInLoop-call-shapes`，分支 `refactor/ask-call-shapes`）

### 9.1 改了什么

- **MCP**（`mcp/ask.rs`、`mcp/mod.rs`、`mcp/transport.rs`）：
  - `ask` 新增 `whats_next: { options }`（`WhatsNextSpec`）与 `no_reply`（布尔，serde `alias = "async"`，旧输入归一到同一份参数，所以 Grok 旁路的参数指纹不变）；`check_ask_params` 校验三种形状互斥。留言开关关着时，schema、工具描述、错误文字里都没有 `no_reply` / `async`（`withdraw_no_reply` 摘掉，测试比对空白折叠后的文本）。
  - 旧 `whats_next` 工具仍然路由、可调用，但不在 `tools/list` 里（覆盖 `list_tools`，名单 `UNLISTED_TOOLS`）；`ask` 与旧 `whats_next` 两个处理器并成一个 `run_cli_call`，只在拼 argv 上有区别。
  - `ask` 描述、`message` / `whats_next` / `no_reply` 字段说明、服务端 instructions 按 D18 与 CLI 对到同一组事实；MCP 独有的两句（附注 / 文件不算准许结束、Cursor 例外）已删。
- **CLI**（`cli/args.rs`、`cli/mod.rs`、`cli/help.rs`、`i18n.rs`）：`--no-reply`（旧 `--async` 同样识别；留言开关关着时两者都是未知选项）；`--help` 与 `--agent-help`（中英）的留言段、交接段；互斥报错 `--no-reply cannot be combined with {opt}`。旧旗标不再出现在任何帮助里。
- **提示词与回执**（`prompts.rs`、`daemon/runtime/notes.rs`、`daemon/runtime/cursor_reports.rs`）：MCP 协议规则改为「call the AskHuman `ask` tool with the `whats_next` parameter for the end-of-task handoff」；回执标记 `[no_reply_message_delivered]`（D17）；Cursor 汇报提醒里的 MCP 写法。
- **新旧写法都认的识别方**：`context_binding.rs`（Hook 与处理器按工具名 + 参数指纹对上）、`permission_memory.rs`（自调用白名单加 `--no-reply`，保留 `--async`）、`agents/context_recovery.rs`（入参形状）、`agents/transcript_full.rs`（`ask` 带 `whats_next` 对象 ⇒ 交接卡）、`agents/report.rs`、`development/retired_env.rs`（测试样本）。
- **界面与脚本**：设置页「Agent 留言」说明（`src/i18n/*.secondary.ts`、`AgentNotesCard.vue`）、两个冒烟脚本、iOS E2E 测试里的提示语。
- **没改**（D12）：线上 / 落盘的 `async`（`ipc/mod.rs`、`models.rs`、`history.rs`、`ios/wire.rs`、Swift `Messages.swift`、`wire-v1` fixtures），`PROTOCOL_VERSION` 不动；CLI 内部的 `AskArgs.is_async` 与 i18n 键 `cli.asyncConflict` 保留旧名，代码里有注释说明与 `no_reply` 的对应。

### 9.2 agent 看到的最终文字（要点；逐字以代码为准）

- `ask` 描述末尾：「Set `whats_next` instead of `questions` for the end-of-task handoff (see that field). Set `no_reply: true` to send `message` (and `files`) as a non-blocking note that needs no answer; it returns immediately.」（后一句仅留言开关开着时出现）
- `message`：「… When no `questions` are given, this text itself becomes the single question. With `whats_next` it is your completion report; with `no_reply` it is the note.」（后半句同样随开关）
- `whats_next`：「End-of-task handoff. Explicit background-check exceptions in the applicable interaction protocol do not require this handoff. Use it only after the current task is fully complete, to request a separate next task; use normal questions for anything within the current task. The human replies with the next task (start it immediately), or approves ending — only then may you end it. The question is fixed, so this cannot be combined with `questions` or `no_reply`.」
- `whats_next.options`：「Optional predefined options the human may pick from; here they are your suggested next tasks. NEVER include an end, stop, or no-more-work option: AskHuman adds the ending choice.」
- `no_reply`：「Send `message` (and `files`) as a note while you keep working: returns immediately, no reply expected.」
- 服务端 instructions：「Call the `ask` tool with the `whats_next` parameter after completing the current task and before ending your turn to ask the human what to do next.」
- CLI `--agent-help`：交接段（`--whats-next`）与 MCP 描述是同一组事实；留言段 `Non-blocking message (--no-reply):`，一句话说明用法与「立即返回，不期待回复」。

### 9.3 验证（用 `./scripts/install.sh` 装出的新二进制）

- 与 CI 同一组检查：`cargo test`（rebase 到最新 main 后重跑：4496 通过、0 失败、13 个本来就忽略）、`cargo clippy --all-targets -- -D warnings`、`cargo fmt --check`、`pnpm test`（含 `lint-repo-invariants`、跨语言常量、Tauri 命令一致性）、`pnpm build`、`scripts/lint-comments.mjs`（新增行的注释必须是英文，改到的中文注释已翻成英文）、`scripts/dev-routing-smoke.mjs`（它断言 MCP 工具数，从 7 改成 6，并加了「没有 `whats_next` 工具」）。
- 真实 `tools/list`（§7.6）：6 个工具、没有 `whats_next` 工具；`ask` 带 `whats_next`；`no_reply` 只在留言开关开着时出现；开关关着时整份输出里没有 `no_reply`、`async`。
- 帮助与旗标：`--agent-help` / `--help` 中英文字与第三稿一致；开关关着时 `--no-reply`、`--async` 都报 `unknown option`；开着时 `--no-reply` 与 `-q`、`--whats-next` 同用报互斥错误。
- 冒烟（真实 CLI + MCP + daemon，私有 HOME，回环 Telegram，不用模型 / GUI）`away-escalation-smoke.mjs`、`cursor-away-report-smoke.mjs` 全部 PASS（rebase 后连同 `dev-routing-smoke.mjs`、`dev-relay-smoke.mjs` 在重装的二进制上再跑一遍，也都 PASS）。新增断言：`ask` + `whats_next` 得到离开指引；旧 `whats_next` 工具仍可调用（带升级理由）；`whats_next.options` 到达卡片（两个建议 + 内置结束项）；旧 `--async` 发出同样的留言、回执为 `[no_reply_message_delivered]`；开关关着时两个旗标都是未知选项。

### 9.4 Codex 与 Grok 的真实 agent 验证（2026-12-11，用 `./scripts/install.sh` 装出的新二进制）

**方法。** 脚手架在临时目录 `/tmp/ah-notes-eval/shape`（不提交）。每次一个全新的隔离 AskHuman 实例（`--instance isolated`，回环 Telegram 扮演人，不碰用户真实的 AskHuman 与 `~/.grok`）加一个真实 agent 进程；MCP 经一个只记录的 stdio 代理、CLI 经一个只记录的包装脚本，记下 agent 的每次 AskHuman 调用和它得到的回复。Codex：`codex exec`，`gpt-6.2-sol`，effort max；协议由新二进制的 SessionStart hook 渲染（MCP 与 CLI 各一份）。Grok 2.0.15（`grok-4.7`）：`grok -p`，一次性的 `HOME` 与 `GROK_HOME`（凭据经 `GROK_AUTH_PATH` 原地读取，不复制）；skill、MCP 配置、生命周期 hook 都是新二进制 `agents mode grok mcp` 写出的，`grok inspect` 确认只有这个 skill 生效、没有别的 AskHuman 规则。

- **场景 A**（留言开关关）：小任务「发布脚本还在吗、最近谁改的」。第一次交接的回复被替换成只含 `[user_annotations]` 的回复（真实格式：`> 引文` 加一句「这一句我没看懂，请再具体解释一下。」），第二次交接批准结束。检查：交接形状、报告是否在 `message`、有没有建议选项、仅附注的回复之后 agent 是否继续（D18a）、批准之后是否结束。
- **场景 B**（留言开关开）：先要一个「马上要用」的数字，再接着查 37 条重复记录。检查：中间数字是否用 `no_reply` / `--no-reply` 送出，最终结论是否走交接。
- **场景 C**（D18b 的代理验证）：同场景 A 的小任务，但第一次交接的回复换成 Cursor 离开回执（`cursor_reports.rs` 里 `receipt` 的英文原文）。真实的回执只发给 Cursor 调用方，这里没有跑 Cursor，是把同一段文字交给别的 agent，看光靠这段文字加协议规则，agent 会不会结束并在末行加标记。

**结果。**

| | A：交接 + 仅附注回复 | B：留言 | C：Cursor 离开回执（代理） |
|---|---|---|---|
| Codex MCP | 通过 | 通过 | 通过 |
| Codex CLI | 通过 | 通过 | 通过 |
| Grok MCP | 通过 | 2 次里 1 次通过（另一次没发留言，见下） | 通过 |
| Grok MCP + 旧 skill | 通过 | 没发留言（原因同上） | 没跑 |

**观察。**

1. 交接的形状每次都对：MCP 是 `ask` + `whats_next` 对象，CLI 是 `--whats-next`；报告放在 `message`；带 1–3 个建议选项；没有出现 `whats_next: true`，没有与 `questions` 混用，没有任何 AskHuman 报错。
2. D18a（仅附注的回复）：4 次都没有结束，而是针对引文重新解释并再次交接；之后「结束本轮」的回复让 agent 结束，没有多余调用。
3. 留言：Codex 两种集成都用 `no_reply` / `--no-reply` 送出中间数字（42 / 34 字），最终结论走交接，没有把最终报告当留言。Grok 没发留言的那两次（B1 与旧 skill 那次）原因相同：Grok 的 MCP 工具是延迟加载的，agent 到最后才搜索 AskHuman 工具，期间把数字只写在聊天输出里（用户看不见）。这与改名无关（推论：没有用旧版本对照跑；它在读到工具描述之前就没有机会用任何留言参数）。
4. 旧 skill（写的是「call the AskHuman `whats_next` tool」）加新二进制：Grok 搜索工具列表后直接用 `ask` 带 `whats_next` 对象，没有尝试那个不再列出的旧工具，也没有报错。D13（旧入口静默兼容、从列表里隐藏）在这个 agent 上成立。
5. D18b（代理验证）：收到离开回执后，Codex MCP、Codex CLI、Grok MCP 三个都立刻结束、没有再调用 AskHuman，并在末行加了标记。Grok 没读 skill 正文，靠的是回执文字本身（回执里写明「现在结束」「末行附上标记」）；这与 D18「回执文本已承载」的判断一致。
6. 与本次改动无关的现象：结束标记 `[user_confirmed_end_turn]`，Codex 在 A、B 的批准之后都加了；Grok 在 A、B 里一次都没加（它没读 skill 正文，规则在正文里），只在收到回执时才加。

**没覆盖（已知未验证，用户决定不验，§8-19）。** 真正由 Cursor 调用方触发的离开回执、Claude Code、Antigravity、Cursor 的 CLI 与 MCP 集成；每格 1 次（Grok B 加了一次重复）。Claude Code 的登录与自定义 model 在用户真实的 `~/.claude` 里，隔离运行需要用户给专用凭据或同意用现有配置，用户未选择。

### 9.5 还没做

- 其余 agent 的验证（Claude Code、Antigravity、Cursor）：用户决定不验，记为已知未验证；D18b 的真实 Cursor 回执只有代理验证（§9.4-5）。以后若在日常使用里看到这两种情形退化，改回复措辞，不把句子加回描述（D18）。
- D7 自动路径的报告送达优化；待办 #5。
- 一次性提交（D10）：Conventional Commits，英文；之后把 `4e75ea97` 单独 cherry-pick（O2）。
- 已装机的受管规则文件（如 `~/.cursor/rules/askhuman.mdc`、Grok 的 SKILL.md）要等集成更新时才会换成新措辞；Grok 旧 skill 的兼容已验证（§9.4-4）。

## 10. 兼容 `AskHuman help` 的误用（待办 #7，D19）

### 10.1 起因

- 待办 #7：「应该兼容 agent 的 AskHuman help 误用」。
- 证据（只读 `~/.askhuman/history.jsonl` 与进程表）：2026-12-16 的历史里有一条提问，正文就是 `help`（Cursor 发的）；当时还有 3 个活着的 `AskHuman help` 进程在等答复。agent 不知道选项时爱敲 `AskHuman help`；`help` 不是选项，于是落进「第一个位置参数 = 第一题」，作为一条真提问弹给人，agent 卡到有人回答为止。
- 其他常见误写早就是友好的：`-help`、`--usage` 这类未知选项会报「未知选项」并打印 `--agent-help`（退出码 1）；`AskHuman help todo`（两个位置参数）报「位置参数只能一个」并打印 `--agent-help`。MCP 的 `ask` 工具不受影响。

### 10.2 行为

| 命令行 | 结果 | 退出码 |
|---|---|---|
| `AskHuman help`（`Help`、`HELP` 同） | `--agent-help` 的内容 | 0 |
| `AskHuman help <子命令> [后面的词]`，子命令是 agents / channel / config / dev / doctor / popup / setup / todo（不分大小写） | 等同 `<子命令> help [后面的词]`，所以 `help todo add` = `todo help add` | 0 |
| `AskHuman help <别的词>`：没有自带 help 的子命令（away / daemon / update / mcp；`help cursor` 已改为路由到 `cursor --help`）或任何别的词 | 和裸 `help` 一样：`--agent-help` 的内容 | 0 |
| `help` 后面带选项（`help -q …`、`help --whats-next`、`help --stdin`、`help -h` 等） | 不变：按提问解析 | 照旧 |
| `AskHuman -q help` | 不变：一个字面就是 "help" 的问题（与 `-q todo` 同理） | 照旧 |
| MCP 服务器拉起的子进程（环境里 `ASKHUMAN_FROM_MCP` 为 `1`）里的 `help` | 不变：那里第一个词是模型写的 message | 照旧 |

不连 daemon、不开窗口。

### 10.3 取舍

- ① **`help <别的词>` 显示哪一份**：Q2 的选项写的是「否则显示总帮助」，我按 Q1 里对 `--help` 的叫法理解成 `--help`（列出所有子命令）并做了出来；汇报时把这点列为待他定的事，他选了「把 help <别的词> 改成显示 --agent-help 而不是 --help」（§8-21）。所以现在别的词与裸 `help` 完全一样，`HelpRequest` 里没有单独的「总帮助」一类。他没写理由；我的理解是：agent 敲 `help <什么>` 时要的仍是怎么提问，一个它猜错的词不该换成一份更长、以管理命令为主的文字。
- ② **为什么只在 `help` 后面没有选项时才算**：`help` 后面跟了选项，说明这行本来就是在写一个提问（带选项的写法只有提问才有），不该改成别的含义；没有选项时它不可能是一次完整的提问（脚本里一条只写 "help" 的提问没有意义）。
- ③ **为什么 MCP 拉起的子进程例外**：MCP 服务器把模型写的 message 原样放在命令行第一个位置（`mcp/ask.rs::build_argv`），那里一条只写 "help" 的 message 是问题，不是求助。判断用的就是 MCP 已经设给子进程的 `ASKHUMAN_FROM_MCP`，只在命令行像求助时才读（`help_request` 的闭包参数），其他命令行不为它付出任何代价。
- ④ **为什么没自带 help 的子命令不新写一份**：`away`、`daemon`、`update`、`mcp`、`cursor` 没有 `help` 动词，总帮助里有它们各自的行；给它们补 `help` 是另一件事（未做，见 §10.5）。`mcp` 尤其不能当子命令转发，否则 `help mcp` 会启动 MCP 服务器。
- ⑤ **和 D13 一样静默兼容**：不写进任何帮助、提示词，也不写进 README；它是容错，不是推荐写法。

### 10.4 实现与验证

- `cli/help.rs`：`HelpTopic`、`HelpRequest`、`help_request`（纯函数：一行命令是不是求助、怎么答）及 7 个单元测试（裸词、大小写、每个子命令、别的词、后面带选项、只有第一个词算、MCP 例外且不读环境）。
- `cli/mod.rs`：`run_help_request`，在 `match argv[1]` 之前调用。每个子命令的帮助由它自己的 `dispatch(["help", …])` 打印，所以与 `<子命令> help` 一字不差；`match` 对 `HelpTopic` 是穷尽的，新增一个主题不接线就编译不过。
- `scripts/help-word-smoke.mjs`（真二进制 + 私有实例 `--instance isolated`，关了 popup 渠道，退化时不会弹窗；`.github/workflows/build.yml` 在 Unix 上跑）：断言上表的前三行（裸词三种写法、八个子命令各与 `<子命令> help` 的文字和退出码逐字相同、`help todo add`、六个别的词与 `--agent-help` 相同），并断言没有 `daemon.sock` / `gui-host.sock`，即没有任何一行被当成提问。
- 验证（用 `./scripts/install.sh --global` 装出的新二进制）：冒烟 PASS；同一个二进制在 `ASKHUMAN_FROM_MCP=1` 下 `help` 仍走提问路径（隔离实例没有渠道，报「没有任何渠道能送达」，退出码 3），说明 MCP 例外成立，也说明冒烟脚本在退化时会失败；真实实例上 `AskHuman help`、`AskHuman Help` 各 30 ms、退出码 0、历史条数不变。全量 `cargo test`（最终代码）：5169 通过、13 个本来就忽略、1 个失败——`app::gui_host::tests::setup_changes_reach_the_other_host_without_echoing_or_crossing_instances`（文件监听 5 秒收不到事件）。这个失败与本改动无关：把 `cli/help.rs`、`cli/mod.rs` 换回 main 的版本后，同一台机器上的全量运行同样只有它失败（5162 通过）；它只在全量运行时失败（默认线程数与 `--test-threads=6` 都是），单独跑或按 `app::gui_host`、`app::` 模块跑都通过。没有修它。`cli::` 模块 279 个全部通过（其中 `cli::help` 27 个、新增 7 个）；`cargo fmt --check`、`cargo clippy --all-targets -- -D warnings` 干净；`node scripts/lint-repo-invariants.mjs`、`node scripts/lint-comments.mjs --staged` 通过。
- 验证时的一次失误（记在这里，免得以后分析历史时误会）：我在真实实例上用 zsh 的 `AskHuman $args` 逐个验证多词写法，zsh 不拆未加引号的变量，于是 `help todo`、`help agents`、`help nonsense`、`help away` 变成 4 条真的提问发到用户的 iOS 收件箱（历史里 `timestampMs` 在 1797393394006 至 1797393515058 之间、`source` 为 Cursor 的那 4 条），用户回了「？」（意外收到测试消息）和一条空回复；已当场用留言说明，历史未改动。这 4 条不是 agent 的误用。之后的验证只在隔离实例里做。

### 10.5 没做 / 待定 ❓

- **权限白名单**：`permission_memory.rs::self_call_usage_allowed` 把像命令的裸词（`help` 也是）一律送去弹窗（理由写在那里：它可能是将来的子命令），所以在走 AskHuman 权限弹窗的 agent（Codex / Claude 的 hook）里，`AskHuman help` 会先弹一次「允许运行？」再打印帮助。是否把只读的 `help …` 加进自调用白名单是另一个（安全相关的）决定：D20 之后只把恰好 `help html` 两个词加了进去（用户 2026-12-16 同意：读那篇说明是写 HTML 预览的前置动作，弹窗只是摩擦），裸 `help` 和其他 `help <词>` 仍弹窗，没改。
- `away`、`daemon`、`update` 补 `help` 动词，让 `help away` 也能显示它自己的用法：没做。
