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
| 文件拖入（`useInboxDrop` → 各核心的 `dropReceiver`） | 恰好一个核心 | 组页上外壳的投递落在松手时指针下的那张留言卡（第 5 轮起，H11、`request-page.md` S18）；侧栏行与页内无卡处仍改道到「正在写的那条，没有就最新一条」。最初（P2）是不按落点分卡，一律改道 |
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
4. 单条行今天就没有右键菜单，所以只有组行有（用户已确认，2026-11-30：「不要，只有组行有（保持今天的行为）」）。
5. P1–P3 的提交带 `Release-Note: skip`：开关为假期间这些 `feat` 不进发布说明，只让 P4 那一条进（§8 说的「只在 P4 之后进」靠它落实，免得中途出版本时发布说明写了一个关着的功能）。

**已知局限（留给 P3）**：锚结束时换锚、组页开着时新成员到达（把新成员标为已看、预热、不抢焦点）、换锚后焦点与滚动的恢复。这几处 P1 的列表一侧已经按行处理，页面一侧还没有。

**验收**：P1 的截图（深、浅各一张）发给用户后，用户回复「全部做完再汇报」：不再逐期验收，P2–P4 做完后一并报告（P5 的结构调研与摘要字段那一问另算，到那一步再问）。

### P2 组页（2026-11-30）

**做了什么**（开关仍为假，对用户可见的行为不变）：

- 新文件：`NoteReplySlot.vue`（回复位三态：安静 / 输入中 / 待发送气泡）、`NoteGroupCardHead.vue`（卡头：标签、时间、只在没有内容的卡上出现的 ✓「只收这条」）、`NoteFooter.vue`（无状态的留言页脚，单条与整页共用）、`NoteGroupAnnotationChip.vue`（页脚附注按钮与按卡分组的列表）、`noteGroupText.ts`（卡头时间、列表里的摘要）。`NoteGroupStack.vue` 画卡槽栈；计划里的 `NoteGroupCard.vue` 没有单独成文件：卡 = 槽，卡头、正文、回复位都由各成员自己的 `PopupView` 经 Teleport 放进槽里。
- 控制器 `useNoteGroup.ts`：`openId`（同一时刻只有一张卡的输入框是开的）、默认打开规则、页脚的动作与键帽位置、发送键的两段式（输入中且有字 = 完成这条，否则发整页）、页面的附注列表（H10，每张卡从 ① 起编号，页脚芯片显示整页合计）、语音与 ⌘F 的路由。
- `PopupFooter.vue` 的留言分支改用 `NoteFooter`：整页的文案「全部已收到 / 插话 / 唤醒」，键帽在「完成」上（输入中且有字）或在主按钮上。

**与本计划不一致的地方**：

1. 输入框（`AnswerComposer`）在「安静」时不挂载，在「待发送」时仍挂着、只是输入框本身隐藏：图片与文件的缩略图还要显示在气泡下面。
2. 回复位的按钮**按下就生效**（`mousedown`，键盘的 Enter / Space 走 `click` 且 `detail === 0`），不等松开：打开别的卡会让原来那张的输入框收起、下面的东西整体上移，等松开再点就落在别的东西上。输入中的卡上按在输入框以外的部位（内边距、缩略图、按钮）用 `keepFocus` 把焦点留在文字里，免得输入框在按下时折掉、点击丢失。
3. 焦点离开输入框和它的控件就收起，但只在 `document.hasFocus()` 为真时：整个窗口失焦（切到别的 App、文件对话框）不算离开。
4. 默认打开规则（计划只写了「最新一条」）：页面成形时，正在写字的那张卡（输入框有字）保持打开且光标原样，否则最新一条的回复为空就开最新一条；用户没选过输入框、旧的默认又是空的时候，默认跟着新到的留言走，焦点只在原来就在旧输入框里时才跟过去。
5. 语音（P0 留给 P2 的事）：快捷键落在焦点所在的卡，其次是正在听写的卡、打开着的卡、最新一卡；打开别的卡的输入框就结束原来那张卡的听写（语音引擎是窗口的，每个核心都听得到事件，同一时刻只能有一张卡听写）。
6. 附注列表打开时的焦点恢复是同步的：随后打开的编辑器要记住「焦点在哪」，列表的行还在，焦点会丢。
7. **真实浏览器里才暴露的缺陷，已从根上修**：成员（非外壳）的输入框在页面出现时没有拿到焦点。原因是 `composerGeometry` 用成员自己的（被隐藏的）滚动区算「输入框是否在视区里」，那个区域的矩形是 0；改为量页面的滚动区（`pageContentRef`）。jsdom 没有布局，只有带「隐藏的元素矩形为 0」的桩才测得出来，已加（见下）。

**测试**：`PopupView.noteGroupPage.test.ts`（P2 与 P3 共用，下面 P3 一并说明）。

