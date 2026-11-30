# 计划：留言分组——同一会话连续的几条留言，在一页里处理

> 需求：`docs/specs/agent-note-groups.md`（决策编号 G1–G9、H1–H17、C1–C4 均指其 §3；本计划的 P0–P5 对应需求 §8 的 ①②，与需求里的编号无关）。状态：2026-11-30 起草，**第 5 轮评审通过，开工**（G7）；开工后的偏差记在 §11。
> 工作方式：主工作树（`main`），每一期单独验收、单独提交（执行位置已由你在第 4 轮选定为主工作树）。
> 文件名、函数名是起草时读代码得出的；开工时以代码为准，差异记在文末「实施记录」。

## 1. 方案摘要（脱离需求文档也能读懂）

### 1.1 做什么

同一会话（同项目、同 Agent、同会话号）里还在列表中的留言有 ≥ 2 条时，列表里折成一行「留言 ×N」，点开是一页：N 张留言卡从旧到新排下来，每张下面一行安静的「↩ 回复这条」，点开才出输入框。发送键先管正在写的输入框（完成这条），再按一次才发整页。每条留言仍是自己的请求：Daemon、IPC、IM、历史都不知道有「组」；Rust 只改一处：主机的「当前请求」认组页上的全部成员（H17，P0 之后你同意改）。

### 1.2 架构：一个页面，N 个真实核心

今天一个请求 = 一个挂着的 `PopupView` + `usePopupCore`（草稿、附注、附件、提交都在核心里），没选中的隐藏。组页不合并它们，只把它们的卡摆到同一页里：

| 角色 | 是谁 | 做什么 |
|---|---|---|
| 外壳（锚） | 组里最早一条的 `PopupView` | 画标题栏、滚动容器、页脚、查找条、预览栏；在滚动容器里画一摞卡槽 |
| 成员 | 组里每一条（含锚自己）的核心 | 页面仍挂着、仍隐藏。它的卡（卡头、`MessageSection`、回复位、`AnnotationLayer`）用 `Teleport` 放进外壳的卡槽。Teleport 里的组件仍属于成员自己的组件树，`usePopupContext()` 取到的就是成员自己的上下文，草稿、附注、提交不用搬 |
| 组控制器 `useNoteGroup` | 住在 `PopupInboxView` 里，不属于任何成员 | 成员登记、回复位状态、发送整页、页脚文字、按键与粘贴路由、整页附注的合计与清单。锚换人时它不动 |
| 纯函数 `noteGroups.ts` | — | 决定谁和谁成组（H1），可单测 |

`PopupScope` 仍是每请求一份，`active` 仍只对外壳那一条为真（快捷键、查找、关窗这些窗口级的事仍只属于「当前显示的请求」）；新增 `scope.group` 告诉成员「你在组页上」。

**否决的做法**：

| 做法 | 否决原因 |
|---|---|
| 几条合成一个「虚拟请求」，一个核心、一个答案 | 附注、回复挂不回原来的那条（G1）；要重写提交与历史 |
| 把 `PopupView` 拆成「页」与「卡」两个组件，组页自己 `v-for` 摆几张卡 | 卡与页共享整套状态（草稿、附注、附件、提交中），拆开要重排三千多行 `usePopupCore` 的归属，风险远大于收益 |
| 新写一个「多回复」核心 | 要复制输入、粘贴、附注、草稿、唤醒确认的全部规则，之后每改一处改两处 |
| 页底只放一个输入框、选「回复哪一条」 | 原型里看过，没选（G5） |

这个架构的前提是「几个真实核心能共用一页」，**P0 先证明**，不成立就回来和你商量，不硬做。

### 1.3 窗口级监听：同一个事件只能被一个核心处理一次

几个核心同时挂在一个窗口上，各自监听 `window` 的 `keydown` / `keyup` / `paste` / `blur`（`usePopupCore`）和 `document` 的 `selectionchange` / `pointer` / `click`（`AnnotationLayer`）。组页上：

| 监听 | 组页上归谁 | 做法 |
|---|---|---|
| `keydown`（`onKeydown`） | 恰好一个核心 | `group.keyOwner(event)`：页面类的键（⌘F / ⌘G 与查找中的 Esc、⌘W、⌘T）→ 外壳；其余按焦点所在的卡 → 该成员；焦点不在任何卡里 → 外壳。发送键（⌘↵，或 Enter 模式下的 Enter）与输入框里的 Esc，在今天提交逻辑所在的位置交给 `group.handleKey`（H5、H6）——附注编辑器、待办、查找、唤醒确认这些模态处理仍排在它前面；它认领了就不再往下走；输入法组词中不进 `handleKey`（H6 ⑤） |
| `keyup`、`blur`（⌘ 是否按住，驱动键帽高亮） | 外壳 | 成员不处理（键帽只在外壳的页脚上） |
| `paste`（`onPaste`） | 恰好一个核心 | 粘贴目标 = 正在写的那条，没有就是最新一条（H11）；其余核心看到事件直接返回 |
| 文件拖入（`useInboxDrop` → 各核心的 `dropReceiver`） | 恰好一个核心 | 组页上外壳的投递改道到「正在写的那条，没有就最新一条」（H11），不按落点分卡 |
| `selectionchange`、`pointerup`、`click`（`AnnotationLayer`，`document`） | 各成员各自 | 每个成员的层只响应落在**自己卡正文**里的选区（批注根是自己卡里带 `data-annotation-root` 的元素） |
| `document` 的 `mouseup`（语音） | 不涉及 | 留言本来就停用语音（`speech` 的 `suspended` 含 `isNote`） |
| `useTodoActions` 的 `document` click | 外壳 | 页末只有一份待办（H12） |

