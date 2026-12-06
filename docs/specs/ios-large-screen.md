# iOS 大屏适配：iPad mini 与折叠屏 iPhone

2026-11-03 设计定稿。用户希望 iPad mini、折叠屏 iPhone（Duo 内屏）这类大屏获得更好的体验：收件箱用 Split View 的「侧栏列表 ＋ 详情」。范围与交互已通过 AskHuman 确认；此前 `ios-channel.md` 把「iPad 适配」列为暂缓，本文取代该条。

## 1. 范围

- **五个 Tab 都分栏**：收件箱 → Agents → 待办 → 历史 → Macs，共用一个容器（`ListDetailColumns`），按此顺序逐个落地并验证。收件箱先完成并经用户看过真机截图确认交互后（已确认），再铺开其余四个。
- **保持系统 `TabView`**：iPad 顶部胶囊、Duo 横屏右侧竖条、Duo 竖屏底部浮动条，都由系统决定；每个 Tab 在自己内部分栏，不自绘侧栏式导航。
- **原生 iPad**：iPhone + iPad 通用（`TARGETED_DEVICE_FAMILY = 1,2`），iPad 四向旋转，支持分屏与 Stage Manager 改变窗口大小；仍是单窗口（`UIApplicationSupportsMultipleScenes = false`）。iPhone 与 Duo 的方向配置不变。
- 不改线协议，不改 Mac 端。

## 2. 决策表

| 项 | 决定 | 来源 |
|---|---|---|
| 哪些 Tab 分栏 | 全部 5 个 | 用户定 |
| 导航外壳 | 保持系统 `TabView` | 用户定 |
| 设备 | 通用 App，iPad 四向旋转，多任务缩放，单窗口 | 用户定 |
| 窄浮层侧栏 | 用系统行为（`NavigationSplitView`），但进入 Tab 时先看到列表，再进入某条消息 | 用户定 |
| 评审关口 | 收件箱做完先给用户看真机截图（iPad mini 竖／横、Duo 竖／横、折叠切换），确认后再做其余 4 个 | 用户定 |
| 辅助功能字号 | regular 窗口下系统字号为 AX1 及以上时，不分栏，回落成手机的单栏堆栈：列表全宽，点开压栈，返回回到列表（320pt 的列表栏在这些字号下一行放不下几个字） | 用户定 |
| 文档 | 本 spec + 完成后更新 `docs/overview-ios.md`，不写 plan | 用户定 |
| 暂缓项 | 键盘快捷键、指针悬停、附件拖放、Stage Manager 尺寸细调，合记为一条项目待办 | 用户定 |
| 容器选择 | 看 `horizontalSizeClass`（再加上面的字号规则），不看设备：regular 且字号不到 AX1 → `NavigationSplitView`；否则原 `NavigationStack`，iPhone 代码路径不动。判断集中在 `ColumnsOrStack` 与 `Columns.applies` | agent 设计 |
| 导航状态 | 打开的那一项存放在两种容器共读的同一处，折叠／展开／旋转／缩放窗口／改字号时容器重建但打开的不丢：收件箱 `inboxPath`（最多一条）、Agents `agentPath`、待办 `todos.opened` 在 `AppStore` 里；历史与 Macs 原来没有这个状态，现在是各自屏幕上的一个 `@State`，手机的栈也用它当 path | agent 设计 |
| 默认选中 | 不自动选中；右栏显示状态感知占位（无待处理时显示「已全部处理」/ 不可达 / 同步中，有待处理但未选中时显示条数及「打开最新请求 / 显示列表」入口）。只有真正打开某条才标记已读 | agent 设计；2026-12-06 用户确认升级为状态化占位 |
| 从列表选一条 | 等同手机「回列表再选另一条」：按当前筛选重新建立上一条／下一条队列；右栏仍保留箭头，侧栏高亮跟随 | agent 设计 |
| 发送之后 | 沿用「自动前进」开关与回执页，都在右栏内完成；没有下一条时清空选中，相当于回到列表 | agent 设计 |
| 到达动效 | 保留；落在系统实际放置的收件箱标签图标上，找不到则落在导航标题。分栏里新请求的那一行就在屏幕上时，改为飞进**那一行的未读蓝点**（与 Mac 飞进侧边栏新行的蓝点一致，2026-11-07 用户指出原先没做），详见 `ios-arrival-motion.md` | agent 设计；2026-11-07 用户反馈后补 |
| 标签栏 | 所有窗口的列表与详情都保留系统标签栏，不按尺寸类、字号或导航深度主动隐藏；系统管理键盘与模态呈现时的栏行为 | 2026-11-12 用户确认改为常驻 |
| 还没配对 Mac | 宽窗口仍用分栏：引导页放进详情栏，列表栏不出现。配对第一台 Mac 前后容器不换，否则 iPad 顶部的标签栏会停在原处，压在新出现的列表导航栏上 | agent 设计 |
| 选中行样式 | 自绘：被选中的行盖一层淡强调色；其余行是系统在侧栏里给的卡片底色（不是手机上的白色），与同一列表里的提示行、设置分组一致。**两种底色都由行自己画**（`RowCard`），不把没选中的行留给系统（不设背景）：列表看不见时选中项换了（浮层收起时点右栏箭头、点通知；并排时先收起列表再点箭头），那一格的背景要从系统的换成自己的，系统的卡片与淡色会一起丢，列表回来后没有一行像选中的，只有两行时反而没换的那行像选中的；背景一直是自己的、只改内容，就不会丢。不用 `List` 的系统选中态（会整行填强调色、画焦点环、让文字发灰）；行上同时补 `isSelected` 无障碍特征，并把没选中的行显式去掉它（被移走的那一行的格子会被下一行沿用） | agent 设计；2026-11-10 用户反馈后改 |
| 空详情 | 其余四个 Tab 在没有选中时右栏显示静态占位（图标 ＋ 一句话），不自动选第一项；收件箱右栏按队列状态动态展示（「已全部处理」或待处理条数与操作按钮），不自动标记已读 | agent 设计；2026-12-06 收件箱升级 |
| 并排还是浮层 | 量窗口宽度（减去系统留在两侧的安全区，如 Duo 横屏的竖条）：≥ 700pt 并排，否则浮层。不能只看某一栏的宽度——浮层时详情栏独占整个窗口 | agent 设计 |
| 内容宽度 | 详情内容最宽约 720pt 居中（背景铺满），空状态与引导页同样限宽，应用内横幅约 520pt | agent 设计 |
| 列表栏 | 复用现有行与分组，选中行淡强调色底，宽度约 320（280–380） | agent 设计 |
| 开发者浮层／表单 | 保持原样，但在设备上逐一验证 | agent 设计 |