**真实浏览器**（`/tmp/ng-cdp/`，不入库）：回复位三态与切换、完成、铅笔、×、Esc、焦点离开（`Emulation.setFocusEmulationEnabled` 让页面「有焦点」）；附注编号与列表；深、浅色。

### P3 发送、离开与到达（2026-11-30）

**做了什么**（开关仍为假）：

- `usePopupCore.submitWith(presetText?, wake?)` 返回 `SubmitResult`（`sent | needsWake | unavailable | ended | failed | skipped`），现有调用点行为不变；`ended` 用已有的 `no longer pending` 判断（常量 `NO_LONGER_PENDING`）。
- 控制器 `sendAll(wake)`：旧 → 新，每条走自己的路由（已收到 / 插话 / 唤醒），顺序 `await port.submit`；停在第一条发不出去的（后面的不发，前面的不撤回，再发从那里接着）；别处已处理的那条（`ended` / `skipped`）不算失败；整页的唤醒确认由控制器持有（`wakeOpen`），只问一次，取消 = 什么都不发，确认后只有需要唤醒的那几条带 `wake`；中途 `needsWake`（会话状态变了）再问一次。点主按钮时正在写的那条（有字）一并发出（H6 ③）。
- 收尾：发出去的卡留在页上、变淡（`data-sent`），等每一条自己的终态事件都到了，对锚走一次 `completed` 让整页一起走（`paging` / `finishPage`）；停下时 `settlePaging("stopped")` 只放走已经发出去的几条，停下的那条与后面的留在页上，卡下面写原因（`NoteReplySlot` 的 `.ng-error`；外壳自己那一行错误在组页上隐藏）。
- 一条离开（`leavePage`，H14）：别处处理、被「只收这条」收走、Agent 撤回都只拿掉它那张卡，其余一概不动；它里面有字时仍用现有的 `tellEnded` 说一句；一次拿掉所有已结束且不在发送中的成员，页面不会停在一个已不存在的请求上；锚离开就把下一条升为外壳：`active` 与 `removeLocal` 在同一个 tick 里换，`keepPlace` 记住滚动（以还在的第一张可见的卡为标记）与焦点 / 光标，换完再放回（`moving` 让这一次焦点的挪动不被当成「离开」），并告诉 Host 新的「当前请求」与页面成员；最后一条走今天的 `completed` / `finishWithoutSuccessor`。
- 到达（H2）：卡 = 页面成员里核心已就绪的那些（`readyIds` 是响应式的），所以晚到或慢的留言就绪后在页末淡入（`TransitionGroup` 的 `ng-card`，`prefers-reduced-motion` 无动画）；`onPage` 不过滤，新成员的核心直接按组页布局建；加入时标为已看，并对页面成员重新 `activateNotes`。不抢焦点、不动滚动、不动正在写的字。
- 关窗：`currentSnapshot` 认页面，「取消当前请求」是整页，对话框数留言条数（H15）。
- 「只收这条」在页上用 `leavePage`，所以页面还在；发送中不给这个 ✓（整页的发送会带走每一张卡）。

**与本计划不一致的地方**：

1. 页面成形、页面散成单条时，每张卡的输入框都是重新画的（单条的输入框不是卡里的那个）：焦点与光标（含选区）要手动交接（`heldField` → 下一个 tick 在新输入框上 `focusReply(caret)`）。**两处都是真实浏览器里发现的**：散成单条后焦点丢了，成形后光标跑到末尾（选区没了，接着打的字落错位置）。`focusReply(caret?)` 因此多了一个可选参数。
2. `SubmitResult` 多了 `skipped`（该条这时不能发：已经在发送，或图片还在读）。
3. 整页完成的 `completion` 取最后一条的（计划已写「效果不满意再议」）。
4. 发出去的卡现在只是变淡，没有「已发送」字样（G8：界面上不写说明）；P4 看效果再定。
5. 计划里的「`PopupInboxView.terminal` 对成员终态」按三种情形分了：发送中的成员（`paging`，卡不动）→ 离开（`leavePage`）→ 今天的流程。