「恰好一次」是 P0 与 P2 的测试项（数处理次数，不凭眼睛）。

### 1.4 一页里的东西

- **卡** `NoteGroupCard`（新）：卡头（「留言」标签、时间、没有内容时才有的「只收这条」小对勾）、今天的 `MessageSection`、回复位、`AnnotationLayer`，整体 Teleport。`MessageSection` 自带的「留言 · 无需回复」标签在组页上由卡头取代。
- **回复位** `NoteReplySlot`（新）：外面一个壳，里面是**始终挂着的真实 `AnswerComposer`**，由两个量决定三种样子——是不是打开的那一个（控制器的 `openId`）、有没有内容：安静（一行「↩ 回复这条」，真实输入框隐藏但不卸载，草稿不丢）；输入中（展开并聚焦，展开后跑一次自动增高）；待发送（虚线气泡，点文字或铅笔回到输入中，× 清文字与图片文件）。规则 H5：一次只开一个，离开焦点时空的收回、有字的变待发送。回复位与卡同宽、左对齐，不缩进、不画连接线（G9）；虚线气泡里只有回复的字和两个按钮，没有说明文字。
- **页脚**：把留言页脚从 `PopupFooter.vue` 抽成无状态的 `NoteFooter.vue`（属性进、事件出：动作、忙、键帽、唤醒确认；页脚没有说明句子，G8），单条页脚与组页脚各用一层薄适配。「稍后回答」仍是 `PopupLaterButton`（走 `scope.markLater`，在收件箱层改成对整组生效，页脚不用改）。
- **附注**：编号每张卡各自从①数起（H10），`useAnnotations` 的编号不动。要改的是范围：批注与批注层现在用 `contentRef.querySelector("[data-annotation-root]")` 找根，外壳的容器里有 N 个根，所以给它们一个独立的范围引用（缺省等于 `contentRef`），成员和外壳各指向自己的卡。页脚的「附注 N」换成 `NoteGroupAnnotationChip`：N 是各成员之和，清单按卡分组，定位 / 编辑 / 删除转给对应成员已有的函数；↑↓ / Enter / E / Delete / Esc 在这个组件里按焦点做（成员核心里的那套只认自己的清单）。
- **查找**（⌘F）：`usePopupFind` 按模型里的「段」找，段在 DOM 里用 `data-find-seg` 定位。外壳的查找要覆盖整页，需要多一个可选的「额外段」来源，成员的段加成员前缀（`MessageSection` 的 `data-find-seg` 取 `ctx.findPrefix`，单条时是空串）。
- **预览栏**（H17）：`scope.preview` 现在只认「当前显示的请求」（`active.value !== id` 就抛 `request is no longer active`，Native 的预览归属也按请求号），成员的预览请求要换算到外壳，外壳要能画成员的面板。这是最难的一项，P0 先验证。

## 2. 阶段

| 阶段 | 内容 | 验证 |
|---|---|---|
| P0 | **可行性验证（通过才往下）**：原型环境里让真实核心共用一页，11 个必过项（§3.1） | 逐项记结论；不通过回来问你 |
| P1 | 成组与列表行：`noteGroups.ts`、`agentSessionId` 类型、`InboxSidebar` 组行、`PopupInboxView` 的 `rowOf` / 稍后 / 全部已收到 | `vitest`、`vue-tsc` |
| P2 | 组页：外壳、卡、回复位、两段发送键的路由、页脚、附注、查找、预览栏 | `vitest`、`vue-tsc`、浏览器里点真实组件 |
| P3 | 发送整页、`terminal` / `completed` 的成组处理、到达与离开、换锚、打开组页、关窗 | 同上 |
| P4 | 打磨（小窗、文案、深色、减少动效、无障碍、窄窗）、去掉分期开关、文档同步、装机真实走通 | `node scripts/machine-health.mjs` → `./scripts/install.sh` → 真实 `AskHuman --async` ×3 |
| P5 | iOS：开工前先做结构调研给你看，再做收件箱折叠、组页、键盘「完成」、底栏 | `swift test`、`xcodebuild test`（英文与 zh-Hans）、iPhone SE 宽度、模拟器看图 |

顺序 P0 → P1 → P2 → P3 → P4；P5 在 P4 之后。**P1–P3 期间有一个分期开关**（`noteGroups.ts` 里的 `NOTE_GROUPS_ENABLED`，为假时界面与今天完全一样），因为每次装机验证别的改动都会把工作树装进你日常用的 App，半成品的分组不能出现在那里；P4 改成真，并**连常量带分支一起删掉**，不留死开关。它不是设置项，也不是对某个缺陷的修补。

## 3. 各期细节

### 3.1 P0：可行性验证

目标：在动任何产品行为之前，证明「N 个真实核心 + Teleport + 外壳」成立。

做法：在原型环境（Vite + `mockIPC`，`src/prototype/`）里，用真实的 `PopupInboxView` 跑三条留言；写最小版的 `scope.group`、外壳卡槽和 Teleport。代码写在 `src/views/popup/` 的正式位置，开关为假时没有任何行为变化；通过了它就是 P2 的底子，不通过就整体丢弃。