## 3. 三档窗口

「宽」只看水平尺寸类。Duo 内屏是 phone 习惯用法但尺寸类为 regular × regular，所以不能靠设备类型判断。

| 窗口 | 例子 | 表现 |
|---|---|---|
| compact 宽度 | iPhone、Duo 外屏、窄的 iPad 分屏窗口 | 与现在的 iPhone 完全一致：单栏列表，请求压栈 |
| 辅助功能字号（AX1 及以上） | 任何窗口，包括 iPad 与 Duo 内屏 | 同上一行：不分栏，单栏列表，页面压栈；打开页面时也保留标签栏，和手机一样 |
| regular 但并排放不下（宽 < 700pt） | Duo 内屏竖屏（669pt）、较窄的 iPad 窗口 | 系统 `NavigationSplitView` 的浮层侧栏：列表盖在变暗的详情之上；选定后收起，详情占满 |
| 并排（≥ 700pt） | iPad mini 竖／横屏、Duo 内屏横屏 | 列表 ＋ 详情并排，列表栏约 320pt |

### 窄浮层的「列表优先」规则

系统在窄宽度会默认只显示详情，进入 Tab 后看到的是空详情；这不符合「先看到收件箱，再进入某条消息」，所以容器自己管理侧栏可见性：

1. 进入 Tab 且没有打开任何内容：自动显示列表浮层；侧栏按钮与浮层外的遮罩仍不能把它收起。系统横划可以收起，保留这个手势行为（2026-11-11 用户确认），此时再次点当前 Tab 必须能找回列表。
2. 选中一条：浮层收起，详情占满；系统侧栏按钮与左缘滑动可随时召回列表。再次点当前选中的标签也会打开列表浮层，五个 Tab 一致，包括冷启动尚未选中内容、或刚清空选中的状态；保留打开的内容和草稿。已显示的列表不因再次点击标签而关闭。
3. 手机上会「回到列表」的场景（发送后没有下一条、请求已在别处处理或结束而无后续等）：清空选中，列表浮层重新出现。
4. 旋转、折叠／展开重新套用以上规则，已打开的请求保留。

5. 收件箱空态新消息自动弹开侧栏（2026-12-06 用户确认）：当用户停在收件箱 Tab 且未打开任何请求（`opened == nil`）时，每有新的前台请求到达（含 `0 → 1` 与 `1 → 2`）或从后台／断连恢复后队列从 `0 → >0`，`AppStore.inboxSidebarRevealTick` 递增并由 `ListDetailColumns`／`ColumnHost` 通过公开的 `UISplitViewController.show(.primary)` 自动弹开侧栏（窄浮层与并排收起态均适用），同时保持未读状态、绝不自动打开请求。正在阅读任意请求（`opened != nil`）或停在其他 Tab 时不触发、不打扰。