**测试**：新增 `PopupView.noteGroupPage.test.ts` 30 项（真实 `PopupInboxView` + 模拟 IPC，host 可设「拒收」「慢」；回复位三态、焦点与键帽、✓、附注编号与列表、听写路由、发送顺序与载荷、点主按钮一并发出、发送键的两段式、卡的保留与整页离开、停下并从那里接着、别处已处理不算失败、唤醒只问一次、中途 `needsWake`、一条离开、换锚通知 Host、散成单条与成形时焦点和光标、到达、默认打开的跟随、关窗的整页）。反向实验 18 项：临时破坏对应代码，对应测试就红（「成员的输入框用自己隐藏的滚动区量」「成形时丢光标」「散成单条不交接」「新到的先发」「失败不停」「已结束算失败」「不问唤醒」「不看窗口焦点」「只在松开时打开」「有内容的卡也给 ✓」「已发出的卡立即走」「中间一条按旧流程」「默认不跟最新」「关窗只取一条」「发送中仍给 ✓」「带字的一条被别处结束时不提示」「听写键给最新一卡」「打开别的卡不结束听写」）。「中间一条按旧流程」没有让「中间一条结束」那条用例红（今天的流程对一条不是当前页的请求也只拿掉它的卡）；红的是依赖 `leavePage` 的几条：散成单条、停下后放走已发出的几条；换锚时输入框不重建由 P0·8 守住。这一点按原样记下。全量 vitest 158 个文件 / 2428 项与 `vue-tsc` 通过。

**真实浏览器**（`src/prototype/noteGroupLiveMock.ts` 现在会模拟 `submit_popup`：延迟、拒收、需要唤醒、别处已处理、终态事件；仍不入发行）：发整页（250 ms 延迟下逐条变淡、整页一起走）、停在失败的那条并从那里接着、别处已处理、唤醒只问一次（Esc 不发、确认后只有一条带唤醒）、最早一条结束（textarea 同一个节点、光标 [3,8]、焦点在；另一用例里滚动标记不动）、中间一条结束、散成单条（焦点与光标 [3,8] 在）、成形（光标 [3,8] 在）、到达（淡入、不抢焦点、滚动不动）、没人选过时默认跟最新、选过后不跟、关窗「取消当前」整页、`prefers-reduced-motion`、深浅色、窄窗（620）。

**P2 与 P3 合并成一个提交**：两期改的是同一批文件里的同几处（控制器、`usePopupCore`、`PopupInboxView`），按块拆开的中间状态没有被任何测试覆盖过。提交带 `Release-Note: skip`。

**留给 P4 的事**：文案与 a11y 的收尾；去掉 `noteGroupsStage`；发出去的卡要不要字样；`previewWanted()` 在换锚后的几何刷新要在真实窗口里看一眼；macOS 原生预览（PDF）装机后验。

### P4 打磨、去开关与装机验证（2026-12-01）

**做了什么**（成组自此一直开着，没有自己的设置，H16）：

- 去掉分期开关：计划写的 `NOTE_GROUPS_ENABLED` 实际是个可变对象 `noteGroupsStage`，连同全部读写一起删掉（`noteGroups.ts`、`useNoteGroup.ts` 的 `among`、`PopupInboxView.vue`、原型入口、三份测试里的用法与「开关关着」那条用例）。
- 组行的读屏文字（`InboxSidebar.vue`）：可见的「留言 ×N」标 `aria-hidden`，读屏另读 `popup.inbox.noteGroupLabel`（「共 N 条留言：」，`.inbox-sr-only`）。真机的 AX 树里这一行的名字就是「共 3 条留言： …」。
- 控件的可访问性（`NoteReplySlot.vue`）：安静行与铅笔带 `aria-expanded="false"`；气泡是可聚焦的 `role="button"`，Enter / 空格重新打开，聚焦时 `:focus-visible` 描边，铅笔保留。
- 发出去的卡仍只变淡，不加「已发送」字样（G8；P3 记下的待定项，看过效果后定为不加）。卡上不套 `role="group"`：卡头已有标签与时间，再套一层只会多念一遍。
- 窄窗 420（`popup_size::MIN_WIDTH`）与小窗的浅、深色截图都看过：卡、气泡、卡下的错误行、变淡的卡不挤，小窗里的组行不受读屏文字影响。

**真机验出的缺陷与修复**（`leavePage`，P3 记的「`previewWanted()` 换锚后的几何刷新」一项的另一半）：持有附件面板的那张卡离开（不论是锚还是后面的卡）后，面板随它的核心关了，窗口却仍留着面板那一列（右边一栏空的）。原因：`leavePage` 只在「还有卡要面板」时才请求布局，「没人要了」这一半从来没发出过布局请求。修法：离开前记下页上有没有人要面板（`heldPanel`），离开后——还有人要，则只在换锚时重排一次（面板的布局跟着新锚）；没人要了，则无论换不换锚都重排一次，把列还回去；面板没动过的页（别的卡离开）不碰窗口。`PopupView.noteGroup.test.ts` 新增 3 项（持有者是锚、持有者是后面的卡、不持有面板的卡离开不动窗口），前两项在修之前是红的；真机上两种持有者离开后窗口都回到页宽。

**与本计划不一致的地方**：