| # | 项 | 通过标准 |
|---|---|---|
| 1 | 选字加附注 | 在第 2 张卡里选字，「添加附注」浮钮出现在选区旁，附注挂在第 2 张卡、编号从①数起；换锚之后附注还在 |
| 2 | 打字 | 任一卡的输入框里打字（含输入法组词），自动增高；该成员的 `draftReader` 读到的是它自己的内容 |
| 3 | 粘贴 | 图片与文字落到正在写的那条，且只处理一次（统计次数） |
| 4 | 拖入文件 | 经收件箱的投递落到正在写的那条 |
| 5 | 发送键只处理一次 | ⌘↵ 在三种焦点位置（输入框里、卡正文里、页面空白）各按一次，`group.handleKey` 各被调用恰好一次 |
| 6 | ⌘F | 查找覆盖三张卡；高亮、上一个 / 下一个、Esc 关闭 |
| 7 | 复制 / 源码 / 附件胶囊 | 成员卡里的复制按钮、源码弹层、附件胶囊（含右键菜单）可用，弹层不被隐藏的成员页面吞掉 |
| 8 | Tab 顺序与换锚 | Tab 顺着卡的 DOM 顺序走；Teleport 目标换掉（换锚）后 textarea 的内容、光标、选区保留，焦点能恢复 |
| 9 | 预览栏（H17） | 点成员的附件胶囊 / 回复缩略图，右侧预览栏打开并显示**那一条**的内容；关闭后回到原宽度 |
| 10 | 监听不重复 | 三个成员同挂，窗口级监听没有重复处理（`keydown`、`paste`、`selectionchange` 各一次） |
| 11 | 十条的成本 | 十个成员同挂，首屏与打字不卡（用性能面板读数，不凭感觉） |

结论写进「实施记录」。**不通过时**：1–8、10、11 任一项做不通，停下来回来和你商量（候选退路：组页只读叠放、每张卡点「回复」进该条自己的单页；或单页内「上一条 / 下一条」翻页）。只有 9 不通，按 H17 的退路办，那时先问你。

### 3.2 P1：成组与列表行

- `src/lib/types.ts`：`PopupInboxRequest` 补可选的 `agentSessionId`（Rust 的 `ShowPayload` 已经序列化；开工第一步核对一条真实留言的值——`notes::maintain` 呈现用的卡是保存下来的任务的克隆，回复路由也靠它的会话号，应该有值）。
- 新 `src/views/popup/noteGroups.ts`：`noteGroupKey(request)`（H1：是留言、`project` / `agentKind` / `agentSessionId` 三者都非空才有键）、`groupNotes(requests)`（键、成员、锚 = 最早一条，排序与 `inboxGroups` 一致：`sequence`，同值按 `requestId`；≥ 2 才成组）、`NOTE_GROUPS_ENABLED`。
- `inboxQueue.ts`：在 `inboxGroups` 之外加行的概念（项目分组里的一行 = 单条或一整组）；`nextInboxRequest` 吃行的锚，不再把同一组的别的成员当作「下一条」。
- `InboxSidebar.vue`：行模型改成「单条 | 组」；组行样式（标签「留言 ×N」、标题取最新一条、两层薄片、未读 / 草稿 / 稍后的聚合、悬停「稍后回答」与「全部已收到」）；项目名旁的计数仍数请求（H3）；小窗测量高度要含薄片（`InboxSidebar.measure.test.ts` 的思路）。
- `PopupInboxView.vue`：`rowOf(id)`（成员 id → 它那行的锚 id），`select` / `choose` / `advance` / `openForDrag` / 到达动画与到达气泡的入口先换算；`markLater` / `unmarkLater` 对整组；行上的「全部已收到」走关窗确认已有的那条通道——`dismissSnapshot` 里对留言做的 `submitPopup(noteAcknowledgement(note), requestId)`，抽成 `acknowledge(ids)` 给两处用，不新造命令（N15）；组里只要有一条带内容（`drafts`）就不给这个图标（H3）。

此期不接组页：开关为真时点开一行，暂时还是锚那一条的单页，所以开关保持为假直到 P4。

### 3.3 P2：组页

按 §1.4 做，改动点：

| 文件 | 改动 |
|---|---|
| `views/PopupView.vue` | 三种角色：**单条**（`group` 不存在或只剩 1 条）和今天一模一样，所以 H14 的「剩 1 条回到单条页」只是角色变回单条，不是换组件；**外壳**：`.content` 里画 `NoteGroupStack`（取代 `MessageSection` / `SequentialPane`），`TodoSection` 一份，页脚换成组页脚，标题栏去掉相对时间，不画 `ComposerDock`；**成员**：不画自己的 `.content`，用 Teleport 把卡放进外壳的槽 |
| `views/popup/usePopupCore.ts` | `PopupScope` 加可选 `group?: NoteGroupLink`（角色、是否在组页上、卡槽、`keyOwner`、`handleKey`、粘贴目标）；`acceptsInput()` 保持「当前显示」的含义不变，另加 `acceptsCardInput()`（在组页上的成员也算）给 `focusComposer` 与粘贴用；`onKeydown` / `onKeyup` / `onPaste` 开头加路由（§1.3）；批注范围的独立引用；ctx 多暴露控制器要读的 `noteAction`、`hasAnyContent`、`submitting`、`submissionError`、`focusComposer`、批注的定位 / 编辑 / 删除 |
| `views/popup/useAnnotations.ts`、`AnnotationLayer.vue` | 范围引用；浮钮与编辑器随卡一起 Teleport（今天它们在 `PopupView` 的壳里，成员壳是隐藏的） |
| `views/popup/usePopupFind.ts`、`MessageSection.vue` | 额外段来源与段名前缀（§1.4）；组页上 `MessageSection` 不画自带的 `.note-tag`（卡头取代它） |
| `views/popup/PopupFooter.vue` → `NoteFooter.vue` | 抽出无状态的留言页脚；`AnnotationChip.vue` 旁加 `NoteGroupAnnotationChip.vue` |
| 新 `views/popup/NoteGroupStack.vue`、`NoteGroupCard.vue`、`NoteReplySlot.vue`、`useNoteGroup.ts` | 卡槽栈（新成员的卡在页末淡入）、卡、回复位、控制器（状态机见下） |
| `views/PopupInboxView.vue` | 把控制器创建在这里；`scopeFor(id)` 里给每个成员一份 `group`；`deliverDrop` 在组页上改道；成员的 `preview` 换算到外壳（视 P0 的结论） |
| `src/i18n/zh.ts`、`en.ts`、`popup.css` | 文案与样式（P4 收尾） |