空详情的侧栏在横划关闭后，SwiftUI 的 `columnVisibility` 可能已被空详情保护写回 `.all`，但 UIKit 的关闭动画仍会完成；只再赋 `.all` 没有变化，收件箱即使收到 Tab 重选或新消息到达也打不开。`RootView` 按 Tab 发送独立的重选序号，经环境交给共同的 `ListDetailColumns`；收件箱额外把 `inboxSidebarRevealTick` 与窄浮层占位页「显示列表」按钮的计数传给 `ListDetailColumns` 的 `revealRequest`；`ColumnHost` 在 SwiftUI 更新后通过公开的 `UISplitViewController.show(.primary)` 打开实际侧栏，不重建页面或用先关后开的状态跳变。Tab 重选与占位页「显示列表」按钮作用于窄浮层（并排时列表已在左侧）；收件箱的自动唤出在无选中项时覆盖窄浮层与并排收起态。没有列表与单栏手机均不执行这个动作。

## 4. 验收标准

收件箱（M1）：

1. iPhone 与 Duo 外屏的行为、截图与改动前一致；原有 iPhone UI 测试全部通过。
2. iPad mini 竖屏与横屏：列表与详情并排；进入收件箱先看到列表和状态化占位（有待处理时显示条数与「打开最新请求」按钮，无待处理时显示「已全部处理」）；点一行详情显示该请求且该行高亮；右栏箭头逐条切换，高亮跟随；发送后按自动前进开关处理。
3. Duo 内屏横屏：并排，右侧竖向标签条不遮挡内容。
4. Duo 内屏竖屏：五个 Tab 冷启动未选内容时，列表先出现，侧栏按钮不能把空详情上的列表收起；横划收起后再次点当前 Tab 能找回列表，连续三次仍可用且不自动选中。选一条后详情占满，再次点当前 Tab 能召回列表；当前内容和草稿保留。发送且无下一条时列表浮层自动回来，浮层遮罩不会造成空死屏。
5. 折叠／展开、旋转、改变窗口宽度：已打开的请求不丢，草稿保留，规则 §3 重新套用。
6. 详情内容宽屏下限宽居中，答题底栏与内容对齐，应用内横幅不拉满整屏。
7. 新请求到达动效在宽屏下：收件箱列表可见、新请求的行在屏幕上时飞进该行的未读蓝点（蓝点在气泡落下前不显示，落下后原位出现并柔光一次）；否则落到可见的收件箱标签或标题。不飞出屏幕、不遮挡箭头与更多菜单。
8. 浅色／深色、大字号、中英文下无截断与重叠。
9. 辅助功能字号（AX1 及以上）：宽窗口回落成单栏堆栈，列表占满窗口，点开压栈，返回回到列表；字号改回后恢复分栏，打开的那一项保留。
10. 列表看不见时选中项换了（浮层收起时点右栏箭头；并排时先收起列表再点箭头；通知、横幅同理），列表回来后新选中的那一行是淡强调色，原来选中的和其余的行是卡片底色；浅色与深色都一样。`AskHumanLargeScreenUITests.testThePickThatMovedWhileTheListWasOutOfSightIsTintedWhenTheListIsBack` 按像素验这一条。

其余四个 Tab 沿用同一容器与上述规则（上面各条里「请求」读作该 Tab 打开的那一项），各自「选中项来自哪里、关闭后回到哪里」如下：

| Tab | 右栏打开的是 | 选中项来自 | 它消失（或返回列表）后 |
|---|---|---|---|
| 收件箱 | 请求 | `inboxPath.last`；通知、横幅、箭头、列表点选都经它 | 发送后没有下一条、请求在别处处理：清空选中，右栏回到占位 |
| Agents | Agent 会话 | `agentPath.last`；通知、横幅、新建任务后的跳转都经它 | 会话被 Mac 摘掉：页面显示它最后已知的状态（和手机一致），用户自己返回才清空 |
| 待办 | 项目的待办清单 | `todos.opened`；项目随 Mac 离线或换了 iCloud 的服务 Mac 而打不开时，仓库自己把它清空 | 清空选中，右栏回到占位 |
| 历史 | 一条记录 | 屏幕自己的 `@State`；手机的栈也用它当 path，折叠／展开时打开的那条不丢 | 记录被删除或历史被清空：清除选中，右栏回到占位 |
| Macs | 一台 Mac 的详情 | 同上 | Mac 被解除配对：清除选中，右栏回到占位；窄浮层下列表重新出现 |

Macs 的列表栏仍是整页设置（已配对的 Mac、通知、通用、开发者、流量、关于），只有「已配对的 Mac」那几行能点开右栏；其余设置就地在列表栏里操作。

## 5. 实施落点