1. 开关的名字与形态见上（对象而不是常量）。
2. 真机验出的 `leavePage` 缺陷是 P0 / P3 的测试都没盖住的：当时的用例只覆盖「面板留着」，没有「持有者走了」。
3. 测试环境的一个坑，不是产品问题：Vue 的事件调用器会跳过 `e._vts <= invoker.attached` 的处理器；`vi.useFakeTimers({ toFake: ["Date"] })` 冻结 `Date` 后，先到的捕获监听给事件盖了 `_vts`，之后新建的元素上的 `@keydown` 全被跳过（现象是「键按了没反应」）。测试里在元素新建之后、派发之前 `vi.setSystemTime(Date.now() + 1000)`；去掉处理器的反向实验会让用例变红，产品代码不受影响。

**测试**：全量 vitest 158 个文件 / 2433 项与 `vue-tsc` 通过（新增 `InboxSidebar.noteGroup.test.ts` 2 项读屏标签、`PopupView.noteGroupPage.test.ts` 1 项控件可访问性、`PopupView.noteGroup.test.ts` 3 项面板列；删掉「开关关着」1 项）。Rust 在 P4 没有改动，P1 的 `cargo clippy --all-targets -- -D warnings` 与 `cargo fmt --check` 结果仍然有效。

**装机真机验证**（`./scripts/install.sh` 装的 v0.18.3 构建；`AskHuman --async` 发真实留言，computer-use 点真实弹窗；共五轮 15 条测试留言，全部收尾，没碰任何真实请求）：

1. 三条留言：列表是一行「留言 ×3」；点开是三张卡，最新一条的输入框默认开着；给第 2 条加一条附注（紫色下划线 ①，页脚「附注 ①」芯片）并写回复，点「完成」→ 气泡，键帽挪到主按钮「插话 ⌘↵」；从第 3 条（非锚）点开 PDF 附件 → 原生预览在右侧打开、关闭；点主按钮发整页 → 窗口关闭。Agent 只收到一条插话：`<in_reply_to>` 是第 2 条的原文，`<user_message>` 是回复，`<user_annotations>` 带引文与附注；第 1、3 条标为已收到、没有插话；Daemon 日志里三条同一秒 `done`。
2. 行上的「全部已收到」→ 三条一起 `done`，没有插话。
3. 组页「稍后回答」→ 收成小窗，只有一行「留言 ×3」和两张垫片；点它展开回组页，「取消稍后答」恢复；卡上的「只收这条」收走中间一条 → 页上剩两张，Daemon 里只有那一条 `done`；关窗 → 剩下两条一起标为已收到（只有留言、没有草稿，不弹对话框）。
4. 预览开着时锚被收走 → 页换锚到下一条，预览栏仍在、布局不变（P0 留下的那一项）。预览的持有者被收走 → 发现上面的缺陷；修后重装再验：持有者是后面的卡、持有者是锚，窗口都回到页宽，页变成剩下那一条的单页。

**没在真机上点过的**：⌘↵ / Esc 等键盘路径（computer-use 的窗口不是 key window，`computer_key` 发不出键，靠真实浏览器里的真实键盘事件与 vitest 覆盖）、Windows 与 Linux、真输入法组词。也没有验手机：测试留言会触发真实的 iOS 推送（收尾时「替换」掉），P5 之前手机上没有任何成组的界面。

**P4 补记（用户看过装机的组页后的意见）**：「回复这条按钮和正文之间空那么多干嘛？反而离下面更近了，需要优化。」量出来：消息 → 小工具条（复制、源码，一行 24 px）→ 回复位，回复位离自己的消息 43 px，离下一张卡的卡头只有 28 px，所以读起来像是下一张卡的。改法：卡槽改成单列网格（`popup.css` 的 `.note-group-slot`），安静态的回复位与小工具条同在一行（左「回复这条」，右复制与源码），回复位贴着消息（4 px），卡与卡之间 16 → 24 px（回复位到下一张卡头的视觉间距同为 16 → 24 px）；输入框与气泡仍独占一行，与上方的间距和以前一样（4 px）。浏览器里用真实核心量过：深、浅色，窄到 420，长文本，附件，输入中，气泡，发送失败的错误行。**装机后的真实窗口没有复验**：复验要再发真实留言，而留言会推送到手机，用户已去休息，所以没发；醒来后看一眼即可。

### P5 iOS 方案（2026-12-01，与 Codex 两轮评审后定；用户睡前授权「你们全部搞定」，下列决定由指挥者记录，待用户过目）

评审是只读的：Codex（gpt-6.2-astra，xhigh）读完 `ios/` 的相关代码与本规格后给出方案，我核对了关键处并挑战了一处（页面怎么画 N 段 Markdown）。以下是定下来的做法与它们对 §3.6 的修正。

**对 §3.6 与规格 §3.4 C3 的修正**