**回复位状态机**（控制器里，`openId` 是当前打开的那一个或空）：

| 事件 | 变化 |
|---|---|
| 打开组页 | `openId` = 最新一条，聚焦它的输入框（H5 ⑥） |
| 点某条的「回复这条」 | 原来打开的：空 → 收回安静，有字 → 待发送；新的：`openId` = 它，`focusComposer` |
| 焦点离开输入框、Esc | 同上（H5 ③④）；Esc 只离开输入框，不关窗 |
| 发送键，输入中且有字 | 完成这条：待发送，焦点回到页面，**不发送**（H6 ①）。键帽在这段时间落在输入框的「完成」上，主按钮不带键帽（G8、H8）；输入框是空的时键帽仍在主按钮上 |
| 发送键，输入中但空，或不在输入中 | 发送整页（P3） |
| 点主按钮 | 发送整页，正在写的那条一并算进去（H6 ③） |
| 点待发送气泡的文字 / 铅笔 | 回到输入中，光标在末尾 |
| 气泡上的 × | 清这条的文字与图片文件（附注不动） |

### 3.4 P3：发送、收尾、到达与离开

- `usePopupCore.submitWith` 返回结果（`sent | needsWake | unavailable | ended | failed`），现有调用点行为不变。`ended` 沿用 `advance()` 里已有的「no longer pending」判断，不新造字符串匹配。
- 控制器 `sendAll()`（H6–H9）：
  1. 取成员，旧→新，跳过已 `settled` 的；
  2. 每条的动作是该成员自己的 `noteAction`（已收到 / 插话 / 唤醒）；整页的按钮与提示按有内容的几条里最重的算（唤醒 > 插话 > 已收到）；
  3. 有任何一条需要唤醒：弹一次页脚的确认（H9），取消 = 什么都不发；
  4. 依次 `await member.submitWith(undefined, wake)`：`sent` → 记入 `settled`（卡变「已发送」灰显，等它自己的终态事件）；`ended` → 安静跳过；`needsWake`（会话状态在中途变了）→ 停下，重新弹确认；`unavailable` / `failed` → **停在这一条**（后面的不发、前面的不撤回），该卡写原因并保留内容，再发从停下的地方接着（H7）；
  5. 全部 `settled` → 对锚走 `completed(anchor, completion)`，动画结束时一次 `removeLocal` 整组。`completion` 取最后一条的，效果不满意再议。
- `PopupInboxView.terminal(id, winner, completion)`：

  | 情形 | 处理 |
  |---|---|
  | 发送整页中，成员终态 | 记入 `settled`，页面不动；全部 settled 才走锚的 `completed` |
  | 组页开着，成员在别处被处理（IM / 手机 / Agent 撤回）或被「只收这条」收走 | 该卡静默离开，其余卡原样不动（H14）；剩 1 条回单条页；它里面有字时用现有的 `tellEnded` 说一句 |
  | 锚离开且还有成员 | 重新选锚 = 最早的幸存者；Teleport 目标换到新外壳；**恢复滚动位置和焦点**（DOM 被搬动就会失焦、新外壳的滚动从 0 开始——这是恢复组页自己的状态，不是绕过某个缺陷：滚动与焦点本来就属于组页） |
  | 最后一个成员 | 今天的 `completed` / `finishWithoutSuccessor` 流程 |

  `scopeFor().sending` 也按行找「下一个」，不把同组成员当成要预热的下一条；`inboxCollapse` 的输入里已终结的成员不参与，`finish` 选出的下一个若是成员，经 `rowOf` 换成锚。
- 到达（H2）：`add()` 里新成员加入已有的组 → 预热成员（`preparedIds`），核心就绪后外壳登记它的卡槽，卡在页末淡入；不抢焦点、不动滚动、不动正在写的字；窗口收起时沿用 C4 的到达逻辑。
- 打开组页（E7）：`select(anchor)` 对所有成员 `prepareRequest`（等核心就绪再显示，卡不会在页面出现后才冒出来）、都记 `visited`、每个成员都 `popupInboxActivate`（各自重算回复模式），**锚最后一个**，让 Daemon 侧的「当前请求」是锚。
- 关窗（N5、N15）：`dismissSnapshot` 本来就对每条留言各自确认，不用改；对话框的后果行数条（H15）；写了一半的回复算草稿（`drafts` 对成员各算）。`keepDraftOf` 本来就按请求。

### 3.5 P4：打磨与收尾

- 小窗里的组行；中英文案（`zh.ts`、`en.ts`：留言 ×N、回复这条、完成、全部已收到、只收这条、已发送、停下的原因；没有说明句子，G8）；深色；`prefers-reduced-motion`（卡淡入与换锚都无动画）；无障碍（组行读作按钮并带「共 N 条留言」，回复位 `aria-expanded`，气泡可聚焦，键帽提示）；窄到 420 的窗口。
- 去掉 `NOTE_GROUPS_ENABLED`。
- 同步文档（§6）。
- `node scripts/machine-health.mjs`（退出码 2 = 机器在抖，先告诉你）→ `./scripts/install.sh` → 真实验证（§7）。