- `ios/project.yml`：两个 target 的设备族改为 `1,2`，并为 iPad 单独声明四向方向。
- `Views/Common/ListDetail.swift`：`ListDetailColumns`（容器、窄浮层的可见性状态机、窗口宽度测量）、`ColumnsOrStack`（分栏还是手机的栈：`Columns.applies` 看水平尺寸类与字号）、`Columns` 宽度常量、`readableWidth()`、`DetailPlaceholder`，以及列表栏里的行：`pickable` / `pickButton` / `pickedBackground` / `pickedRow`（按钮 ＋ 淡强调色 ＋ `isSelected` 特征）与 `RowCard`（没选中的行自己画的卡片底色）。
- 卡片底色（`RowCard`）照系统在侧栏里给的量出来：iOS 26 起列表栏是一块玻璃，卡片是盖在上面的一层标签色薄纱（浅色约黑 6%，深色约白 6.5%），与系统的差不超过 2 级，挨着系统自己画的行（如设置里的「添加 Mac」）看不出接缝；iOS 17–25 就是 `secondarySystemGroupedBackground`；`.plain` 的列表（历史）没有卡片，用透明（`RowCard.plain`）。量过的有 iOS 18.5 的 iPad mini、iOS 26.2 的 iPad、iOS 27.1 的 Duo（浮层与并排；浅色与深色）；其余系统版本没量，系统以后改了卡片颜色会出现细微色差，到时对一下 `RowCard` 里的数。
- 详情栏里挂在滚动视图上的 UIKit 视图要自己躲开侧栏：iOS 26 起两栏并排时，详情栏的 `UIScrollView` 铺满整个窗口，侧栏的宽度是它的左安全区（`safeAreaInsets.left`；`adjustedContentInset` 里没有，SwiftUI 的 `ScrollView` 自己处理）；SwiftUI 内容会躲开，UIKit 子视图不会。量过的：iPad Pro 11" / iOS 26.2 上窗口 834 pt、滚动视图 0…834、左安全区 330；iOS 18.5 上滚动视图就是右栏 320…834、安全区 0。请求页的下拉头（`PullHeaderView`）因此按安全区摆，见 `ios-session-history.md` S18。
- `AppStore.openFromList(_:)`：从仍在屏幕上的列表里选一条，等同手机端「回列表再选」。
- 收件箱：`InboxScreen` 经 `ColumnsOrStack` 走 `InboxColumns`（选中与 `inboxPath` 最后一项双向对应）或原栈。
- Agents：`AgentsScreen` 同样经 `ColumnsOrStack`；`AgentsColumns` 的选中与 `agentPath.last` 双向对应；标题与按钮抽成 `AgentsBar`，两种容器共用；新建任务的表单与进度页仍是 sheet，挂在 `ColumnsOrStack` 外面。
- 待办：`TodosColumns`，右栏是 `TodoProjectScreen`，选中读 `todos.opened`、写 `todos.open(_:)`；列表行去掉手机用的箭头；标题（来源菜单）抽成 `TodosBar`。
- 历史：`HistoryColumns`；`opened` 是 `HistoryScreen` 的 `@State`，两种容器共读。
- Macs：`MacsColumns`；列表是整页设置（`MacsList`），列表栏用 `.insetGrouped` 保持手机上的卡片；`opened` 同历史。
- 每个 Tab 右栏的页面都加了 `.id(<选中项>)`，换一项时不沿用上一项的 `@State`。
- 到达动效：`ArrivalLayout` 只把贴着窗口底边的标签栏当作「占用底部」；标签栏在侧边（Duo 横屏）时气泡落到导航标题。分栏里的收件箱行（`InboxRow(landsArrival:)`，只在 `selection != nil` 的分栏列表里为真）用 `ArrivalDotMarker` 向 `ArrivalDots` 登记自己的蓝点；`ArrivalSceneController` 每帧查登记簿，查得到且落在列表可见区域内就把这条气泡的落点改成蓝点，查不到仍用上面的标签或标题。

## 6. 工具栏按钮与 Duo 侧栏

2026-11-05 补充（实施计划见 `docs/plans/ios-duo-toolbar.md`）。Duo 外屏的右边有一列系统「侧栏」：状态栏的时钟 / Wi-Fi 下面是一排按钮，离拇指近。系统只把**图标或带角色的**顶栏项目放进去，纯文字按钮留在顶栏，够不着。没有公开 API 能强制，也没有「侧栏在不在」的判断，所以不做 Duo 专属分支，而是让 iOS 26+ 的顶栏按钮一律用系统写法。

### 6.1 实测规则（iOS 27.1 的 Duo 模拟器，外屏 466×678pt）

| 顶栏里放什么 | 落在哪 |
|---|---|
| `Image`、带 SF Symbol 的 `Label`（写 `.titleAndIcon` 也只显示图标）、带图标的 `Menu`、系统返回键、`ShareLink` | 侧栏 |
| 无标题的角色按钮 `Button(role: .cancel / .close / .confirm)` | 侧栏：✕ / ✕ / 蓝色 ✓ |
| `Button(role: .confirm)` 配图标 `Label`（如 `Label("Start", systemImage: "arrow.up")`） | 侧栏，蓝色图标，无障碍标签是 Label 的标题 |
| 纯文字按钮（`Button("Edit")`、`EditButton`、`Menu("Sort")`；`Button("Start", role: .confirm)` 只是蓝色药丸） | **留在顶栏** |
| `.principal` 里的内容（如待办首页的来源菜单） | 顶栏 |
| `.bottomBar` | 底栏 |