- 收件箱不是「每条都 `request.get`」：重启先从磁盘缓存还原完整请求（`CachedRequest.currentModel` 为 1），前台新到的留言走 `request.new`（128 KiB 以内带完整正文，含 `agentKey` 与留言标记），所以「冷启动先几行再合成一行」只出现在没有缓存的快照、离线期间到达的几条、以及超过内联上限的轻量投递上。**不给 `RequestSummary` 加线上字段**（C3 的默认），线上协议、`PROTO`、`ios/Fixtures/wire-v1/` 都不动。
- 手机上会话是**按 Mac 区分**的：两台 Mac 可以报同一个工作区路径、Agent 与会话号，所以组键是 `(macId, project.key, agentKind, sessionId)`，`agentKey`（`{kind}:{sessionId}`）按**第一个冒号**拆（会话号里可能有冒号）；缺任何一项就不成组。「连续」不准确：中间插进别的请求不拆组。
- 「✓ 已收到」的判定在手机上是 `AnswerComposer.noteAction`；`await store.send(…)` 返回只表示请求进了发件箱（`PhoneEngine.enqueue` 落盘、发出就返回），**不表示 Mac 收下了**，所以发整页不能是 `for … await send`，见下。

**定下来的做法**

1. **纯投影**（`AHCore/NoteGroups.swift`）：输入收件箱条目，输出行、按 `(createdAt, requestId)` 排好的成员与「成员 → 行」的反查；成组只要求「同一会话、都是还活着的留言」，活着包括正在发送与带着拒绝原因的；行放在最早一条的位置、标题取最新一条的开头、未读 / 草稿取任一成员；各处计数仍数请求。请求 id 管数据，最早的成员代表这一行，**一次访问（visit）管导航与界面状态**。
2. **访问模型**：`inboxPath` 的元素仍是 `[String]`，留言页的元素是打开它时那条请求的 id，**整个访问期间固定**（即使那条请求走了）；`AppStore` 持有 `noteVisit`（成员、已终结的成员 id、最后可读的一条、展开的卡、已结束状态），每次 `apply(_:)` 在第一个 `await` 之前同步对账；一张卡走了只删这一张卡，最后一张被外部结束才走今天的「已结束」条与倒计时；换锚不换页面身份，所以编辑器、滚动与会话线索都不重建。单条留言也走同一页（只是一张卡），所以 1 → 2、2 → 1 只是成员变化，幸存那张卡的原生输入框保持原样。留言从 `AnswerScreen` 里挪出去，`AnswerScreen` 只剩提问。
3. **页面**：一个原生 `ScrollView`，会话线索、一列稳定的原生卡（卡头、`MessageCard`、附件、回复位、行内失败）、页尾一行待办、一个底栏。**不**做「一个网页装 N 段正文、原生回复位按网页里量出的坐标摆」：那会让输入框每多一行就走一遍 原生 → JS → 原生 的布局回路，选字、读屏与阅读位置都要多一套坐标系，我在这里没有真机验不了。每张卡自带 `AnnotationHost`、自己的选字菜单与高度策略，就是单条的机制重复 N 遍。
4. **网页进程预算（偏离规格 U3「一页至多一个」，待用户确认）**：每次访问最多 4 个活的网页正文（实测 1 个纯文字页约 36 MB、4 个约 130 MB），取最新的 4 条；到达的新卡有空位就拿、没有就用原生渲染；离开的卡释放；**不因到达驱逐**已经在用的。超出 4 的更早的卡用原生渲染，按 N9 的既有降级办法（原生文字上不能新加附注，已有的附注仍可从清单进入）。Codex 建议再给原生卡一个「改用网页来加附注」的显式入口；这一期不做（规格里没有这个控件，加上它是新的界面决定），记入 `docs/PROGRESS.md` 等用户定。
5. **发送整页**：`AppStore` 持有的、逐条等回执的发送：点主按钮时冻结成员顺序，先把正在写的那条提交、等附件备好，需要唤醒就弹一次确认（取消则什么都不发）；对每个成员发之前重新核对它此刻的状态与模式，用 `noteSubmission` 组装（无内容 = 「已收到」，有内容按各自的路），**等这一条的终局**（Mac 收下 / 在别处结束 / 过期 / 被拒 / 超时）才发下一条；停在第一个失败的（原因写在那张卡下面，它与后面的原样保留，前面发出的不撤回，再发从那里接着）；`invalid/needsWake` 对其余的要新的一次确认；超时重试沿用同一个 `clientMsgId`。App 真的进后台或链路断开时，已进发件箱的那条交给发件箱恢复，**没发出的后缀暂停**，要人点主按钮才继续（不静默替人发一整页）。整页成功后只给**一次**回执、触感与 `advance`；发送期间到达的新留言不在这一批里。
6. **引擎只在本机的事件上加两项**：`markFailed` / `resolveSubmission` 把「针对当前留言的失败」也发在无界的事件流上（状态流是 `.bufferingNewest(1)`，会丢中间态，`markSeen` 还会清掉拒绝原因，重连重放会把 timeout 换成 sending），可用链路断开也作为一个有序的中断事件发出；`MockBackend.settle` 对应。不加线上字段、不加计时器（已有的 30 秒回执计时器会把丢回执变成 `timeout`）。
7. **键盘上方的「完成」**：只做触摸。`InlineTextView`（`UITextView` 子类）加一个**可选**的 `inputAccessoryView` 工具条，右边是「完成」，有字（含组词中）或有附件时才显示；点它先提交组词、把文字推给组件、收键盘、把这张卡收成虚线气泡，**不发送**。其他用到 `CaretTextView` 的地方不受影响。iPhone 今天没有任何发送快捷键（`keyboardShortcut` / `UIKeyCommand` 全仓为零），所以不照搬桌面的两段式按键。
8. **初始展开**：进页时最新一条的回复位展开，**软键盘不弹**（规格 §4.4 的第一帧就是没有键盘；今天手动切换请求页的规格也是到达时键盘不弹）；点「回复这条」才聚焦；正在打字时单条变成组，输入框保持焦点。
9. **离线**：Mac 已知离线时组行的左滑是复数的「暂时移除」（作用于看得见的成员，草稿保留）；在线时左滑是「全部已收到」（组里只要有一条带内容、或正在备附件 / 发送，就不给，调用时再核对一遍）。
10. **不动 `nextPending` 的次序**（它的注释说「最老的未读」，代码按最新在前取第一个未读，与 `ios-request-switching.md` E9 不符；这是单独的发现，不在这个功能里改），记入 `docs/PROGRESS.md`。
11. **分五片提交**，每片 App 能编译、`swift test` 全绿、现有 `AskHumanNoteUITests` 全绿：① AHCore 的投影、访问对账、导航别名；② 把今天的单条留言挪到新的留言页（界面不变，用截图逐张比对）；③ 多卡渲染、网页预算、回复位与键盘「完成」、附注清单路由，经 Debug 的 Mock 入口；④ 逐条等回执的整页发送、引擎事件、暂停、回执；⑤ 接上收件箱行、推送、左滑、读屏与本地化，删掉 Mock 入口、留下场景。生产上直到第 ⑤ 片才会出现多成员，所以不需要开关。