### 3.6 P5：iOS

开工前先做结构调研，把结果与改法给你看，再动手。要调研的：`AppStore.inboxSections()`、`RequestScreen`、`AnswerScreen`、`NoteActionBar`、`AHCore` 的 `InterjectComposer` / `AnswerComposer` / `NotesPage`、`PhoneEngine+Requests.swift` 的 `fetchFull`。已知：

- 成组需要的会话号在 `RequestView.agentKey` 里，收件箱摘要 `RequestSummary` 没有（C3）；是否给摘要加可选的 `agentKey` 与「是留言」，**开工前再问你**（可选字段不抬 `PROTO`）。
- 收件箱折成一行（左滑 = 全部已收到）；请求页换成组页；键盘上方工具条的「完成」；底栏通栏按钮（没有说明句子，G8）；唤醒提示框整页一次。
- 测试：`swift test`、`xcodebuild test`（英文与 zh-Hans）、iPhone SE 宽度。用自己建的模拟器，**不碰 A123BE8B 与 STB-***；共享的 `ios/build/DerivedData` 同一时间只跑一个 `xcodebuild`。
- 不含发 TestFlight，发版另行问你。

## 4. `PopupInboxView.vue` 的改动点

| 位置 | 现在 | 成组时 | 期 |
|---|---|---|---|
| `groups` / `ordered` | 项目分组 → 请求平铺 | 加 `rows`（行 = 单条或一组）；「下一个」用的 `ordered` 改成行的锚 | P1 |
| `scopeFor(id)` | `active` = 展开且 `active === id`；`preview` 只认 `active === id` | 加 `group`；成员的 `preview` 换算到外壳；`sending` 按行找下一个；`markLater` / `unmarkLater` 对整组 | P1–P3 |
| `select` / `choose` / `advance` / `openForDrag` | 一个 id 一页 | 入口先 `rowOf(id)`；组页预热全部成员、全部 `visited`、全部 `popupInboxActivate`（锚最后） | P1、P3 |
| `add` / `append` | 新请求进列表 | 新成员加入已有的组：预热、登记卡槽、不抢焦点 | P3 |
| `removeLocal(id)` | 清各种表 | 同时清控制器里的成员；锚被移除且有幸存者 → 换锚 | P3 |
| `terminal` / `completed` | 单请求流程 | 见 §3.4 的表 | P3 |
| `dismissSnapshot` | 对每条留言各自确认 | 抽出 `acknowledge(ids)`，给行上「全部已收到」与卡上「只收这条」共用 | P1 |
| `deliverDrop` / `receiverFor` | 按请求 | 组页上改道到控制器指定的成员 | P2 |
| `unreadArrival` / `arrivalRow` / `measureArrival` | 按请求 id 找行 | 先 `rowOf` | P1 |
| `collapseState` / `inboxCollapse` | 按请求 | 不动（标记整组一起，成员状态一致） | — |
| `noteCount` / `total` / `keepDraftOf` | 按请求 | 不动（H15） | — |

## 5. 测试

- `noteGroups.test.ts`（纯函数）：成组条件（缺会话号 / 项目 / Agent、不同会话、提问与权限不入组、1 条不成组、「稍后」的照样入组）；锚的选择与稳定性（新留言到达不换锚）；组的增减。
- `InboxSidebar.noteGroup.test.ts`：组行的标签、标题、薄片、未读 / 草稿 / 稍后的聚合、悬停图标何时出现（有内容时没有「全部已收到」）、项目计数数请求。
- `PopupInboxView.noteGroup.test.ts`（真实组件 + 模拟的 IPC，沿用 `PopupInboxView.*.test.ts` 的做法）：打开组页的顺序（成员预热、各自激活、锚最后）；回复位状态机；发送键两段与 Enter 模式；`sendAll` 的顺序与每条的提交内容（有内容各发各的、其余「已收到」、带被回复留言的开头）；唤醒只确认一次；失败停在那一条并能续发；发的时候已在别处被处理不算失败；粘贴 / 发送键 / 查找键只处理一次；附注各卡各自编号、页脚合计与按卡分组的清单；「只收这条」；到达追加不动滚动与焦点；一条离开其余不动；锚离开换锚后草稿、滚动、焦点都在；剩 1 条回单条页；关窗；稍后；计数；减少动效。
- `NoteReplySlot.test.ts`：三种样子与键盘（Esc、失焦、Enter 模式、输入法）；键帽跟着走（正在写且有字时在「完成」上、主按钮没有；其余时候相反）；页脚与回复位里除控件名与回复内容外没有别的文字节点（G8）。
- `usePopupFind` 的额外段、`useAnnotations` 的范围引用各补一例。
- 浏览器：原型环境里用真实核心点一遍（中英、深浅、窄到 420），截图对照 `docs/assets/agent-notes/group-*.jpg`。
- 装机后真实走一遍（§7）。

## 6. 文档同步

- `docs/specs/agent-notes.md`：评审通过后，头部加一行指向本规格，§3 的条款表前加一段「D6、D14、D15、D16、N5、N8、N15、N17、E7 在成组时的读法见 `agent-note-groups.md` §3.3」。
- `docs/overview-popup-ui.md`「留言」一节：写组页的实现地图（P4）；`docs/overview-ios.md`（P5 之后）。
- `docs/development.md`：原型条目已加；组页上线后改成「以真实弹窗与 vitest 为准」。
- `docs/PROGRESS.md`：评审通过后记一条未完成项，每期做完删掉对应部分。
- `docs/overview.md`：「请求」这一层的全局结构没变，不改。