sheet 里同理：图标 / 角色按钮靠到 sheet 自己右边的一列，文字留在 sheet 顶边。外屏横屏右边也有一列；内屏竖屏没有侧栏（都在顶栏）；内屏横屏的 sheet 是居中卡片，按钮留在卡片顶栏。痛点只在外屏。

### 6.2 决策表

| 项 | 决定 | 来源 |
|---|---|---|
| 写法 | iOS 26+ 用角色按钮 / 图标；iOS 17–25 仍是文字按钮，逐字不变 | 用户定 |
| 取消 | ✕（`.cancel`） | 用户定 |
| 提交新内容（新建任务的 Start、添加待办的 Add） | 蓝色 ↑，与其他 sheet 一致；不做底部整条 CTA | 用户定 |
| 保存、完成（编辑待办的 Save、配对的 Done） | 蓝色 ✓ | 用户定 |
| 关闭（只看内容的页面：任务进度、图片画廊、资源预览） | ✕（`.close`） | 用户定 |
| 待办项目页的 Edit（只用来重排） | 重排图标 ⇅，编辑中变蓝色 ✓ | 用户定 |
| 不改 | 待办首页的来源菜单 “iCloud ▾”（`.principal`）；请求页的上一条 / 下一条 | 用户定（没选） |
| 不做 Duo 专属分支 | 靠安全区去猜侧栏在不在太脆；`.titleAndIcon` 的 Label 在普通顶栏也只显示图标，没有「一份代码两头兼顾」 | agent 设计 |
| 发送中 | 确认键换成 `ProgressView`，留在 sheet 顶栏、✕ 不动 | agent 设计 |

### 6.3 约定

新写 sheet 或全屏页的顶栏按钮，用 `Views/Common/ToolbarButtons.swift` 里的 `CancelToolbarButton`、`CloseToolbarButton`、`ConfirmToolbarButton`、`ReorderToolbarButton`，不要直接写 `Button("…")`；`disabled`、`accessibilityIdentifier` 照旧写在调用点。

- 确认键必须带图标 `Label`：无标题的 `Button(role: .confirm)` 读作 “Done”，Start / Add / Save 会被读错；文字标题加 `.confirm` 又不会进侧栏。
- 配对页完成后的 Done 在 iOS 26+ 换到 `.confirmationAction`（蓝色 ✓ 在右），之前保持原来的左侧位置。
- 任务进度页的 ✕ 放在 `.confirmationAction`，所以在 iOS 26+ 是蓝色的 ✕，与原来蓝色药丸 “Close” 的强调一致。

## 7. 暂缓

键盘快捷键（⌘1–5、↑↓、⌘↩）、指针悬停效果、附件拖放、Stage Manager 尺寸细调，记在一条项目待办里，不在本次范围。

## 8. Duo 折叠过渡的共享栏承载

五个标签保留上述导航、列表选中样式和窄浮层规则；共享栏由最外层标签容器承载。iOS 27.1 起 `RootView` 用 `AppTabs`
的稳定 `UITabBarController` / `UITab` / `UIHostingController` 承载竖向共享栏，更早系统仍用 `TabView`。
普通 UIKit 父控制器按完整 containment 生命周期承载标签控制器，并用公开的
`childForPreferredVerticalBarBehavior` 转交共享栏决策；不直接把标签控制器作为 representable 的根。
UIKit 容器获得全窗口，内部自行处理安全区；根页面同步选择、徽标和标签重选。列表与详情均保留系统标签栏，
不再按紧凑屏或辅助功能字号切换显隐（2026-11-12 用户确认）。程序同步暂停 delegate，避免默认标签回调覆盖模型或重复触发重选。
控件没有手动搬到侧面，也不按尺寸重建标签。