**实施中改动的决定（2026-12-01，指挥者在实现前与实现中记录，待用户过目）**

- **片的顺序改了**：③ 先做 store 与引擎里的整页行为（卡的离开与整页结束、逐条等回执的发送、唤醒确认、暂停、本机失败事件），全部用 `MockBackend` / `TestMac` 单测；④ 才做界面（多卡、回复位、键盘「完成」、附注清单、底栏、Mock 场景与 UI 测试）；⑤ 收件箱行与接线。原因：发送与离开是风险最大的逻辑，先有确定性的测试，界面只负责绑定。
- **去掉「可用链路断开」事件**：读过引擎后不需要。链路断了，在途的那条由已有的 30 秒回执计时器判 `timeout`（本机失败事件），下一条在 `submitAnswer` 里因 `macOffline` 抛出，都停在那一条。引擎只新增一个本机事件 `submissionFailed`。
- **网页预算由访问持有**（`NoteVisit.webIDs`，上限 4）：卡进出时同步更新，界面只读，避免在 `body` 里改状态。
- **单条留言继续走今天的发送路径**，两条及以上才走整页发送；逐条发送的核心 `sendNoteBatch(ids:)` 不依赖打开的页，收件箱行的左滑「全部已收到」也用它。
- **回复位只在点「完成」、点开另一条、卡离开时收起**；键盘因下拉或滑动收起时输入框保持展开（与桌面「焦点离开就收起」不同：手机上收键盘不等于换了对象，收起会让正在写的字突然变成气泡）。
- **第 ④ 片的决定**：
  - **「全部已收到」用淡色**（和单条「已收到」同一个按钮样式），不用示意图里的实心蓝：规格 H8 写的是「淡色描边」，示意图只是示意；实心留给「插话」「唤醒」，「什么都不说」和「发出我的话」一眼分开。想改回实心只动 `NoteActionBar.primaryButton` 一处，待用户过目。
  - 单条与成组共用同一个以请求号为键的卡视图（`NoteVisitCard`），两张变一张、一张变两张时输入框的焦点与文字都不丢。
  - 每张卡一个 `AnnotationHost`（页上按卡号懒建）；附注编辑弹窗在页级，整页清单按卡分组；清单行回到哪张卡的原文由各卡自己的 host 处理。
  - 待办的输入草稿与焦点跟着最新一张卡的待办选择器走（待办属于项目，不属于某条留言）；`ReadingTracker` 留在锚点卡；每张卡的「已读」与回复模式刷新各自走 `store.opened(item)`。
  - 批量发送中 `send` 抛错：和单条页一样报「无法发送」，文案由应用层注入（`AppStore.describeError`，包内没有本地化的错误文案）。
  - 键盘「完成」是文本视图的 `inputAccessoryView`（只有成组的卡、且里面有字或附件时才有）；点它：提交组词、写回文字、收起回复位、收键盘，不发送。
  - 某张卡的回复已写好但那条留言不再收回复（模式变成关闭）：整页发送停在那一条，不把有内容的卡当成「已收到」悄悄丢掉文字。