## 7. 验证清单

1. `pnpm vitest run`（相关文件，再跑全量）、`vue-tsc`；Rust 只改了 `popup_inbox.rs` 的页面成员（H17），跑 `cargo test --bin AskHuman app::popup_inbox`。
2. 装机前 `node scripts/machine-health.mjs`；`./scripts/install.sh`；重启 Daemon 后用新装的 `AskHuman`。
3. 真实走通：从本会话（同一个会话号）连发三条 `AskHuman --async`；弹窗里列表是一行「留言 ×3」；点开一页；给第 2 条写回复并加一条附注、⌘↵ 完成、再按 ⌘↵ 发送；Agent 一侧收到的是各条各自带被回复留言开头的几条插话（`AskHuman --show-last` 或会话里的 `[USER INTERJECTION]` 读到）；没写的那条标为已收到。
4. 再发三条，点行上的「全部已收到」，三条都收走。
5. 窗口收起 / 稍后回答 / 关窗各走一遍。
6. 手机阶段另有清单（P5）。

## 8. 提交

每期一个或几个 Conventional Commits：

- 评审通过后：`docs(notes): add note-group spec, plan and prototypes`（原型与图一起）。
- P1：`feat(popup): fold a session's notes into one inbox row`
- P2：`feat(popup): note group page with per-card reply slots`
- P3：`feat(popup): send and finish a note group page`
- P4：`feat(popup): turn on note groups`（含文档同步）
- P5：`feat(ios): …`，按调研结论再定。

P1–P3 的提交都在开关为假的状态下，对用户可见的行为不变，所以这几条只在 P4 之后进发布说明。

## 9. 风险

| 风险 | 影响 | 对策 |
|---|---|---|
| 几个核心的窗口级监听互相干扰 | 一次按键处理两遍、粘贴重复、发送键重复提交 | `keyOwner` / 粘贴目标单点路由；P0 与 P2 都数处理次数 |
| 换锚时 Teleport 目标变化，焦点与滚动丢失 | 打字被打断 | 换锚只发生在组里最早一条离开时；恢复滚动与焦点；测试里断言草稿、光标、滚动 |
| 预览栏是窗口级的、按请求归属 | 组页上点附件 / 缩略图没反应 | P0 第 9 项先验证；退路按 H17，先问你 |
| 浮层类组件（附注浮钮与编辑器、源码弹层）原本在成员的隐藏壳里 | 看不见 | 随卡一起 Teleport；P0 第 1、7 项逐项验证 |
| `PopupInboxView` 里 `select` / `completed` / `terminal` 的单请求假设 | 组结束后卡住、动画错位、残留成员 | 以锚代表整行；成员终态统一进 `settled`；§5 的测试逐情形覆盖 |
| 一次挂十个核心 | 大组卡顿 | P0 第 11 项用读数判断；成员的壳是隐藏的，只有卡在渲染 |
| 手机冷启动时先几行再合成一行 | 观感上跳一下 | P5 开工前再问（C3） |

## 10. 开工前要定的事

1. **P0 的结论**：不通过时选哪条退路（§3.1）。通过则不再问，直接做 P1–P4。
2. **执行位置**：已定，主工作树（你在第 4 轮 Q3 选了它：原型与图都在这里，只改前端，不需要单独的 Daemon；分期开关让半成品不进日常 App）。
3. **iOS 的摘要字段**：P5 开工前问（C3）。

## 11. 实施记录

### P0 可行性验证（2026-11-30）

**结论**：1–8、10、11 全部通过；9 的前端部分通过，但后端有一处单请求假设，要改一点 Rust，**用户已定改**（2026-11-30，下面「9」；做在 P1 的提交里）。

验证手段：真实的 `PopupInboxView` + 真实的 `PopupView` / `usePopupCore`，开关打开，三条同会话留言成一页。① jsdom：`PopupView.noteGroup.test.ts` 22 项（每项对应一个必过项；单一属主、预览栏的几处机制都做过反向实验，临时去掉对应代码，对应测试就红）；② 真实浏览器：原型页 `src/prototype/popup-note-group-live.html?n=3&long=1&files=1&company=1`，用 Chrome DevTools Protocol 发**真实**鼠标、键盘与输入法事件（驱动脚本在 `/tmp/ng-cdp/`，不入库）看真实布局。全量 `vitest`（154 个文件 / 2337 项）与 `vue-tsc` 通过，开关为假时行为不变。