全局横幅 / 发送提示与标签控制器共同放在普通 UIKit 父容器内；横幅用独立且稳定的
UIHostingController，按 [.intrinsicContentSize](https://developer.apple.com/documentation/swiftui/uihostingcontrollersizingoptions/intrinsiccontentsize) 更新高度，空时不占高度，只有横幅可以点击时
接收触摸。不要在根标签容器外再叠 SwiftUI `.overlay`：同二进制产品对照中，仅恢复这层
横幅 overlay 就在首次折叠丢失整组导航按钮，背景挂载、配对 sheet 与触觉反馈对照均通过。
这是一项容器承载约束，不是延迟刷新或重建导航的补丁。

**竖向栏里按钮与标签栏抢高度（2026-11-13 用户指出）**：Duo 外屏（466×678 pt）把标签栏和页面的工具栏按钮放进右侧同一条竖向栏，
高度不够时系统默认（`automatic`，「偏向标签栏」）先收按钮：请求页的「下一条」与「更多」被并进一个系统溢出按钮「…」
（辅助功能标识 `BottomOverflowBarButtonItem`），五个标签原样占着下半条。改为按钮优先：每个标签的 `NavigationStack`
根内容挂 `prefersToolbarItemsOverTabBar()`（`AppTabs.swift`，iOS 27.1 起的 SwiftUI `toolbarVerticalCompressionBehavior(.prefersToolbarItems)`，
对应 UIKit `UINavigationItem.verticalBarCompressionBehavior`；更早系统没有竖向栏，不做任何事）。高度不够时标签栏收成「当前标签」
一个按钮，点一下展开成带文字的完整标签栏、选定后收回；页面的按钮一个不少。高度够时（Agent、待办、历史、Mac 详情只有一两个按钮）
标签栏仍是完整的五个。

- **位置有讲究**：栈的根内容和每个 `navigationDestination` 产出的页面**两处都要挂**。根上的只管之后手动压栈的页面；
  折叠时分栏换成一个新建的栈，打开的那一页一出生就在路径上（不是压进去的），拿不到根上的，系统就回到默认的「标签栏优先」。
  2026-11-14 在 Duo 模拟器上实测：内屏分栏里选中请求再折叠，外屏竖条是「‹ ‹ …」加完整五个标签，连折三次都一样；
  直接在外屏启动或自己压栈打开则正常，所以只用 `-AHOpen` 的回归抓不到。挂在 `NavigationStack` 外面或 `TabPage` 上无效
  （外屏逐处实测）。新增带栈的标签、新增被压栈的页面要照做。
- **分栏（`ListDetailColumns`，Duo 内屏、iPad）没改**：内屏横屏（669 pt 高）最多的请求页也只有「上一条 / 下一条」「更多」三个按钮，
  连五个标签放得下，键盘弹起时键盘浮在栏上，两种设置的截图一样，没有可复现的溢出；有了再加。
- **回归**：`AskHumanPersistentTabsUITests.testRequestKeepsEveryToolbarButtonBesideTheTabs`（外屏直接打开）与
  `AskHumanFoldNavigationUITests.testFoldingAnOpenRequestKeepsEveryButtonBesideTheTabs`（内屏分栏里打开、折叠展开三轮，
  不带草稿和键盘）。两条在没有这条偏好时都红（缺 `next-request`），有时绿；前一条窄窗口之外自动跳过，后一条由
  `ios/Tools/test-fold-navigation.py` 驱动真实开合。
- **上一条不是整组按钮消失的修复，整组消失还没解决**：2026-11-14 用户在 build 24 真机（iOS 27.3 Beta）上遇到「内屏横屏打开一条提问、折叠到外屏，
  竖条上一个按钮都没有（返回键也没了），只剩五个标签」。同日在 Duo 模拟器（27.2）上复现：内屏先转成竖屏、停约 1.2 秒再折叠，约一半的折叠如此
  （横屏直接折叠、转竖后立刻折叠都不出；只发生在压栈的页面上）。按钮已声明、竖条也在，是系统没有把折叠时新建的导航控制器的按钮登记进竖条。
  **根因未定，没有修复。**
- **不要用补救手法顶替根因（2026-11-14 用户明确要求，本项目不打补丁）**：build 25 带过一个 `VerticalBarRepair`（折叠后轮询竖条，没有页面按钮就把
  `hidesBackButton` 取反再设回，逼系统重新登记）。它在模拟器上有效，但那是对系统缺陷的轮询式补丁，已撤回，build 25 之后的包不带它。
  同类手法一律不加：轮询或延迟重试、翻转导航项、临时关闭竖向栏、靠私有类名探测坏状态。**不要**换掉 SwiftUI 交给导航项的 `UIBarButtonItemGroup`
  （能让按钮重新出现，但 SwiftUI 的下一次工具栏更新会越界崩溃）。手法对照表只作为证据保留在[排查记录](../investigations/ios-duo-fold-navigation.md)，
  不是实现依据。
- **回归**：`AskHumanFoldNavigationUITests.testFoldingFromTheUprightInnerScreenKeepsEveryButtonBesideTheTabs`（四轮「转竖屏、停 1.2 秒、折叠」）
  在根因修好之前是红的，保留它作为判据。

独立程序在保留原 split → stack 模型时完成十次有效开合；产品验证状态见
[排查记录](../investigations/ios-duo-fold-navigation.md)，不把独立程序通过当成产品回归通过。
More 菜单提供含标题和符号的 `Label("More", systemImage: "ellipsis")`，让系统竖向栏与
溢出菜单有完整项目标签，遵循 [Apple 的 Duo 工具栏指导](https://developer.apple.com/videos/play/tech-talks/111462/)。

## 9. 页面、底栏与条带的横向边距

2026-11-23 补充。用户在 Duo 外屏发现：系统设置里卡片的右缘贴着右侧竖条，我们的页面在竖条边上又空出一截。

**根因**：系统的 `List` / 分组表（五个列表页与系统设置）的内容边距是「安全区 ＋ 系统最小布局边距」，后者随屏变化：
iPhone 16–20pt；Duo 外屏左 20、右 0（右边是竖条，安全区已让开）；内屏竖屏 20 / 20；内屏横屏的详情栏 20 / 0、侧栏 20 / 20。
我们的 `ScrollView` 页面、底栏、条带与 sheet 内容拿不到这个边距，一直写死 16（`.padding()`）：外屏左边比系统少 4pt，
右边在竖条旁多空 16pt，同一屏里列表卡片与页面卡片左右都对不齐。

| 项 | 决定 | 来源 |
|---|---|---|
| 写法 | `Views/Common/ListDetail.swift` 的 `pageMargins(fallback:)`：iOS 27.1+ 读系统给的 `ContentMarginGuide.container`（文档说它就是系统的布局边距，Duo 上可以不对称，要求读它而不是写死数值），**用 `GeometryProxy.contentMargins(for: .container, edges: .horizontal)` 读出，再用显式的 `.padding(.leading / .trailing)` 应用**，不用系统的 `contentMargins(for:edges:)` 修饰符（它量宽有误，见下「2026-12-01 修订」）；更早的系统用 `fallback`（原来写的 16 / 12 / 20）。不自己算 `max(安全区, 常量)`，不读私有 `layoutMargins`，不往容器外层注入（27.1 以前走 SwiftUI `TabView`，注入覆盖不到）。`scenePadding` 在外屏给 16，不能用 | agent 设计；2026-12-01 起改为读值再 padding（用户定） |
| 范围 | 页面（提问、确认、请求的加载与缺失、Agent 详情、任务进度、历史详情、会话回看、引导页）、底栏与条带（回答栏、确认栏、插话栏、待办添加栏、离开条、已结束条）、sheet 内容（离开模式、配对、批注编辑、Markdown 预览）。约 20 处一次改完，保证同一屏内各处互相对齐 | 用户定 |
| 位置 | 页面上放在 `readableWidth()` **外面**：边距按容器边缘取。放进去的话，宽窗口里被限宽居中的一栏不挨着容器边缘，系统会给对称的 16，竖条旁又会空出来。纵向仍是原来的 `.padding(.vertical)` | agent 设计 |
| 旧系统 | iOS < 27.1 保持常量（16 / 12），零变化。已知限制：iPad、Pro Max 这类系统边距为 20 的机型在旧系统上仍是 16 | 用户定 |
| 不改 | 浮动胶囊与应用内横幅（有自己的间距）；`DiffView` 与二维滚动的文本预览（整行底色通栏、横向可滚，边距不是页面边距）；玻璃胶囊与输入框的内部间距 | agent 设计 |
| 回归 | 加一条只在 Duo 外屏有意义的 UI 测试（见下） | 用户定 |

**实测**（iOS 27.1 的 Duo 模拟器）：外屏的页面、底栏、条带与 sheet 内容都对齐到 20…382，与收件箱列表卡片和设置一致；
sheet 本身的左缘在 8pt，里面左 24、右 382。内屏竖屏 20 / 20，内屏横屏的详情栏左 20、右贴竖条（侧栏 20 / 20）。iPhone 17 Pro（iOS 26.2）走回落，
仍是 16 / 16，与原来的常量一致。

**回归**：`AskHumanLargeScreenUITests.testPagesBarsAndStripsStandWhereTheCardsOfTheSystemsListDo` 把页面卡片、底栏按钮、
离开条的左右缘与收件箱列表卡片比。只有系统边距不是 16 的、列表占满窗口的手机尺寸窗口（Duo 外屏）才能分出新旧，其余窗口与
iOS 27.1 以前跳过；`pageMargins()` 改回写死 16 时它在外屏上会红（`away-strip` 16 ≠ 20）。新写 `ScrollView` 页面、底栏、条带或
sheet 内容时，左右边距用 `pageMargins()`，不要写 `.padding()` / `.padding(.horizontal, 16)`；`List` 自己拿系统边距，不用加。

**2026-12-01 修订：系统的边距修饰符量宽有误，页面滑不到最底**。用户报告：iOS 上收到带 Markdown 的消息，滑到最下面滑不到底，
`ScrollView` 的 contentSize 比内容矮。

- **根因**：iOS 27.1 起的 `contentMargins(for: .container, edges: .horizontal)`（原来 `pageMargins()` 用的）**只在摆放时**把内容收窄到
  「宽度 − 边距」，**测量仍按整宽**。折行多的内容（长 Markdown 消息、长选项）按整宽量得偏矮，摆放时变窄、折行更多，实际比量到的高；
  `ScrollView` 只按量到的高度定 contentSize，最底下一截永远滑不进视口，被底栏盖着；底栏上的按钮也停在「下一题」，到不了「发送」
  （要看到最后一题才变）。`RequestRoom` 的 `fixedSize`（`ios-session-history.md` §7.3）让当前提问按它自己要的高度摆，
  错位因此表现为溢出而不是压扁。所有用 `pageMargins()` 的页面、底栏与条带都有这个错位，请求页最明显（卡片多、折行多、底栏盖着）；
  没有底栏的历史详情页在最大字号下也量到最后一行文字落在内容区下沿之外。
- **实测**（同一份带长选项的请求，原生渲染；18.5 与 26.2 上用 Web 渲染的 L 与最大字号也是 0）：最后一张卡片藏在底栏后面的高度（pt，0 = 正常）。

  | 系统 · 设备 | L（默认） | XL | XXL | 最大辅助字号 |
  |---|---|---|---|---|
  | iOS 18.5 · iPhone 16 Pro | 0 | 0 | 0 | 0 |
  | iOS 26.2 · iPhone 17 Pro | 0 | 0 | 0 | 0 |
  | iOS 27.1 · Duo | 43 | 144 | 78 | 796 |
  | iOS 27.2 · Duo | 43 | 144 | 78 | 未测 |

  改成读值再 padding 之后，27.1 的 Duo 上四档是 −1 / 0 / 0 / 0。iOS 27.1 以前没有这个修饰符，走 `fallback` 的普通 padding，
  测量与摆放同宽，不受影响，那一支的代码没有变。
- **做法**：见上表「写法」，27.1+ 读出系统边距、自己 `.padding`。首个布局先用 `fallback`，读到之后换成系统值：从首个布局到最终布局约 20 ms，
  与系统修饰符那边相当（它的首个布局也不是最终宽度，466 → 362 pt，约 17 ms 后到位）；从挂上滚动视图起逐帧采样，没有错位的帧。
  不要把边距交还给系统的 `contentMargins(for:edges:)` 修饰符，除非先确认它的测量也扣了边距（`ContentMarginGuide` 的文档没有提这一点，
  这里只记观察到的行为）。
- **回归**：`AskHumanOptionLayoutUITests.testTheLastCardCanBeScrolledOutFromUnderTheBar`：`optionWrap` 请求在最大辅助字号下上滑到头，
  页面里没有元素落在 `ScrollView` 内容末端之下，最后一个选项在底栏之上。去掉修复后它在 Duo 27.2 上红（内容末端之下 100 pt）；27.1 以前量宽
  没有错，它照常通过，所以只在 27.1 以上的 Duo 模拟器上分得出新旧。用最大字号是因为无障碍树里的元素框紧贴文字，错位要大过卡片下沿的留白才量得出。

**2026-12-06 修订：`List` 挂 `safeAreaBar` 在 Duo 分栏右侧丢失左边距**。用户在 iPhone Duo 内屏横屏分栏的待办页发现右侧卡片贴着分栏线。

- **根因**：`TodoProjectScreen` 是唯一把 `.actionBar`（iOS 26+ 内部调用 `.safeAreaBar(edge: .bottom, spacing: 0)`）挂在 `List` 上的页面
  （其余带 `.actionBar` 的页面均为 `ScrollView` + 显式 `.pageMargins()`，`MacDetailScreen` 虽是 `List` 但无底栏）。
  在 iOS 27.2 的 `NavigationSplitView` 右侧分栏里，`safeAreaBar` 包装 `List`（无论挂在 `List` 本身还是外层 `ScrollViewReader`）会把 `List`
  的左侧容器边距压成 `0pt`（卡片落在 `x = 320`，与 `320pt` 侧栏齐平），而底栏 `TodoAddBar` 仍按 `ContentMarginGuide.container` 保持 `20pt`
  （`x = 340`），导致卡片与底栏/导航标题左缘错位 `20pt`。其余四个标签页及 Duo 内屏竖屏/外屏/iPad/iPhone 均无此问题。
- **做法**：`BottomBar.swift` 的 `actionBar(forList:)` 在 `forList: true` 时改用 `.safeAreaInset(edge: .bottom, spacing: 0) { bar.readableWidth() }`
  （保留 Liquid Glass 浮动控件与底部滚动安全区，结构上避开 `List` + `safeAreaBar` 吃掉分栏左边距的框架缺陷；注意 `safeAreaInset` 不带
  `safeAreaBar` 的底部软渐隐边效，实测 `scrollEdgeEffectStyle(.soft)` 仅对 `safeAreaBar`/系统栏生效）；`ScrollView` 页面维持 `safeAreaBar` 不变。
- **回归**：`AskHumanLargeScreenUITests.testSplitViewTodoCardsAlignWithTheirActionBar` 在 Duo 27.2 横屏分栏上校验待办卡片与分栏线间距及与
  `TodoAddBar` 左右缘 1pt 对齐。