- **第 ⑤ 片的决定**：
  - **分组直接开着**：片 ③④ 里给 Mock 入口用的开关（`AppStore.groupsNotes`、启动参数 `-AHNoteGroups`）删掉，不留死开关；Mock 场景 `noteGroup` / `noteGroupMixed` / `noteGroupSingle` 与 `-AHNoteGroupArrival`、`-AHFailNote`、`-AHFailNoteReason` 留下，给 UI 测试用。
  - **收件箱行**：`InboxScreen` 先用 `projectNoteGroups` 把一段列表折成行，再画；组行的位置是最老一条，预览、时间、标题取最新一条，未读点取任一成员，「Draft」「Sending…」「Not sent — tap to retry」取全体成员。被 Mac 拒绝的回复（`needsWake` / `unavailable`）不算失败，和单条行一样只在卡上说（实现时发现组行把它算成失败，改了，`NoteGroupTests.testAReplyTheMacRefusedIsNotAFailureOfTheRow`）。
  - **左滑**：Mac 离线时是「暂时移除」，作用于组里全部成员（`removeForNow(_ members:)`，草稿保留）；在线、没有草稿、没有在发送或备附件、没有失败时是「全部已收到」（`receiveAll(_ row:)`，调用时按最新状态重新核对成员与草稿，发送途中有一张卡有了内容就停）；其余情况没有这个按钮。单条行的左滑与今天一样（只有离线时的「暂时移除」）。
  - **打开与选中**：从推送、横幅或别处打开组里任意一条，都是打开这一组（页面身份是打开时那条的 id，不换）；宽屏的列表高亮这一组的行；上一条 / 下一条一步跨过整组，进组时落在最老的在列成员（`adjacentRequest`）；组页上已经显示的成员再来推送，不重开、不动展开的卡与阅读位置。
  - **到达**：成员已经在打开的留言页上，新到的同会话留言直接加到页尾，不再放「到达」气泡；收件箱列的圆点对应整组（`ArrivalDotMarker(keys:)`）。
  - **读屏**：组行的标签是「共 N 条留言」，未读时带「未读」；行里的「留言 ×N」只给眼睛看。
  - **没动的**：`nextPending` 的次序（见 10）；线上协议与 `PROTO`；页签角标仍按请求数。

**P5 完成记录（2026-12-01，用户睡着时由指挥者与 Codex 做完，待用户过目）**