| # | 结论 | 证据 |
|---|---|---|
| 1 选字加附注 | 通过 | 真实双击选字：浮钮在选区上方 34 px，页面已滚动 420 px 后也一样；编辑器在选区下方，⌘↵ 提交，标记只落在第 2 张卡；编辑器开着时页面滚动，它跟着选区走；Esc 关闭 |
| 2 打字 | 通过 | 真实点击聚焦第 N 张卡的输入框；连打 7 行，自动增高 69 → 195 px；输入法 `compositionstart / update / end` 完整，上屏的字落在该卡；各核心的 `draftReader` 各交各的（浏览器与 jsdom 都验） |
| 3 粘贴 | 通过（jsdom） | 落到正在写的那条，没有就最新一条；只处理一次 |
| 4 拖入文件 | 通过（jsdom） | `dropDestination` 改道到正在写的那条，没有就最新一条；去掉改道两条测试都红 |
| 5 发送键 | 通过（jsdom） | 输入框里、卡正文里、页面空白三处各恰好一次；输入法组词中不进 |
| 6 ⌘F | 通过 | 真实键盘：「Regression tests」18 处跨三张卡，Enter 按阅读顺序循环（n1×6 → n2×6 → n3×6 → 回 n1），每个当前命中都被滚进视区；Esc 清掉全部卡上的标记；单个命中「(3.6)」从页首被滚到第 3 张卡 |
| 7 复制 / 源码 / 附件 | 通过 | 复制、源码只作用于本卡；附件胶囊的点击、方向键；批注浮层随卡 Teleport，不被隐藏的壳吞掉 |
| 8 换锚 | 通过，**附条件** | 最早一条结束、外壳换人后：textarea 还是同一个 DOM 节点，文字、光标、选区都在，`focus()` 可恢复；但**焦点落到 body、页面滚动归零**。P2 必须在换锚这一次确定的移动之后恢复焦点与滚动（不是轮询，也不是反复推） |
| 9 预览栏 | 前端通过，**后端要改，用户已定改** | 见下 |
| 10 监听不重复 | 通过 | 成员的 `keydown / keyup / paste` 在组页上直接返回，外壳单点路由；临时去掉守卫，5 项测试红 |
| 11 十条的成本 | 通过 | 打字每键脚本 + 样式 + 布局：1 张 0.5 ms、3 张 0.8 ms、10 张 1.1 ms、20 张 1.2 ms、40 张 1.3 ms，基本不随张数涨；DOM 节点 10 张 5.3 k / 20 张 10.8 k，堆 16.7 / 31 MB；首屏（含页面加载）20 张以内约 120 ms、40 张约 210 ms |

**9 预览栏**：前端做法——成员的 `scope.preview` 在组页上照常放行（`PopupInboxView.scopeFor`），窗口要不要留面板列看「组页上有没有成员要」（`previewWanted`）；窗口只有一个面板，成员 A 开着时 B 要开，A 静默收起（`openingPreview`，不单独发一次布局）；成员的分隔条与面板 Teleport 进外壳的网格，外壳的网格跟着打开面板的那张卡的布局（`group.previewLayout`）；附件键（方向键、Enter、Esc）经 `routeAttachmentKey` 交给对应的卡。真实浏览器里：点第 2 张卡的附件，右侧面板打开并显示**第 2 张卡**的文件，页宽 954 → 525，拖分隔条左移 120 px 两侧跟随，方向键在本卡文件间切换，Esc 关闭、页宽回到 954；jsdom 里另外验了粘贴缩略图、一次一个、换锚后面板仍在。
**后端的单请求假设**：Rust 的 `Inbox::active(id)` 只认「当前那一个」请求（`popup_preview.rs` 的 `assigned_request(.., require_presented = true)`）。`popup_preview_read` / `open_browser` / `reveal` / `menu` / `link` 和所有几何与取消（`check_window`，含 macOS 原生预览）都走它，所以**组里除锚以外的成员预览不了附件内容**（缩略图 `popup_preview_thumbnail` 不要求，已经可用）。这和第 1.1 节的「Rust 不动」、第 7 节的「不改 Rust」冲突。最小改法：`Inbox` 记「页面上的成员」，`active(id)` 对页面成员也为真，`popup_inbox_activate` 带一个可选的成员列表（向后兼容，不是 daemon 的 IPC，不动 `PROTOCOL_VERSION`），加几条 `popup_inbox.rs` 单测。H17 里原定的退路（附件退成用系统应用打开）不需要 Rust，但面板就不一样了。
**用户已定改这一处 Rust**（对 P0 报告的批注：「我倾向改这一处 Rust：让『当前请求』认组页上的全部成员」「可以」，2026-11-30）。做在 P1 的提交里，见 P1 记录。

**与本计划不一致的地方**（实现时的取舍）：

1. 分期开关是可变对象 `noteGroupsStage.enabled`（`noteGroups.ts`），不是常量 `NOTE_GROUPS_ENABLED`：测试与原型页要能切。P4 同样整个删掉。
2. 计划 §1.2 写「`active` 仍只对外壳那一条为真」；实现改为**组页上每个成员都 active**（`scope.active` = 页面上的成员），否则成员的附注、查找、预览都被挂起。窗口级监听因此改成**单一属主**：成员的 `onKeydown / onKeyup / onPaste` 在组页上直接返回，外壳按 `routeKey / routePaste / sendKey / routeAttachmentKey` 路由（取代计划里的 `keyOwner / handleKey`）；页面类的键（⌘F / ⌘G / ⌘W / ⌘T，查找中的 Esc）仍走外壳自己的处理。
3. 外壳换人时，旧外壳与新外壳会短暂并存：卡槽、浮层宿主、页面滚动区都用「认领、归还」（`claimPage` 返回归还函数，`clearSlot(id, el)`），只归还仍属于自己的那一份。
4. 成员核心通过 `register(port)` 把自己交给页面：`modalKeydown`、`paste`、`findSegments`、`attachmentKey`、`preview`。控制器的端口表是 `shallowReactive`，页面的预览布局随成员登记而变。
5. 批注的范围拆成两个量：`cardScopeRef`（本卡的槽，找批注根）与 `pageContentRef`（页面滚动区，量几何）；查找的段名带成员前缀 `memberFindPrefix(id)`，外壳的查找经 `pageSegments` 收齐所有成员的段。
6. 只有最新一条在打开页面时自动聚焦输入框；组页上不画 `ComposerDock`。
7. `PopupInboxRequest` 已补 `agentSessionId`（P1 的一项，P0 里先做了）。