- 提交：①`478f8201`、②`504c34c0`、③`543ffbc2`、④`b4db75f0`，⑤`d0c6c35f`（收件箱行与接线），交付后又补了 `7b6608a9`（底栏点击区，见下）。线上协议、`PROTO`、`ios/Fixtures/wire-v1/` 都没动，没有发 TestFlight，也没有经生产 daemon 发过测试留言（全部用 `MockBackend`）。
- **自动测试**：`swift test` 626 项全过。模拟器 UI 测试（iOS 26.2）：
  - iPhone 17 Pro Max：组页类 18 项过（另 1 项只在 375 pt 宽度上跑）；单条留言类英文、zh-Hans 各 10 项过，英文截图与改动前逐像素对比，只有时钟与时间文字不同；收件箱、导航、到达、已结束、暂时移除、连接、页签、Agent 页共 135 项里 134 项过、1 项宽屏专用的跳过、0 失败。
  - iPhone SE（375 × 667）：组页类 19 项，首轮 17 项过、2 项因测试自身的问题失败（见下），改测试后这 2 项复跑过；其中有新的 `testThe375PointBarFitsTheAnnotationsOfEveryCard`（页上共 6 条附注时，附注钮与「插话」同一行放得下），单条留言的 375 pt 用例也过。测试辅助函数改过之后，SE 上只复跑了那 2 项，没有整类重跑。
  - iPad Air 13 英寸（M3）：宽屏类 29 项里 20 项过、9 项因布局条件跳过、0 失败，其中有新加的「从组里非最老的一条打开，列表高亮这一组、上一条 / 下一条一步跨过」与宽屏到达动画；组页类 18 项过。底栏点击区改完之后在同一台 iPad（iOS 26.2）上复跑：组页类 19 项过、1 项 375 pt 专用的跳过，宽屏类同样 20 过 · 9 跳过，单条留言类 6 项过、1 项跳过、4 项失败（4 项都是找底部的 `TabBar` 按钮点「History」「Todos」，iPad 的页签在顶部、没有这个控件，是测试只按 iPhone 版式写的，与留言页无关）；看了组页的截图，底栏、回复位、键盘上方的「完成」都在原位。
  - 深色模式、辅助大字号（AX L；AX XXXL 加深色）：在 Pro Max 模拟器上逐屏看了截图（收件箱的组行、组页、输入态、回复气泡）：卡头的标签、时间与 ✓ 仍在一行，底栏按钮一行放得下，键盘上方的「完成」看得见，深色下的青绿色卡片与「留言 ×N」标签可读，没有发现问题；只看了截图，没有做自动断言。
  - **共用控件类的补跑**（第 ⑤ 片的闸门里这几类只跑了 23 项就中止了，底栏点击区改完之后补跑）：Pro Max 上附注、焦点、输入可见、待办选择、底栏、到达、已结束、暂时移除、连接、请求导航、页签、Agent 页、单条留言、组页共 157 项，0 失败，4 项按设计跳过（宽屏专用 1、375 pt 专用 2、输入可见里的附件行 1）；SE 上组页类 20 项、单条留言类 12 项全过；网页类（23 项）在 Pro Max 上 21 项过、1 项按设计跳过、1 项失败（`testLargestTextSizeStillReadsOnThePage`，等了 66.5 s，门禁报告里是「页面 60 秒没画出来」加窗口内两份 WebContent 崩溃报告，即 `PROGRESS.md` 里已记的 iOS 26.2 模拟器 SIGBUS，与留言页无关），单独重跑这一项 13 秒过。
  - **iOS 27.2 只在 iPhone Duo 模拟器上跑过**（没有别的 27.x 手机模拟器；Duo 外屏没有底部标签栏与顶部导航栏，只有右侧的竖条）：组页类加单条留言类共 31 项，21 项过、2 项跳过（375 pt 专用）、8 项失败，其中 5 项是测试按底部标签栏 / 顶部导航栏找按钮（Duo 上不存在），1 项是按 Home 键后 `app.wait(for: .runningBackground)` 不成立，1 项是会话历史里点折叠头没有展开（退回底栏改动同样失败，不涉及留言页）；最后 1 项「迟到的卡不动阅读位置」是测试在键盘还没滑完时就取了基准位置（Duo 上键盘慢），已改成等位置稳定再取，Duo 与 Pro Max 上都过。**所以 iOS 27 的手机行为（用户的手机多半是 27.x）只有 Duo 外屏这一个旁证，真机上要再看一遍。**
- **做完后才发现、已处理的问题**：
  - 组行把「被 Mac 拒绝的回复」算成失败（单条行不算），已改并加了测试。
  - 没有动作可露的行（有草稿的组行、在线的单条行），横向拖一下会被系统当成点按而打开页面，这是系统对这种行的一贯行为；对应的 UI 测试按此写。
  - 短屏上的 UI 测试脆弱处：附注清单的第三行在屏外时不在无障碍树里；测试里的 `tap(_:)` 点到了底栏上方的内边距（见下一条，现在是底栏本身改了）。已改测试。单条留言类里的 `testTodoDraftOnANoteTakesOverTheBottomBar` 在 SE 上本来就失败（待办页的项目行在屏外、懒加载的行没有创建，与这次改动无关，退回底栏改动同样失败），已让测试先滚动到那一行。
- **底栏按钮会接走它上方内边距里的点击：查到根因，只改了留言页的栏**（交付后补做）：SE 上组页一打开，第三张卡的 ✓ 正好落在这条带里，点它会触发整页的「全部已收到」。用一个 70 行的示例 App 逐个变体量，确认这是 `safeAreaBar` 里「外观由样式画出的按钮会接走栏 frame 里没有别的视图的点击」，系统的行为，提问页 / 确认页的栏同样有（`docs/PROGRESS.md` 有结论）。留言页的栏改成上方不留内边距、页面内容的底边距补上那段空隙（`NoteActionBar`、`NotePage`），在安静样式（自定义 `ButtonStyle`）、实心样式（`glassProminent`）、带附注钮三种状态下量过：按钮上方 1–16 pt 的点击都不再触发，按钮里面的点击照常；新加 `testATapInTheGapAboveTheBarLeavesItsButtonAlone`，把底栏改动退回去它会失败（在 9 pt 处）。静止时页面与按钮的位置不变，边缘渐隐的范围缩到按钮本身（改动前后的组页截图逐像素对比，差别只在按钮上方 28 pt 的渐隐带与时间文字）。其余的栏没动，等用户定（见 `docs/PROGRESS.md`）。
- **没在真机上验、也没在模拟器里验的**：真实输入法组词与键盘「完成」；VoiceOver 读组页；一页 4 个网页正文时真机的内存（模拟器上量过约 130 MB）；从真实推送 / 横幅打开组里某一条（只有 `openNotification` 的单元测试覆盖）。