**留给 P2 的事**（P0 里看到的，不是决策）：

- 换锚时存下并恢复焦点与滚动（上表第 8 项）。
- 面板里的 ⌘F（附件内查找）：外壳的 `noteFindInteraction` 与查找键处理目前只认外壳自己的核心，面板里按 ⌘F 会在外壳上开出一个看不见的附件查找；要把面板区域的查找键与交互交给打开面板的那张卡。
- 语音输入快捷键：外壳的 `speech` 管的是外壳自己的问题，要路由到焦点所在卡的成员。
- macOS 原生预览（PDF / Quick Look 的原生视图）在浏览器原型里验不了，P4 装机后用一份 PDF 附件验。

### P1 列表行（2026-11-30）

**做了什么**（开关仍为假，对用户可见的行为不变；开关为真时的全过程用真实的 `PopupInboxView` 加模拟的 IPC 测过）：

- `noteGroups.test.ts`：成组条件、锚、稳定性、增减。`useNoteGroup.ts` 加 `among(list)`：给任意一组请求成组（`groups` 是它在全部请求上的结果）。
- `InboxSidebar.vue`：行模型改成「单条 | 组」。组行站在最早一条（锚）的位置，行号（`data-inbox-row`）是锚的请求号；标签「留言 ×N」，标题与会话名取最新一条，两层薄片；未读 = 任一条没看过，草稿 = 任一条有内容，稍后 = 每一条都在稍后里，选中 = 任一条是当前页；项目名旁的数与项目标题的计数仍数请求（H15，一行 ×3 让数加 2）。悬停图标放进 `.row-flags` 容器：「全部已收到」（任一条有内容时不给）、「稍后回答」（整组）。右键菜单（H3）是新的 `InboxRowMenu.vue`：同悬停图标的两项，只在组行上开。
- `PopupInboxView.vue`：`rowOf` 入口（`select` 先换算；`popup-inbox-focus` 与到达带来的成员号同样落到它那一行）；开页 = 先 `awaitPage`（所有成员的表单就绪才显示，3 秒兜底，做法同 `receiverFor`）再 `activateNotes`（别的成员先、锚最后，锚的那一次带上页面成员，H17）；`collapseState` 按行喂 `inboxCollapse`，被折进组行的成员不再成为「下一条」；`acknowledgeRow` 走 `dismissSnapshot`（关窗确认已有的通道）；`applyMark` 对整组打 / 清标记，页脚的「稍后」读行的状态。
- Rust（H17，用户已同意）：`popup_inbox.rs` 的 `Inner.page`、`Inbox::activate_page(id, page)`，`active(id)` 对页面成员为真，成员结束就退出页面；`popup_inbox_activate(request_id, page?)` 多一个可选参数，前端 `popupInboxActivate(requestId, page?)`。不是 daemon 的 IPC，不动 `PROTOCOL_VERSION`。五条 `popup_inbox.rs` 单测。

**测试**：新增 `noteGroups.test.ts` 11 项、`InboxSidebar.noteGroup.test.ts` 32 项（行、聚合、悬停图标、右键菜单、CSS）、`PopupInboxView.noteGroup.test.ts` 18 项（真实 `PopupInboxView` + 模拟 IPC：折行、开页的顺序与等待、稍后、全部已收到、到达）、`popup_inbox.rs` 5 项。全量 vitest 157 个文件 / 2398 项与 `vue-tsc` 通过，`cargo fmt --check` 干净，`cargo test --bin AskHuman app::popup_inbox` 通过。每一组新测试都做过反向实验：临时去掉对应代码，对应测试就红（Rust 三处变异都被抓到）。

**顺手修了 P0 测试的时序脆弱**：`PopupView.noteGroup.test.ts` 里粘贴图片走 jsdom 的 `FileReader`（要经过几轮事件循环），配固定 10 ms 的等待，机器忙时等不到，全量跑里偶发失败（本期出现过一次）。用 busy loop 占满 CPU 再跑 `src/views/popup`，原先 8 轮里 6 轮在粘贴类用例上失败；把 `fileToDataUrl` 换成微任务完成的替身、去掉不必要的固定睡眠（只留 `select` 里等一个零延时定时器的那一处，那是按先后触发，不靠时长）之后，8 轮全过。

**与本计划不一致的地方**：

1. `collapseState` 不是「不动」：成员状态并不总是一致（新留言到达会让稍后的组回到主列表；各条「看过」的时刻不同），所以先按行聚合再喂 `inboxCollapse`（组的未读 = 任一条没访问，稍后 = 每一条都稍后），并把被折的成员从候选里拿掉。
2. §3.2 写「此期不接组页」；P0 的组页已经在，点开一行直接就是组页，没有理由退回锚的单页。
3. 悬停图标现在都在 `.row-flags` 容器里（所有行一样），`PopupInboxView.later.test.ts` 里一处相邻兄弟选择器随之改成 `[data-inbox-row="a"] + .row-flags .row-flag`。
4. 单条行今天就没有右键菜单，所以只有组行有。
5. P1–P3 的提交带 `Release-Note: skip`：开关为假期间这些 `feat` 不进发布说明，只让 P4 那一条进（§8 说的「只在 P4 之后进」靠它落实，免得中途出版本时发布说明写了一个关着的功能）。

**已知局限（留给 P3）**：锚结束时换锚、组页开着时新成员到达（把新成员标为已看、预热、不抢焦点）、换锚后焦点与滚动的恢复。这几处 P1 的列表一侧已经按行处理，页面一侧还没有。
