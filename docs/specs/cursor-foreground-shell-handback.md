# Cursor 前台 Shell 超时「透明交还」（B2）规格

> 2026-12-12 更新：现行时间规则见 D11 和 §5.1。下文 12 月 11 日的实验记录保留首版阈值。

> 首版状态：**实现完成，真机 A/B 实验与正式安装包验证已通过**（静态判定、改写生成器、差分夹具、等待器与 `__bg` 兼容、hook 接入与设置说明已落地并通过测试；2026-12-11 在 Cursor Desktop 3.34.8 上做了「改写 vs 原生」对照实验，见 §10 L6：改写组在 T 准点以退出码 0 返回、不进入 Cursor 后台登记表、作业跑完、**没有唤醒回合**；对照组被收编并多出 1 个唤醒回合。随后又用本分支的正式安装包 + 用户级 hook 在同一台机器上跑了 6 个场景（任务 C）与「交还后立即结束回合」（任务 D），表现全部符合设计：交还后 agent 用 `__bg wait / status / stop` 跟进正常，回合结束时仍在跑的作业被清理且不唤醒。尚未实测：非 Run Everything 的权限模式与沙箱，见 §9）· 日期：2026-12-11 · 分支：`feat/cursor-shell-handback`（独立 Dev Worktree `../HumanInLoop-handback`）· 关联项目待办 #5
> 适用：Cursor Desktop 3.33.x–3.34.x（源码核对于 3.33.23 的 `agent-host-daemon`，真机实验于 3.34.8）· macOS · zsh。其他平台 / 其他 Shell 不改写（特性自动关闭）。
> 标记：✅ 已验证（源码 / 本机实测）· 🔶 推断（有源码依据但未端到端验证）· ❓ 未验证（实现阶段由测试或真机实验覆盖）

## 0. 一句话

对 Cursor 前台 `Shell` 调用中「声明 `timeout` > 10 s 且没有状态副作用的**纯命令**」，在 `preToolUse` hook 里把命令改写成：**原命令逐字**放进 Cursor 自己那个 zsh 的子 shell 里后台运行，由 `AskHuman __bg handback await` 在前台转发输出、返回原退出码；到达声明时限 T 时，等待器把**仍在运行**的作业「交还」给 `__bg` 登记表并正常返回。于是这次调用**从不进入 Cursor 的后台登记表**，作业结束时 Cursor 不会再发起那一轮**计费的唤醒**。

## 1. 背景

### 1.1 问题（来源①）

Cursor 的前台 `Shell` 调用在超过 `block_until_ms`（agent 声明的 `timeout`，缺省 30 s）后会被自动「收编」进后台登记表（`backgroundShellManager.adopt`）。被收编的命令一旦退出，Cursor 会**立刻同步发起一轮新的唤醒对话**（`setOnCompletionEnqueued` → `startTurn`），这一轮**单独计费**（按次套餐多扣 1 次 Request，按量套餐重发整段上下文）。

已有的 `AskHuman __bg` 只覆盖「agent 显式后台化」的命令（来源②）；来源①是 agent 以为在前台等、实际被 Cursor 偷偷收编的命令，`__bg` 管不到。详见 `docs/investigations/cursor-3.33-molten-integration.md` §3.6。

### 1.2 为什么只能在进入 Cursor 之前拦

- 唤醒在「完成入队」那一刻同步决定：创建宿主时未开启 `coalesceBackgroundWakeups`（默认 `false`），任何已进入后台登记表的任务一旦退出，`setOnCompletionEnqueued`（`daemon.cjs:16552`）当场同步调用 `startTurn(...)`。✅（`docs/investigations/cursor-3.33-molten-integration.md` §3.5）
- 唯一的静默唤醒路径是 `daemon.sock` 的 `abortAllBackgroundWork(..., { suppressWakeups: true })`，它会**强杀**运行中的进程，且属于未公开 RPC，已评估并排除（同文档 §3.5-4）。✅
- 所以**任何**「事后取消 / 静默唤醒」都不可用；只能让命令**根本不进入**登记表。
- 唯一能影响执行的杠杆是 `preToolUse` hook：`updated_input` 只允许改 `command` / `cwd` / `timeout` 三个字段；多个 hook 同时给出改写时**先到先得**。✅

### 1.3 现状数据（本机 hook 日志，约 9 小时窗口）

| 指标 | 数值 |
|---|---|
| 非 AskHuman 的 `Shell` preToolUse 事件 | 1557 |
| 声明 `timeout` > 30 s | 243（15.6%） |
| 其中「纯命令」（AST 判定） | 185（占全部 11.9%） |
| 声明较长但 < 30 s 就结束的比例 | ≈ 86%（T 多半是 agent 的「保险性」填写） |
| 实际在 T 附近被收编（耗时 ≈ T） | 2 次（T=900000 / 实耗 900009 ms；T=180000 / 实耗 180005 ms），**都是纯命令** |
| 全部命令中纯命令占比 | 87.2% |

性能基线（本机 hook 日志）：

| 项 | p10 | p50 | p90 | p99 |
|---|---|---|---|---|
| 原生 Shell 调用下限 | 84 ms | 118 ms | — | — |
| `AskHuman __agent-hook cursor activity` 一次（n=6363） | — | 23 ms | 34 ms | 228 ms |

原生 118 ms 的下限主要来自 zsh 启动、快照回放与 `dump_zsh_state`。B2 每个被改写的调用额外增加一次 AskHuman 进程启动（≈ 25–50 ms，约占全部调用的 12%）。

## 2. 目标与非目标

**目标**

1. 被接管的命令**不再进入** Cursor 后台登记表 → 作业结束不触发计费唤醒。
2. 接管时按模型声明的 T 交还。短命令与不能独立执行的命令按 §5.1 只调整外层超时。
3. **尽量不改变命令行为**：别名、函数、环境、选项、cwd、退出码、输出、行号一致；做不到的地方显式列在 §7。
4. 任何异常一律**回退到原命令**（fail-open），宁可不保护也不能让命令跑不起来或语义变化。

**非目标**

- 不接管 `timeout` ≤ 10 s 的调用，也不拆分复合命令。
- 不接管有状态副作用的命令（`cd` 非开头位置、`export`、`source`、`alias`、函数定义、赋值链等）。
- 不包装 AskHuman 自身命令。人工问答保留专用等待机制，`__bg` 调用按 §5.1 处理。
- 不处理「用户在 UI 手动点 Move to background / 运行中插话 Steer」产生的收编，它们由既有 B1+ 兜底护栏处理。
- 不做 Linux / Windows（首版）。

## 3. 决策记录

| # | 决策 | 日期 / 来源 |
|---|---|---|
| D1 | 不延长等待时间、不让 agent 改 `timeout`：「违反 agent 意图，并且可能导致 agent 性能下降」 | 2026-12-11 用户 |
| D2 | 采用 **B「透明接管超时」**：hook 改写命令，AskHuman 在 T 准点交还；否决 A（超 T 拒绝并要求改用 `__bg`）、延长等待（B/G/F）、D+、「等 Cursor 修复」 | 2026-12-11 用户 |
| D3 | 具体实现取 **B2**：原命令在 Cursor 自己的 zsh 里 fork 子 shell 执行（B1 的「子进程 `zsh -c`」会丢别名 / 函数，已否决，见 §4.1 证据） | 本规格 |
| D4 | 范围：**只接管声明 T > 30 s 的纯命令**（约 12%），先验证再扩 | 2026-12-11 用户 |
| D5 | 先写文档；测试要覆盖完整（「这个改动影响很大」） | 2026-12-11 用户 |
| D6 | 真机（Cursor 真实执行器）实验**运行前必须先向用户申请**（用户需切换到有配额的账号） | 2026-12-11 用户 |
| D7 | 实现位置：独立 Dev Worktree（主 worktree 有无关的未提交改动） | 2026-12-11 用户 |
| D8 | **开关**：跟随既有「后台完成防护」开关（`cursorDesktop.suppressBackgroundCompletionFollowUp`，默认关），**不单设子开关** | 2026-12-11 用户 |
| D9 | **形态**：采用 §5.3 的 exec + trap 形态，**开放给所有权限模式**；接受非 Run Everything 用户的权限审批变多（含 §6 的风险）；**在设置说明里写明会导致审批变多即可** | 2026-12-11 用户 |
| D10 | 备选「权限中性形态」（管道 + 仅新增 AskHuman，见附录 A）**未采用**，保留作为审批代价不可接受时的后手 | 2026-12-11 用户 |
| D11 | 更新 D1、D2、D4。安全命令 T > 10 秒时按原 T 接管，短命令只延时。不能接管的前台命令只调整超时，保留整行、调用次数和控制流。 | 2026-12-12 用户 |

## 4. Cursor 原生实现事实

> 来源：`/Applications/Cursor.app/.../agent-host-daemon/dist/bin/daemon.cjs`（3.33.23，约 24 MB 单文件）。字符偏移随版本变化，**以函数名检索**。
>
> **3.34.8 复核（真机，2026-12-11）**：会话宿主进程是 `~/.grok/runtime/<hash>/host-dist/bin/xai-grok-agent-host.cjs`（`--grok-host-server`，数据目录 `~/.grok/agent-host-daemon`），与 `daemon.cjs` 同一代码谱系（同名的 hook 加载 / 工作区信任 / Shell 执行器 / 后台唤醒）；本节事实在它上面全部复现，见 §10 L6。该宿主交给 hook 的载荷里 `cursor_version` / `model` 是 `"headless"`、`transcript_path` 是 `null`、`tool_input.cwd` 是空串、`tool_input.timeout` 就是模型声明的 `block_until_ms`；hook 进程的环境里未见 `CURSOR_CONVERSATION_ID`，会话 ID 取自载荷的 `session_id`（与 `conversation_id` 相同）。

### 4.1 Shell 执行模型 ✅

- 每次调用启动一个新的 `zsh -c <脚本>`（**非 login、非交互**：只读 `.zshenv`；用户的 `.zshrc` 里的内容靠快照回放，快照由 `zsh -ilc` 单独采集），`detached: true`（独立会话 / 进程组，`pgid == pid`）。
- stdio 为 `[stdin, stdout(pipe), stderr(pipe), fd3, fd4, fd5]`：
  - stdin：`pipeStdin = shouldBackgroundOnTimeout && !closeStdin && smartModeApproval === undefined`（`LocalShellStreamExecutor.run`）。**普通前台调用（超时转后台、非智能审批模式）下 `pipeStdin` 为真 ⇒ stdin 是一根永不写入的开放管道**（读 stdin 的命令会一直阻塞到超时）；否则为 `ignore`，且命令末尾追加 ` < /dev/null`。✅（读自源码，R11 已定）；
  - fd3：状态快照（读端）；fd4：状态回写（写端）；fd5：命令文本（以 NUL 结尾）。
- 脚本前导（`ZshState.execute`，✅ 读自 `daemon.cjs`）：`IFS= builtin read -r -d '' __cursor_command <&5`（失败则 exit 126）→ `exec 5<&-` → `builtin set -- "$__cursor_command"`（**命令文本成为 `$1`**）→ `builtin unset __cursor_command` → `builtin export PATH="/usr/bin:/bin:/usr/sbin:/sbin${PATH:+:$PATH}"` → `snap=$(command cat <&3)` → `unsetopt aliases; unalias -m '*'` → 定义 `dump_zsh_state` → `builtin eval "$snap"`（还原环境 / 选项 / 函数 / 别名）→ `{ unsetopt nounset; 还原沙箱环境变量; export PWD="$(builtin pwd)"; setopt aliases; builtin eval "$1"<后缀>; }`（**命令文本在主 shell 的大括号组里被 `eval`**；`<后缀>` = `keepBackgroundJobs` 时 ` 3<&- 4>&-`，非 `pipeStdin` 时 ` < /dev/null`）→ `COMMAND_EXIT_CODE=$?; dump_zsh_state >&4; builtin exit $COMMAND_EXIT_CODE`。
- stdout / stderr 都是管道（非 tty），`TERM=dumb`、`NO_COLOR=1`。
- **状态快照内容**（`dump_zsh_state`）：`$PWD`、**已导出**环境变量（`typeset -xp`，过滤 `*_proxy`、`CURSOR_SANDBOX`、`CURSOR_CONVERSATION_ID`、`CURSOR_REQUEST_ID` 等）、`setopt` 选项（排除 `errreturn / nounset / pipefail`）、**全部函数**（`typeset +f`）、别名（普通 / 全局 / 后缀）。**不含**未导出的 shell 变量 → 改写用的临时变量不会泄漏进下一条命令，但**函数会**（所以改写绝不定义函数）。
- **别名 / 函数是真实存在的**：本机快照约 1100 个函数、234 个别名，如 `ls='ls -G'`、`grep='grep --color=auto --exclude-dir={.bzr,CVS,.git,.hg,.svn,.idea,.tox,.venv,venv}'`、`history=omz_history`、函数 `d` / `title` / `diff` / `default`。若命令跑在**子进程 `zsh -c`**（B1）里，这些全部丢失（`grep` 会去搜 `.git` / `.venv`）→ 必须在**原生 zsh 内 fork**（B2）。
- **关闭陷阱**：zsh 退出后，若 stdio 在 **5000 ms** 内没有全部关闭（后台进程仍持有 fd），Cursor 对**整个进程组** `SIGKILL`（`killDetachedProcessGroup`，`daemon.cjs:5872`；`keepBackgroundJobs` 除外）。✅（本机 `287415.txt` 实证，见调查文档 §3.5）交还后的孤儿作业必须不持有 Cursor 的 stdout / stderr / fd3 / fd4。
- **沙箱**：沙箱内的 shell 带 `CURSOR_SANDBOX=native`（以及 `__CURSOR_SANDBOX_OWNED_ENV` 等）；请求级环境变量 `CURSOR_CONVERSATION_ID`、`CURSOR_REQUEST_ID` 每次注入（`__bg` 已用前者解析会话）。

### 4.2 超时、收编与唤醒 ✅

- 前台调用的等待上限是 agent 声明的 `block_until_ms`（缺省 30 s）。`BackgroundableIterator` 的计时器到点 → `backgroundShellManager.adopt` → 模型看到「Command exceeded block_until_ms and was moved to background … Shell ID … PID … Output will continue to be written to <path>」。
- 工具调用级执行守卫（取 agent 声明的 `block_until_ms`）：`max(tierHeadroom, blockMs + 30 s)`。接管时使用 **T + 15 s** 作为兜底。仅延时的调用按 D11 请求新上限，Cursor 自己的工具总时限仍可能先到。
- 被收编的命令一旦退出 ⇒ 同步 `startTurn` 唤醒（§1.2）。本特性的全部意义就是让命令**不进入**这条路径。

### 4.3 Hook 契约 ✅

- `ShellExecutorWithHooks.applyUpdatedInput` 只落地 `args.command` / `args.workingDirectory` / `args.timeout`；**之后**才进入 `LocalShellStreamExecutor.run` 的 tree-sitter 解析、管理员黑名单和权限判定。⇒ **权限判定看到的是改写后的命令文本**（🔶 审批弹窗显示的文本也是它）。
- 多个 hook 同时返回 `updated_input` 时，**第一个**非空者生效；各 hook 看到的都是**原始**输入（互不串联）。既有 `askhuman-timeout` hook 负责人工问答，跳过 `__bg`。同一行包含两者时保留人工问答的等待时间。
- hook 输入**没有**权限模式 / 沙箱标志字段。

### 4.4 权限判定（`shouldBlockShellCommand`）✅

> 本节回答「不开 Run Everything 会怎样」。读自 `shouldBlockShellCommand`、`getShellAutoApprovalPolicy`、`buildShellApprovalDecisionFacts`、`cmdIsAllowedByAllowlist`、`isInShellAllowlist`、`matchesShell`、`unwrapCommandWrappers`、`COMMAND_WRAPPERS`、`analyzeWithParser`（shell-parser）、`areShellRedirectsAllowlistSafeForWorkspace`、`classifyRedirectPathTarget`、`isAllowedTmpPathWithOptions`。

**解析**：tree-sitter-bash（上限 256 KB / 1 s）。**递归遍历整棵 AST**，每个 `command` 节点（含 `( )` 子 shell、管道、`if` / `for` 体、`$(…)`、`>(…)` 内的）都成为一个「可执行命令」`{name, args, fullText}`；`test_command`（`[[ … ]]`）、`declaration_command`（`export` / `typeset` …）、`unset_command`、纯赋值**不是** `command` 节点。解析失败（`ERROR` 节点、带反引号的命令替换等）⇒ `parsingFailed`。

**判定**（`approvalMode` ∈ `unrestricted` / `allowlist` / `ask-every-time`；另有沙箱策略 `userConfiguredPolicy`）：

| 模式 | 行为 |
|---|---|
| Run Everything（`unrestricted`） | 免审（不依赖解析结果；硬拒绝与管理员 / 团队黑名单仍按改写后的文本判定） |
| Allowlist（非沙箱） | 每一个解析出的简单命令都要命中某条 `Shell(...)` 白名单（前缀匹配：`entry` 等于命令名，或 `command.startsWith(entry + " ")`；`env` / `time` / `nohup` / `timeout` / `xargs` / `nice` / `stdbuf` / `caffeinate` / `command` 等 wrapper 会先剥掉；路径形式的命令名同时生成 basename 形式）；**并且**所有重定向必须「白名单安全」，否则**整条命令里没有任何命令算命中 → 弹审批**；解析失败 / 无命令 ⇒ 弹审批 |
| Ask every time | 自动批准只存在于 `unrestricted` / `allowlist` 两种模式 ⇒ **原生就是每条都弹**，与白名单无关 |
| 沙箱自动运行（`allowlist` + 沙箱策略） | 命令被判为 `preapproved`（请求策略 ≤ 用户沙箱策略），**不看白名单**，在沙箱里直接运行；环境带 `CURSOR_SANDBOX=native`；若请求 `insecure_none`（需要出沙箱）则回到白名单判定 |

**「白名单安全重定向」**只有三类：`/dev/null`；对安全 fd 的复制（`2>&1`）；**字面量**目标路径（不含 `$ ~ * ? [ { ( # ^` 反引号，不以 `=` 开头）且落在工作区或系统 tmp（macOS：`/private/tmp/`、`/private/var/folders/`；且不在 home 下、不在 `.git` 等受保护位置）。**目标里有变量展开一律不安全**；关闭 fd（`3>&-`）与 `<>`、process substitution 目标同样不安全。

**审批弹窗**：列出「未在白名单」的命令并提供「加入白名单」；用户加入的是**前缀条目**。（🔶 弹窗展示的命令文本是改写后的文本，真机核对见 R1。）

## 5. 设计（B2）

### 5.1 前台等待时间和接管范围

启用 `cursorDesktop.suppressBackgroundCompletionFollowUp` 的 macOS 实例处理完整的 Cursor 主代理 `preToolUse` Shell 输入。原生后台请求、未等待的后台操作、人工插话和回合结束守卫仍优先。模型省略等待时间时，普通前台调用在 hook 收到的 `tool_input.timeout` 为 30,000 毫秒。缺失或非正超时仍走原生后台拦截。

T 为模型给的正等待时间。按语法树识别真实的 AskHuman 调用，包括包装命令和至多三层 `sh -c`。仅在参数中提到 AskHuman 不算调用。人工问答与 `__bg` 同行时，人工问答的专用超时优先。

| 输入 | 处理 |
|---|---|
| 纯命令，T > 10 秒 | 原 T 交还，Cursor 使用 T 加 15 秒兜底。保留原先已覆盖的长命令行为。 |
| 纯命令，0 < T ≤ 10 秒 | 仅将 Cursor 超时设为 20 秒。 |
| 无法安全放进子进程的普通命令，含单独或复合的 `AskHuman __bg` | T ≤ 20 秒时给 20 秒，T > 20 秒时给 T 加 min(T, 30 分钟)；含 `AskHuman __bg wait` 时至少覆盖等待预算（单次上限 30 分钟）加 15 秒兜底余量。正好无需改动时忽略。 |
| 其他 AskHuman 调用、空输入、过大、解析失败或后台语法 | 不改动。 |

仅延时时只输出 `updated_input.timeout`，不重复发送命令、不创建作业目录，也不要求模型拆开执行。保留原有目录、导出变量、条件与管道。新上限不是固定等待时间，命令提前结束就直接返回。延时无法保证防止所有唤醒。比如原 T 为 8 秒，实际跑了 22.599 秒，提升到 20 秒后仍可能被 Cursor 收编。

任何一步出错（解析、IO、序列化）⇒ **不输出任何 `updated_input`**（fail-open），命令原样执行。

**顺序**：门槛判定与作业目录的创建发生在**所有 deny 之后**——既有的 B1+ 护栏 deny、人工插话（interjection）deny 优先，只有「没人拒绝」的调用才会走到这里，所以被拒绝的调用不会留下作业目录。

**日志**。守护进程以 `component=handback` 默认仅记录内部失败类原因（`executable_path` / `job_directory` / `render`）；设置 `ASKHUMAN_HANDBACK_TRACE=1` 时一并记录常规 `rewritten`、`extended` 与 `skipped`。仅记录动作、固定原因标签、作业标识或新超时，不记录命令内容。

### 5.2 「纯命令」静态判定（AST，tree-sitter-bash `=0.25.1`，复用 `shell_safety.rs`）

纯 = 把命令放进子 shell 执行，**除输出与退出码外没有任何对父 shell 可见的效果**。必须全部满足：

| 规则 | 说明 |
|---|---|
| 语法干净 | `tree.root_node().has_error()` 为假；含 zsh 专有语法（glob 限定符、`=(…)`、`foreach`、`repeat`、`&!`）会产生 `ERROR` ⇒ 不纯；含 NUL（Cursor 以 NUL 结尾传命令）⇒ 不纯；zsh 专有控制词（`repeat` / `foreach` / `end` / `coproc` / `select` / `always` / `function`）即使没产生 `ERROR` 也不纯（tree-sitter 看不见它们带的命令） |
| 无状态变更内建 | 在**子 shell / 命令替换 / 进程替换之外**不含 `cd`（**开头的 `cd X &&` 例外，见下**）、`pushd` / `popd` / `dirs`、`export`、`unset`、`set` / `setopt` / `unsetopt`、`alias` / `unalias`、`source` / `.`、`eval`、`exec`、`trap`、`umask`、`ulimit` / `limit` / `unlimit`、`typeset` / `declare` / `local` / `readonly` / `integer` / `float`、`read` / `vared`、`let`、`getopts`、`shift`、`wait` / `fg` / `bg` / `jobs` / `disown` / `suspend`、`emulate`、`autoload` / `zmodload` / `zstyle` / `bindkey` / `compdef` / `hash` / `rehash` / `unhash` / `enable` / `disable` / `unfunction`、`return`、`fc` 等（完整清单见 `classify.rs`）。`command` / `builtin` / `noglob` / `nocorrect` / `time` 之后的词按真实命令判定。zsh 把管道的**最后一段**放在当前 shell 里执行，所以管道里的状态内建同样不纯 |
| 无顶层赋值 | `x=1`、`x=1; cmd`、`export` 链 ⇒ 不纯；命令前缀赋值 `FOO=1 cmd`（作用域限于该命令）允许 |
| 无函数定义、无 `&`、无 `coproc` | `&` / `nohup … &` 是来源②的事。**`exit` 允许**：子 shell 里的 `exit N` 会触发 EXIT trap，状态码照常落盘（zsh 5.9 实测 ✅）；原生的 `exit` 会跳过状态回写，而纯命令本来就没有状态可回写 |
| 命令名可静态确定 | `$cmd args`、`${…}` 作命令名 ⇒ 不纯（无法做运行时守卫）。**例外**：词里有**字面量** `/`（`$HOME/bin/tool`、`"$(pwd)/run.sh"`）⇒ 无论展开成什么都是路径，不可能是内建 / 函数 / 别名，放行 |
| 开头 `cd X &&` | 仅当第一个语句是 `cd <一个词>`，其后是 `&&`（整条是左结合的 `&&` 链）、`;` 或换行时，把 `cd X && ` / `cd X; ` / `cd X⏎` **留在原 shell**（cwd 持久化），只包装其后的部分；`cd X && A \|\| B`、`cd X && A; B` 这类拆开会改变控制流的不拆，整条按「含 `cd`」判不纯。**结尾的重定向 / 管道**（`cd X && make 2>&1 \| tail`）：tree-sitter-bash 把结尾的重定向挂到整条 `&&` 链上（`redirected_statement` 包着 `list`，后面再接管道时又被 `pipeline` 包住），树形与 zsh 的实际结合方式（`cd X && { make 2>&1 \| tail }`）不同；拆分按**文本**位置做（`&&` 链第二个操作数的起点），并要求这一层（不在子 shell / 命令替换 / 复合命令里的）所有 `&&` / `\|\|` 连接符都是 `&&`，所以这个树形怪癖既不会让常见写法失去保护，也不会放过 `\|\|` |

（位置参数 / 特殊参数**不**构成限制：子 shell 继承 `$1`（= 命令文本本身）、`$@`、`$?` 等。）

**运行时守卫**（§5.3 的 `[[ … ]]`）补足静态判定看不到的用户环境：对**在 shell 本体里运行**的每一个**不同命令名** `n`（子 shell / 命令替换内的不用守卫，它们的效果本来就到不了父 shell；只对匹配 `[A-Za-z0-9_.+-]+` 的裸命令名生成守卫；含 `/` 的路径形式命令不会命中函数 / 别名，跳过；含其他字符的命令名 ⇒ 不纯）——

- `n` 是 shell **函数**（`${functions[n]-}` 非空）⇒ 走原生分支（函数可能改 cwd / PATH，例如 `nvm`、`z`；子 shell 里的改动会丢）；
- `n` 是**别名**（`${aliases[n]-}` 非空）⇒ 走原生分支。别名展开可能以状态变更内建开头（`alias proj='cd ~/proj'`），在 `[[ ]]` 里用模式去判断「展开后是否状态变更」依赖 `KSH_GLOB` 等选项、很脆弱，所以取最保守的**严格守卫**：任何别名都不接管。代价是 `alias python=python3` 这类无害别名的命令也走原生分支（少一份保护，不会错）。

`$functions` / `$aliases` 在普通 `zsh -fc` 里无需 `zmodload` 即可用（zsh 5.9 实测 ✅）。

### 5.3 改写形态

记：`A` = AskHuman 可执行文件**绝对路径**（单引号转义）；`D` = 作业目录（hook 创建，绝对路径，§5.5）；`T` = 声明的 `timeout`（ms）；`PREFIX` = 被拆出的开头 `cd X && `（若有）；`ORIGINAL` = 原命令（或拆掉 `PREFIX` 后的剩余部分）**逐字节不变**。

```zsh
PREFIX if [[ -n ${ZSH_VERSION-} && -z ${CURSOR_SANDBOX-} && -x 'A' <函数/别名守卫> ]]; then ( __ah_d='D'; builtin trap 'builtin print -r -- $? >|"$__ah_d/exit"' EXIT; builtin exec 3>&- 4>&- >>"$__ah_d/stdout.log" 2>>"$__ah_d/stderr.log" || builtin exit 126; ORIGINAL
) &
'A' __bg handback await --dir 'D' --ms T --pid $!
else
ORIGINAL
fi
```

（实现：`src-tauri/src/cursor_bg/handback/rewrite.rs`；`AskHuman __bg handback explain` 打印任意命令的判定与改写文本。）

要点：

1. **`ORIGINAL` 在第一行**：前缀（`if … then ( … ;`）全部写在同一行，不插入换行 ⇒ 运行时错误信息里的 `(eval):N:` 行号与原生一致（原生分支的那一份在后面，行号偏移，只影响回退路径）。
2. **fork 在 Cursor 自己的 zsh 内**（`( … ) &`），别名 / 函数 / 环境 / 选项 / cwd 全部继承。
3. **`exec` 只带重定向**：stdout / stderr 追加到作业目录里的两个文件（`>>`：hook 预先创建了文件，且用户快照里可能有 `noclobber`），**关闭 fd3 / fd4**（否则孤儿作业持有 Cursor 的状态回写管道，触发 5 s 关闭陷阱）。stdout 与 stderr 分文件，保持 Cursor 的 `stdout` / `stderr` 字段与原生同构。**不重定向 stdin**：zsh 5.9 的 `( … ) &` 在非交互 shell 里**不会**把 stdin 改成 `/dev/null`（实测 ✅），作业继承 `builtin eval "$1"` 当时的 stdin——`pipeStdin` 为真时是 Cursor 的开放管道、否则是 `/dev/null`——与原生逐字节一致（R11）。
4. **失败要响**：zsh 里失败的 `exec` 重定向**不会**终止子 shell（实测 ✅，返回 1 后继续往下跑，输出会漏回 Cursor 的管道），所以 `|| builtin exit 126` 必须有；`trap` 先于 `exec` 安装，这样 126 也会落进 `exit` 文件，等待器照常报告（zsh 自己的 `no such file or directory: …` 诊断出现在原 stderr 上）。
5. **退出码经 `EXIT` trap 写文件**：覆盖所有终止路径——最后一条命令的状态、`exit N`（实测 ✅）、被信号杀死的子进程 `128+n`。纯命令里不允许 `trap`，所以不会被覆盖。
6. 等待器**在前台**运行：它的退出码就是整条命令的退出码（原生 epilogue 的 `COMMAND_EXIT_CODE=$?` 照常工作，状态回写 `dump_zsh_state` 照常执行）。
7. 全部临时变量（`__ah_d`）**不导出**，不会进入状态快照；不定义函数；所有模板里的内建都带 `builtin` 前缀，不受用户别名 / 函数影响。
8. 守卫不成立（沙箱 / 非 zsh / AskHuman 不可执行 / 命中函数别名守卫）⇒ 走 `else`，**原命令原样在原 shell 里跑**。
9. `updated_input.timeout = T + 15000`（§4.2）。
10. 渲染后的整段文本会再用 tree-sitter-bash 解析一遍，**有 `ERROR`（例如原命令以续行符结尾会把 `)` 吞掉）就放弃改写**；路径含控制字符也放弃。

**Cursor 侧看到的 `command` = 上面整段文本**（权限判定、审批弹窗）。原命令的每个简单命令仍出现在 AST 里并参与判定（**不遮蔽权限检查**）。相对原命令，权限检查多看到 **`exec`、`trap`、`exit`、AskHuman 四个简单命令**（`builtin` 是 Cursor 认得的 wrapper；单测对拍 ✅）。

**已验证（2026-12-11，zsh 5.9 / macOS 27.2.1 arm64）** ✅：模板通过 `zsh -n`；`builtin eval` 下 stdout / stderr 分流正确；退出码经 trap 文件传递正确（`false` → 1、`sh -c 'exit 7'` → 7、`sh -c 'kill -TERM $$'` → 143、`exit 7` → 7、失败的 `exec` 重定向 → 126）；管道、`&&` / `||`、heredoc、行尾注释均正常；第 2 行的 `command not found` 报 `(eval):2:`、`$LINENO` 在第 1 行为 1，与原生一致；后台子 shell 在外层 `zsh -c` 退出后继续存活；`( … ) &` 不改 stdin。真实等待器的行为见 §10 的 L2。

### 5.4 等待器：`AskHuman __bg handback await --dir D --ms T --pid PID`

事件驱动，**不轮询**（AGENTS.md：不得用轮询 / 延时重试当修复）：

| 事件 | 机制（macOS） |
|---|---|
| 作业输出增长 | `kqueue` `EVFILT_VNODE`（`NOTE_WRITE \| NOTE_EXTEND`）监视 `stdout.log` / `stderr.log`，增量读出后写到自己的 stdout / stderr |
| 作业退出 | `kqueue` `EVFILT_PROC` `NOTE_EXIT`（`--pid`） |
| 交还时限 | `kqueue` `EVFILT_TIMER` / 或等价的单次定时 |

等待器是**预路由**的（`cli::dispatch` 的早分支，与 `__bg __shim` 一样跳过 `routing::prepare`）：它只用 argv 里写明的东西，不碰 `state_dir()`，每次被接管的调用都会启动一次，所以要尽量轻。

流程：

1. 启动：打开 `stdout.log` / `stderr.log`（打不开 ⇒ 以 126 退出，与失败的 `exec` 重定向同码）；创建 kqueue，监视两个日志（`EVFILT_VNODE`）与作业进程（`EVFILT_PROC` `NOTE_EXIT`）。作业进程已不存在、或 `exit` 文件已存在 ⇒ 视为已退出（快命令常在等待器启动前就结束，且作业子 shell 此时可能还是未被 Cursor 的 zsh 回收的僵尸）。
2. **到达即转发**：每次被唤醒先把两个日志里新增的字节原样写到自己的 stdout / stderr 并立即 flush（不缓冲整段，不做 UTF-8 转换）；写失败（管道读端已关）⇒ 停止该流的转发，不影响等待。T 从**等待器启动**起算（比 Cursor 自己的计时晚约 0.1–0.3 s，远小于 `T + 15 s` 的余量）。
3. **作业先退出**：排空两个文件 → 读 `exit` 文件 → 删除作业目录（只删含 `spec.json` 且目录名以 `bg-` 开头的目录）→ 以该退出码退出。`exit` 文件缺失说明作业子 shell 没来得及运行 `EXIT` trap，只可能是被 `SIGKILL` 杀掉 ⇒ 向 stderr 打一行诊断并报告 **137**（与被 SIGKILL 杀死的命令在原生下的 `$?` 一致）。
4. **到达 T 作业仍在运行** ⇒ 交还，顺序固定：
   1. 读 `spec.json`；
   2. **专属进程组检查**：`getpgid(job) == getsid(job) == getpgrp()`（即这是 Cursor 用 `setsid` 为本次调用开的组）。不满足 ⇒ **不交还**（`__bg stop` 会 `killpg`，绝不能杀到别人），向 stderr 打一行说明并继续等待，退回原生行为；
   3. 再排空一次，记下两个日志已转发的字节数；
   4. 登记（§5.5）：`handback.json` → 两个读游标 → `meta.json`（**最后**写，之后 `__bg` 才看得见）；
   5. **零超时复查**：登记期间作业是否退出了（`exit` 文件存在，或 kqueue 里已有 `NOTE_EXIT`）。是 ⇒ **回滚登记**并按「作业先退出」处理（agent 不会看到一个已经结束的「后台作业」）；
   6. 打印提示（stdout；若已转发的 stdout 不以换行结尾，先补一个换行）并以 0 退出。
5. 等待器自身被信号终止：作业继续写文件、`exit` 文件照常落盘；Cursor 侧由 `T + 15 s` 的 fail-safe 收编（退回原生行为）。zsh 主进程随之得到 137，调用以 137 结束。
6. 参数错误 ⇒ 2 并打印用法。

### 5.5 作业目录、登记与交还

- **目录**：沿用 `__bg` 的会话目录布局 `<state>/cursor-bg/<session_id>/<job_id>/`，由 **hook 在改写前创建**（`0700`）；`session_id` 是 hook 解析出的会话 ID（与 `__bg` / `clean_session` 同一身份），`job_id` 为 hook 生成（`bg-` + 8 位十六进制，沿用 `generate_job_id`）。命令从未真正执行（审批被拒 / 中止）时留下的空目录由 `clean_session` 在回合结束时清理。
- **文件**（`handback/job.rs`、`handback/registry.rs`）：hook 预先写入 `spec.json`（`session_id`、`job_id`、原命令、`cwd`、`started_at_ms`，等待器交还时据此生成 `meta.json`，使「从未启动的目录」不会被 `__bg list` 当成作业）与两个空日志（`0600`）；作业写 `stdout.log`、`stderr.log`、`exit`（纯文本整数）；交还时等待器写 `handback.json`（标记：这是交还作业，输出在两个文件里）、`cursor.stdout.offset` / `cursor.stderr.offset`（读游标，初值 = 已转发的字节数）、最后写 `meta.json`（`JobMeta`：`job_id`、`session_id`、`label` 空、`command` = 原命令、`cwd`、`pid` = 作业子 shell、`pgid` = 本次调用的进程组、`process_start_sig`、`started_at_ms`）。**不改 `JobMeta` 结构**：「是不是交还作业」由 `handback.json` 是否存在决定，且它先于 `meta.json` 落盘，所以任何看得见作业的人也看得见读取方式。
- **登记发生在打印提示之前**：agent 永远不会看到一个尚未登记的作业。
- **交还时的输出**（stdout，退出码 0，措辞对照原生收编提示）：

  ```
  [AskHuman handback] The command is still running after <T/1000>s. It was NOT moved to Cursor's background registry; it continues as AskHuman job <job_id> (pid <pid>).
  Output so far is shown above and keeps being written to <dir>/stdout.log and <dir>/stderr.log.
  Next: <program> __bg wait <job_id>  (default 10s, --timeout up to 30m)  |  <program> __bg status <job_id>  |  <program> __bg stop <job_id>
  ```
- **`__bg` 兼容**（`cursor_bg.rs` 里的 `OutputSource`）：`status` / `wait` / `stop` / `kill` / `list` / `clean` 对交还作业：
  - 输出：先读 `stdout.log` 再读 `stderr.log`，各有自己的游标；只有 stderr 有内容时才加 `[stdout]` / `[stderr]` 小标题；`--tail N` 是**每个流**各取 N 行；`--until <regex>` 匹配任一流的未读部分；`status` / `wait` 多打一行 `stderr_file:`；
  - 退出状态：`exit.json`（`stop` / `kill` 写的）优先，缺失时回落到 `exit` 文件；
  - `pgid` 即 Cursor 那次调用的进程组（每次调用独立一组，`killpg` 只会杀这个作业树）；存活判定看作业子 shell（`pid` + 进程指纹），不看组里的其他成员；
  - `clean_session` 在回合真正结束时与其他 `__bg` 作业一样整组清理（已由 `agents/stop.rs` 调用）。
- **孤儿作业的 fd 卫生**：作业只持有继承来的 stdin（与原生一致，见 R11）、两个日志文件，fd3 / fd4 已关闭，fd5 在 Cursor 的前导里本来就已关闭 ⇒ zsh 退出后 stdio 在 5 s 内必然全部关闭，作业**不会**被 Cursor 的进程组 `SIGKILL` 波及。

### 5.6 运行时守卫与失败开放（汇总）

| 情形 | 处理 |
|---|---|
| hook 侧：开关关 / 非 macOS / 非前台输入 / 解析失败 / 目录创建失败 / 找不到 AskHuman | 不改写，原命令原样 |
| 运行时：`CURSOR_SANDBOX` 非空 / 非 zsh / AskHuman 不可执行 | `else` 分支，原命令原样（原生行为） |
| 运行时：命中函数 / 别名守卫 | `else` 分支，原命令原样 |
| `exec` 重定向失败（磁盘满 / 目录被删） | 作业以 126 退出，等待器报告失败并以 126 退出；**响亮失败**，不静默跳过 |
| 等待器异常退出 | 作业继续；`T + 15 s` 后 Cursor 按原生收编（退回旧行为，仍有 B1+ 护栏） |
| 命令从未执行 | 空目录在回合结束清理 |

### 5.7 配置与文案

- **无新增配置项**（D8）：随 `cursorDesktop.suppressBackgroundCompletionFollowUp` 开关一起生效；该开关本身默认关，所以只影响主动开启防护的用户。
- **设置说明**（`CursorDesktopSettings`，中英文）追加一句：开启后，对声明超过 10 秒的纯命令，AskHuman 会接管等待，短命令和不能接管的普通命令按 §5.1 调整等待上限；**在「Run Everything」之外的权限模式下，这类命令可能多出权限审批**（命令文本会被包装，并包含 `exec` / `trap` 与 AskHuman）。（D9）
- **rules**（`prompts.rs` 的 `cursor_bg_protocol_rule`）基本不变：交还提示自带 `__bg wait/status/stop` 用法，且开启防护时规则里本来就教了 `__bg`。

## 6. 权限审批影响（已被接受的代价，D9）

改写后的文本相对原命令多出：`exec`、`trap`、`exit`、`AskHuman` 四个简单命令（`builtin` 前缀会被剥掉；`[[ … ]]`、赋值、trap 字符串里的 `print` 不计），以及指向变量路径的文件重定向（不安全重定向）和 `3>&- 4>&-` 关闭重定向。

| 模式 | 影响 |
|---|---|
| Run Everything | 无 |
| 沙箱自动运行 | 预批准，不弹；运行时 `CURSOR_SANDBOX` 非空 ⇒ 走 `else` = 原生行为（**无保护但无风险**） |
| Ask every time | 数量不变（本来每条都弹）；弹窗文本变长（原命令出现两次） |
| Allowlist（非沙箱） | **被接管的调用（约 12%）每次都弹审批，且靠配规则消不掉**：变量路径重定向是「不安全重定向」，整条命令里没有任何命令算白名单命中。弹窗还会把 `exec`、`trap`、`exit` 列为「未在白名单」并提供「加入白名单」——**用户一点就把「任意命令」放进了白名单**（`exec` 不在 wrapper 列表，`trap '…'` 的字符串内容不被解析），而放行后**仍然会弹**（因为重定向问题） |

结论（用户已决定接受）：该特性与「Allowlist 且不愿多审批」的使用方式**天然冲突**；设置说明里写明即可。若实际使用中代价不可接受，改用附录 A 的权限中性形态。

## 7. 与原生行为的兼容性矩阵

| 维度 | 原生 | B2 | 判定 |
|---|---|---|---|
| 别名 / 函数 / 环境 / 选项 | 继承自快照 | fork 继承 | 一致 |
| cwd 持久化（`cd X && …`） | 持久 | 开头 `cd` 留在原 shell | 一致 |
| 其他 shell 状态变更 | 持久 | 纯命令定义里排除 | 一致（不接管） |
| stdout / stderr | 两条管道，到达即转发 | 两个文件 + 事件驱动转发 | 内容一致；跨流相对顺序为事件到达顺序（与原生同量级的不确定性） |
| 退出码 | `$?` | EXIT trap → 文件 → 等待器退出码 | 一致（信号杀死 `128+n`） |
| 错误行号 `(eval):N:` | 行 1 起 | `ORIGINAL` 仍在第 1 行 | 一致（回退分支偏移） |
| stdin | `pipeStdin` 时是管道（普通前台调用默认如此）；否则 `/dev/null` | 不重定向：作业继承 `eval` 当时的 stdin（zsh 的 `( … ) &` 不改 stdin） | 一致（读 stdin 的命令同样阻塞到 T，然后被交还；交还后没有任何写入方，与原生被收编后无人写入同） |
| tty | 非 tty | 非 tty | 一致 |
| `$$` | 主 zsh pid | 同（子 shell 内 `$$` 不变） | 一致 |
| 进程树 | `zsh → 命令` | `zsh → ( 子 shell ) → 命令`，外加 AskHuman 等待器 | 差异（`pkill -f` 之类按命令行匹配时，原生同样会匹配到 zsh -c 的命令行） |
| 耗时 | 118 ms 下限 | +≈ 25–50 ms（一次 AskHuman 启动）+ 退出时的文件读取 | 新版 140 对隔离实测，新增开销中位数 10.45 ms，P90 为 14.40 ms |
| 超时到点 | Cursor 收编并提示 Shell ID | 交还并提示 `__bg` job id | 语义等价（命令仍在跑，agent 稍后查询）；**区别**：不再触发唤醒轮 |
| 回合结束时作业仍在跑 | 留在 Cursor 登记表里继续跑，退出时唤醒下一回合（计费） | 回合结束时 `clean_session` 整组清理，不唤醒 | **差异（有意，与 `__bg start` 的任务附着语义一致）**：agent 想让作业跑完，就要在回合内 `__bg wait`。真机任务 D 实测：最终回复落库后的第一次采样（间隔 3 s）里，作业与子 shell 已全部消失、会话目录已删，之后 190 s 没有任何新回合 |
| 用户点「Move to background」/ Steer | Cursor 收编等待器这次调用 | 同：等待器连同作业被收编 | 与原生等价（由 B1+ 兜底） |
| Stop / 中止 | 杀进程组 | 同（等待器、子 shell、作业同组） | 一致 |
| 沙箱 / 非 zsh / 无 AskHuman | — | `else` 分支 = 原命令 | 一致 |
| 磁盘 | 管道在内存 | 日志落盘（回合结束清理） | 差异（极端洪泛输出的磁盘占用，见 §9） |
| 命令结束后残留的子进程（脚本里的 `cmd &`） | zsh 退出后若它们还握着 stdout / stderr 管道，Cursor 等 5 s 后杀整个进程组 | 它们握的是日志文件而不是 Cursor 的管道，调用立刻结束，**不会被杀**，继续存活 | 差异（R14）：原生里这类残留要么被 5 s 陷阱杀掉，要么（`nohup … >/dev/null 2>&1 &` 之类）本来就存活；改写后前一类也会存活。纯命令本身不含顶层 `&`，只有被调用的脚本自己后台化时才会遇到 |
| `exit N` 命令 | 直接结束 zsh，**跳过**状态回写（`dump_zsh_state`） | `exit` 在子 shell 里，主 shell 照常回写状态 | 差异（无害）：`cd X && exit N` 这类写法下，改写后 cwd 会被保留，原生不会；`exit` 不在 `STATEFUL_BUILTINS` 里是有意的（它在子 shell 里语义不变） |
| 等待器启动失败（二进制损坏等） | — | 作业已 fork 并继续跑，调用以等待器的失败码结束 | 已知（R13）：与 hook 用的是同一个二进制，hook 能跑才会改写；`-x` 守卫挡住「不可执行」，其余视为安装损坏 |

## 8. 性能

- 热路径新增：hook 侧 AST 解析 + 创建目录 + 序列化（预期 ≪ 1 ms 量级，L7 实测）；运行时新增：一次 AskHuman 进程启动（≈ 25–50 ms，取自既有 hook 启动耗时）+ 子 shell fork + 事件注册（μs 级）。
- 输出延迟：事件驱动，写入到转发之间只有一次 `kqueue` 唤醒 + `read`/`write`（亚毫秒级）。
- 空闲开销：等待器阻塞在 `kqueue`，**0 CPU**。
- 大输出：吞吐受文件系统 + 两次拷贝限制，测试里用 30 MB 输出对比原生。

**实测（2026-12-11，本机，dev 构建的测试二进制，`handback::lab`）**：琐碎命令（`true`）的 7 次中位耗时原生 19 ms、改写 36 ms（多出一次等待器进程启动 + 文件读取，≈ +17 ms；正式构建的 AskHuman 启动更重，以安装后的实测为准）；30 MB 输出原生 31 ms、改写 274 ms（落盘 + 两次拷贝，极端输出量下的上限，可接受）；T 与命令耗时贴得很近的竞态（命令固定跑 0.5 s，T 取 440–640 ms、每 20 ms 一档，共 10 次）：5 次交还、5 次正常完成，两侧都没有丢输出、没有重复输出、没有悬挂。

## 9. 风险与未验证项

| # | 项 | 状态 | 处理 |
|---|---|---|---|
| R1 | Cursor 弹窗实际显示的是否为改写后的文本 | 🔶 未实测 | 真机实验用的是 Run Everything 账号，没有审批弹窗；Allowlist / Ask every time 需要另换账号核对（D9：只在设置说明里写明审批会变多）。间接证据：`updated_input` 在真机上确实落地（实验 A 的改写生效），而权限判定在它之后（§4.3） |
| R2 | Cursor 内置 tree-sitter-bash 版本对改写文本的解析结果（是否出现 `ERROR`、解析出的命令集合） | ❓ 未核对 | 用同版本 grammar 做对拍单测（L1）；真机实验没有采集 `parserCommandCount` 日志 |
| R3 | 沙箱内 AskHuman 能否执行、状态目录是否可写 | ❓ 未实测 | 运行时 `CURSOR_SANDBOX` 守卫已规避（改写文本的 `else` 分支原样执行原命令，L2 夹具覆盖）；真机实验的 Run Everything 账号 `CURSOR_SANDBOX` 为空、走的是改写分支，沙箱下的「预批准」与回退分支没有在真机上看过 |
| R4 | `zshexit` / `TRAPEXIT` 等用户 rc 钩子在子 shell 退出时的行为（可能覆盖或重复我们的 EXIT trap） | ❓ | 差分测试加入带 `zshexit` 的快照 |
| R5 | 用户函数 / 别名守卫的覆盖面（运行时动态定义的函数、`autoload` 桩函数） | 🔶 | `autoload` 桩函数也是 `$functions` 条目，会被守卫命中（保守走原生） |
| R6 | 极端洪泛输出占满磁盘 | ❓ | 回合结束清理；`__bg status` 对超大日志告警；必要时加上限（首版不做，列入后续） |
| R7 | Cursor 升级后执行模型变化（前导、fd 布局、5 s 陷阱） | 🔶 | 差分测试夹具复刻前导；`doctor` 不做版本探测（不做私有探测），靠测试在升级后失败来发现 |
| R8 | 与第三方 hook 的 `updated_input` 抢占 | 🔶 | 先到先得，落选则等于未改写（安全） |
| R9 | 审批变多 / 弹窗诱导放行 `exec`、`trap` | ✅ 已知，已接受（D9） | 设置说明写明；附录 A 为后手 |
| R10 | 作业持有的子进程在 zsh 退出后继续运行时的归属（进程组、`clean_session` 杀组） | 🔶 | 集成测试覆盖 `killpg` 范围只含该次调用 |
| R11 | 原生 stdin 是管道还是 `/dev/null` | ✅ 已解决（源码 + 真机） | 源码：`pipeStdin = shouldBackgroundOnTimeout && !closeStdin && smartModeApproval === undefined`；改写不重定向 stdin，作业继承 `eval` 当时的 stdin，与原生一致（`( … ) &` 不改 stdin，实测）。真机（实验 A）：交还后作业继续持有 Cursor 的 stdin 管道读端，调用仍在 T 准点收尾、会话照常往下走（Node 的 `close` 事件只等 stdout / stderr / fd3-5，不等 stdin）|
| R12 | Cursor 的 `postToolUse` / 其他 hook 看到的 `command` 可能是**改写后**的文本 | ✅ 已解决（真机） | 真机：Post 的 `tool_input.command` 是**改写后**的文本；`tool_output` 是 `{"output": …, "exitCode": 0}` 的 JSON 字符串（`output` 里含交还提示），另有 `duration`（毫秒，实验里 35377）。AskHuman 对 Post 只做「清除当前工具」（`registry.rs`），不读 `command`，所以**不需要**还原原命令；Pre 阶段的活动展示看到的仍是原文 |
| R13 | 等待器启动失败（二进制在 hook 与执行之间被替换 / 损坏）时，作业已经 fork 并继续跑，调用却以失败码结束，agent 可能重试 ⇒ 命令执行两次 | 🔶 已知 | 改写只在 hook 刚成功运行同一个二进制之后发出；`-x` 守卫挡住「不可执行」；安装脚本是原子替换。不为这种情形增加模板复杂度 |
| R14 | 命令结束后残留的、握着日志文件的子进程不会被 Cursor 的 5 s 关闭陷阱杀掉（见 §7） | 🔶 已知 | 纯命令不含顶层 `&`；残留来自被调用脚本自身的后台化。回合结束时若它们在 `__bg` 登记过的作业组里会被 `clean_session` 带走，否则与原生里 `nohup … &` 的存活语义相同 |
| R15 | 宿主只在工作区被信任时才加载**项目级** hook（标记文件 `<数据目录>/projects/<slug>/.workspace-trusted`，slug = 工作区绝对路径里的非字母数字换成 `-`、折叠并去掉首尾；或宿主参数 `--trusted-workspaces`；数据目录是 `$CURSOR_DATA_DIR` 或 `~/.cursor`，Grok 托管的宿主是 `~/.grok/agent-host-daemon`） | ✅ 已知 | 产品用的是**用户级** hook（`~/.cursor/hooks.json`），不受影响；只影响怎么做真机实验（实验里在两个数据目录下都放了标记文件，结束后删除） |
| R16 | 载荷里的 `tool_input.cwd` 是空串 ⇒ 作业登记（`meta.json`）里的 `cwd` 为空 | ✅ 已知，无影响 | 开头的 `cd X &&` 留在 Cursor 的 shell 里，工作目录由 Cursor 的状态回写维护；`__bg status` 只是没有 cwd 可显示 |
| R17 | agent 在交还后用提示里的 `AskHuman __bg wait / status / stop <job>` 跟进时，会话 ID 取自 agent 自己 shell 的 `CURSOR_CONVERSATION_ID`，必须等于 hook 载荷里的 `session_id`（作业目录的会话段） | ✅ 已解决（真机，第二轮） | 与既有 B1+ 的 `__bg start` 依赖同一约定（Cursor 每次给 shell 注入该变量，§4.1）。第一轮按约定禁止 agent 运行 AskHuman，没有现场验证；第二轮（任务 C）里 agent 在交还后直接执行提示里的 `AskHuman __bg wait / status / stop <job>`，全部命中同一会话的作业目录：`wait` 报 `exited` + `exit_code: 3`（原命令的退出码）并只给出尚未转发的输出，`stop` 报 `killed`，`status` 报 `killed` |

## 10. 测试计划（必须全部落地后才能默认对用户开放）

### L0 · 静态判定（Rust 单测，复用 `shell_safety` 测试风格）
- 语料：由真实 hook 日志脱敏 / 归纳的合成语料（成功 / 失败 / 管道 / 重定向 / heredoc / 引号 / `$(…)` / 进程替换 / `&&` `||` `;` 链 / 前缀赋值 / 开头 `cd` / 中间 `cd` / `export` / `source` / `alias` / 函数定义 / `exit` / `trap` / `&` / `wait` / 反引号 / zsh 专有语法 / ≥ 64 KB / 空 / 仅注释 / 非 UTF-8 / 超长行）。
- 属性：任何输入不 panic；`has_error` ⇒ 不纯；判定对「顶层 `;` 与换行」「引号内的 `&&`」「heredoc 内的伪命令」不误判；开头 `cd` 拆分后重组 ≡ 原文本。

### L1 · 改写生成器（纯函数 golden 测试）
- 不变量：`ORIGINAL` 逐字节在第 1 行出现且在 `else` 分支再出现一次；整段 tree-sitter-bash 无 `ERROR`，且（若本机有 zsh）`zsh -n` 通过；路径含空格 / 单引号 / Unicode / 换行时转义正确；job id / 路径注入安全；`timeout = T + 15000`。
- **权限解析对拍**（对应 §4.4 / §6）：用 tree-sitter-bash 解析改写文本，断言：命令集合 = 原命令集合 ∪ {`exec`, `trap`, `A`, 以及 `else` 分支里的原命令}；重定向集合与 §6 描述一致；`[[ ]]` 不产生命令。该测试同时是「审批影响」的活文档。

### L2 · 差分执行（真 zsh + 复刻 Cursor 前导的夹具，核心）
夹具复刻 §4.1 的前导与 stdio 布局（`[stdin, stdout, stderr, fd3, fd4, fd5]` + 独立进程组 + 快照回放，快照含类用户的别名 / 函数 / 选项 / 环境，如 `grep` 别名、`ls -G`、一个会改 cwd 的函数、一个 `zshexit` 钩子）。对每条语料分别**原生运行**与**改写运行**（真 `AskHuman` 二进制，隔离 HOME，遵守 AGENTS.md 的测试隔离规则：`.env_remove(TARGET_ENV)`、`onboarding::testutil::throwaway_home()`），逐项比较：stdout、stderr、交织输出、退出码（含信号）、回写的状态（cwd / 导出环境 / 函数 / 别名 / 选项）、`(eval):N:` 行号、耗时、残留进程、fd 泄漏（`lsof`）。

语料维度：成功 / 各种失败码 / `exit N`（纯判定会拒绝，覆盖回退分支）/ 信号（自杀 `kill -TERM $$`、子进程被杀）/ `set -e`、`pipefail`（快照内）/ 读 stdin / 30 MB 输出 / 二进制输出 / 无结尾换行 / stdout 与 stderr 交织 / `$$` / `$?` 链 / `time` / heredoc / 别名使用 / 函数命中守卫（⇒ 原生分支）/ 开头 `cd` 与持久化 / `CURSOR_SANDBOX` 设置（⇒ 原生分支）/ AskHuman 缺失（⇒ 原生分支）/ 目录不可写（⇒ 126 响亮失败）。

交还专项：T 到点的交还内容与登记；**孤儿存活**（zsh 退出后作业继续跑）；夹具模拟 Cursor 的「stdio 5 s 内必须全部关闭」检查并断言**不会**触发进程组 SIGKILL；交还后 `__bg status / wait / stop / kill / clean` 全流程；回合结束 `clean_session` 杀组；`kill -9` 等待器 → 作业完成 + Cursor 侧 `T+15 s` 回退；作业恰在 T 退出 / 恰在交还写 `meta.json` 时退出（竞态）；24 个并发改写调用；输出洪泛。

### L3 · Hook 集成
`__agent-hook cursor activity` 的 stdin JSON → stdout JSON：开关关 ⇒ 无输出；子代理事件 / 非 Shell / `toolInputTruncated` / `timeout` 缺失 / 人工问答 ⇒ 无输出。验证 10 秒与 20 秒两端、30 分钟增量上限、默认 30 秒、`__bg` 复合命令只返回超时；与 deny / interjection 的优先级（deny 优先）；`updated_input` 形状；任何内部错误 ⇒ 无输出（fail-open）；与既有 `askhuman-timeout` hook 并存。

### L4 · `__bg` 集成
`handback` 作业的 list / status / wait（默认 10 s、上限 30 m）/ stop / kill / clean；输出游标；`stderr_file`；pid / pgid 复用安全（指纹校验）；与 B1+ 回合结束后唤醒判定的交互。

**端到端冒烟（真 debug 二进制，隔离实例，不涉及 Cursor；2026-12-11 本机 24 项全部通过）**：用 `--instance isolated --home <临时目录>` 起的 debug 二进制，向 `__agent-hook cursor activity` 喂合成的 `preToolUse` 载荷，再把返回的改写命令放进「独立会话（`setsid`）、非登录非交互的 `zsh -c 'builtin eval "$1"'`」替身里执行。覆盖：开关关 / `timeout` 缺失（既有守卫 deny，不改写）/ ≤ 30 s / 运行 AskHuman / 有状态 / 后台 `&`（守卫 deny）⇒ 都不改写，也不留作业目录；会话 ID 在环境变量缺失时取自载荷；`updated_input.timeout` = T + 15 s；改写文本通过 `zsh -n`；快命令的退出码（3）与 stdout / stderr 分流原样转发、作业目录被移除；长命令在 3 s 处交还——调用在约 3.2 s 返回而作业继续跑 12 s（走的是管道，作业没有占住 Cursor 的 stdio），提示里有作业 ID，`__bg status` 显示 `running`，`__bg wait` 得到 `exited` / `exit_code: 7` 和交还之后才产生的输出。

注意：会话 ID 的解析是**环境变量优先于载荷**（`resolve_session_id`，所有 hook 共用）。在 Cursor 里两者相同，所以作业目录与 agent 在自己 shell 里执行 `__bg status`（读 `CURSOR_CONVERSATION_ID`）看到的是同一个；在别的宿主里复现时要让两者一致，否则 `__bg` 会报 `job not found`。

### L5 · 配置与界面
设置说明含「审批可能变多」的中英文；`CursorDesktopSettings.test.ts` 更新；i18n 对齐检查；无新增配置键（保证旧配置兼容）。

### L6 · 真机实验（D6，**运行前必须先向用户申请**；2026-12-11 已完成两轮：A/B 对照、正式安装包验证）
**计划**：在真实 Cursor 执行器里用最终改写形态，观察：未被收编 / 未被杀 / 未触发唤醒；各权限模式（Run Everything / Allowlist / Ask every time / 沙箱）下的审批行为与弹窗文本（R1、R3）；`parserCommandCount` 等日志（R2）；交还后孤儿作业继续持有 Cursor 的 stdin 管道读端是否影响调用收尾（R11）；`postToolUse` hook 输入里 `command` 是原文还是改写文本（R12）。最坏情况多一次计费唤醒。

**第一轮 · A/B 对照 · 实际做法**（用户 2026-12-11 逐项批准：1 次 dry-run + 2 个计费任务，模型 `grok-4.7`）：不用 SDK / CLI，直接用 AskHuman 自带的 `__cursor-desktop`（Molten RPC）在另一台 Mac（Cursor Desktop 3.34.8，Run Everything，有配额的账号）的 Desktop 里各建一个任务，两个任务的提示词完全相同：(1) `cd <工作区> && sh -c 'echo d6-start; sleep 50; echo d6-end'`，`block_until_ms: 35000`；(2) `date`，`block_until_ms: 10000`；(3) 原样回显步骤 1 的工具返回；最后一行写 `[user_confirmed_end_turn]`（免去停止确认卡，仅限这两个任务）。区别只有一处：**实验组 A** 的工作区有项目级 hook（`preToolUse` → 本分支 debug 二进制的 `__agent-hook cursor activity`，隔离实例；项目级 hook 需要工作区信任，见 R15），**对照组 B** 没有。结果数据取自宿主的会话库（`sessions/<id>/session.sqlite` 里的 prompt 历史）、hook 载荷日志、进程采样和 Cursor 的 `terminals/` 目录。

| | 实验组 A（改写） | 对照组 B（原生） |
|---|---|---|
| 第 1 步在 T = 35 s 时 | hook 把 `timeout` 35000 → 50000（T + 15 s），命令按 §5.3 改写；调用在约 35.2 s 以 `Exit code: 0` 返回，输出 `d6-start` + 交还提示（`The command is still running after 35s. It was NOT moved to Cursor's background registry; it continues as AskHuman job bg-…`），Cursor 记 `Command completed in 35171 ms` | `The command did not complete in 35000ms and was sent to the background. Shell ID: 861208 …` |
| Cursor 后台登记表 | **没有条目**（200 s 的采样窗口内，会话的 `terminals/` 目录下始终没有出现文件） | 约 +38 s 出现 `terminals/861208.txt`，最终 `succeeded`、`running_for_ms: 50316`、退出码 0 |
| 作业 | 调用返回后继续跑完：`sleep 50` 按时结束，`exit` 文件 `0`，`stdout.log` = `d6-start` + `d6-end`，`stderr.log` 空；没有被 Cursor 的 5 s 关闭陷阱杀掉；等待器进程在 T 退出。（它也撑过了回合结束，只是因为第一轮用的是隔离实例，其 `__bg` 登记表不在宿主 Stop hook 的清理范围内；正式安装包下回合结束时仍在跑的作业会被清理，见第二轮任务 D） | 由 Cursor 登记表管理，+50 s 成功退出 |
| 会话里的回合 | **只有 1 个用户回合**（会话库共 6 条：提示词 → Shell → 结果 → `date` → 结果 → 最终回复）。作业在回合结束后才退出（隔离实例，见上），之后 ≥ 140 s 的观察窗口内没有任何新回合（`meta.json` 的 `updatedAtMs` 不再变化） | 命令退出后多出 **1 个唤醒回合**：用户侧出现 `<system_notification> The following task has finished … status: success` + `Briefly inform the user about the task result …`，模型再回复一次（会话库共 8 条）= **一次计费的唤醒** |
| 其他 | 第 2 步 `date`（声明 10 s ≤ 30 s）**没有被改写**（hook 输出为空）；hook 调用耗时：第一次约 1 s（时间戳精度 1 s，其中含拉起隔离守护进程），之后 < 1 s | — |

**观察到的与设计一致的细节**：
- hook 侧：项目级 hook 加载并生效；`updated_input` 只改了 `command` 与 `timeout`；载荷形状与 §4 开头的 3.34.8 复核一致。
- Post hook：`tool_input.command` 是改写后的文本，`tool_output` 为 JSON 字符串、`duration` 35377 ms（R12）。
- 交还登记：`meta.json`（`pid` / `pgid` / 启动时刻指纹）、`handback.json`（`handed_back_at_ms` 与 T 吻合，`waiter_pid`）、`exit`（`0`）、`stdout.log` 完整。作业的 `pgid` 就是 Cursor 那个 zsh 的进程组（作业没有自己建组）。
- 模型侧：第 1 步工具结果对模型就是一次正常结束的调用（`Exit code: 0`，没有任何「已转入后台」的字样），模型在最终回复里据实说明「尚未结束，也没有被转入 Cursor 的后台注册表，而是作为仍在运行的 AskHuman job 交还」。

**第二轮 · 正式安装包 + 用户级 hook**（2026-12-11，同一台机器；用户逐项批准：1 次 dry-run + 任务 C + 任务 D，共 2 个计费任务，模型 `grok-4.7`，Run Everything；两个任务的末行可写 `[user_confirmed_end_turn]`，仅限这两个任务）。

做法：把本分支（`b30a7487`）按 `scripts/install.sh` 的参数（`local-install` profile + `custom-protocol`）构建（产物没有 strip，155 MB，比平时安装的 69 MB 大，代码段大小一致，功能无差），重签成与目标机原二进制相同的 Apple Development 身份（指定要求不变，免钥匙串提示），装到目标机的 `~/.local/bin/AskHuman`（原二进制与安装状态文件各留一份 `.pre-handback.bak`）。目标机本来就开着 `suppressBackgroundCompletionFollowUp`，所以 `~/.cursor/hooks.json` 里已有的**用户级** hook 直接用新二进制改写（不需要项目级 hook，也不需要工作区信任标记）。两个任务的提示词都声明「自动化实验，不要用 AskHuman 提问或交接」，但允许按交还提示使用 `AskHuman __bg wait / status / stop`。

任务 C（6 个场景，每步一条 Shell 调用）：

| 步骤 | 命令（声明的 T） | 观察 |
|---|---|---|
| 1 对照 | `sh -c 'echo s1-out; echo s1-err >&2; sleep 3; exit 7'`（25 s，≤ 30 s，不改写） | `Exit code: 7`，输出 `s1-out` + `s1-err`，`Command completed in 3215 ms` |
| 2 快速命令 | 同一条命令（60 s，改写：`timeout_ms=75000`） | **与步骤 1 逐字一致**：`Exit code: 7`、同样的两行输出（含 stderr）、`Command completed in 3194 ms`；没有任何交还字样 |
| 3 交还 + 跟进 | `echo s3-start; sleep 45; echo s3-end; exit 3`（35 s） | 36.1 s 返回，`Exit code: 0`，已转发 `s3-start` + 交还提示（job `bg-c70e3284`）；agent 执行 `AskHuman __bg wait bg-c70e3284` → `state: exited`、`exit_code: 3`（原命令的退出码）、`elapsed_ms: 45092`，输出只有 `s3-end`（读游标正确，无重复） |
| 4 工作目录 | `cd …/wsC/sub && sh -c 'echo s4-start; sleep 40; echo s4-end'`（35 s） | 35.7 s 交还；随后单独一条 `pwd` 得 `/private/tmp/hb-d7/wsC/sub`（`cd` 留在 Cursor 的 shell 里）；`wait` → `exited` / `0`，输出 `s4-end` |
| 5 管道与两路输出 | `for i in 1 2 3 4 5 6; do echo tick $i; echo err $i >&2; sleep 8; done` 接 `2>&1 \| cat`（35 s） | 35.2 s 交还，已转发 `tick 1 / err 1 … tick 5 / err 5`（交替顺序与命令一致）；第一次 `wait`（默认 10 s）报 `state: running`、`timed_out: true`，只给出 `tick 6 / err 6`；第二次 `exited` / `0`（共 48.6 s） |
| 6 停止 | `echo s6-start; sleep 120; echo s6-end`（35 s） | 35.1 s 交还；`AskHuman __bg stop` → `killed`；`status` → `killed`，`elapsed_ms: 39509` |
| 7 收尾 | 最终回复含 `D7-C-DONE` 与 `[user_confirmed_end_turn]` | 回合结束后会话目录被清掉、`__bg list` 为空 |

整个任务 C：只有 **1 个用户回合**（会话库 28 条）；Cursor 的 `terminals/` 目录**全程为空**（没有任何作业进入 Cursor 后台登记表）；daemon 日志里有 5 条 `handback rewritten`（步骤 2–6，`timeout_ms` 依次为 75000 与 4 个 50000，即 T + 15 s），步骤 1、`pwd`、`__bg …`（声明 ≤ 30 s）没有被改写。

任务 D（`echo d-start; sleep 100; echo d-end`，35 s；交还后 agent **立即结束回合**，末行 `D7-D-DONE` + `[user_confirmed_end_turn]`）：35 s 交还并登记；最终回复落库后的第一次采样（间隔 3 s）里，`sleep 100` 与它的子 shell 已不在，作业目录与会话目录被删（`clean_session`），`terminals/` 仍为空；之后 190 s 的观察窗口内**没有任何新回合**（`user_turns=1`，会话库 4 条，`updatedAtMs` 不变）。这正是 §5.5 / §7 描述的「回合结束清理、不唤醒」，与原生（作业留在登记表里继续跑，退出时唤醒下一回合）不同。

性能（L7 的真机补充）：同一条 `sleep 3; exit 7`，原生路径 3215 ms、改写路径 3194 ms（各 1 次，只能说差异落在噪声内）；交还调用的总耗时 35.1–36.1 s（T + 0.1–1.1 s）。严格的 p50 / p90 对比尚未做。

小结：6 个场景加回合结束清理全部符合设计，R17 同时得到验证。步骤 5 里 agent 多调用了一次 `wait`，是 `__bg wait` 的既有语义（默认 10 s、上限 20 s；交还提示里写的是上限）。

**未覆盖**：非 Run Everything 的权限模式（弹窗文本、审批次数，R1）与沙箱（R3）：用户决定不补测，按 D9 只在设置说明里写明「审批可能变多」；`parserCommandCount` 日志（R2）两轮都没有采集。

### L7 · 性能
对比原生 / 改写的 p50 / p90（琐碎命令与重命令）；30 MB 输出吞吐；等待器空闲 CPU ≈ 0。（差分夹具里已有 7 次中位耗时与 30 MB 输出的对比，见 §8；正式构建的二进制在安装后再测一次。）安装后的真机补充（各 1 次的耗时对比、交还调用的总耗时）见 L6 第二轮；严格的 p50 / p90 对比尚未做。

## 11. 实施顺序与提交拆分

1. `docs(cursor): record the foreground shell handback design`（本文档 + 调查文档更新）。
2. `feat(cursor): classify pure foreground shell commands`（L0）。
3. `test(cursor): add a native-shell differential harness`（L2 夹具，先于改写逻辑）。
4. `test(codex): unlock the writer lock explicitly in the idle-queue test`（差分夹具里大量并发 spawn 暴露出的、与本特性无关的既有用例偶发失败）。
5. `fix(cursor): keep a leading cd split off when a redirection ends the chain`（hook 测试发现的解析器怪癖，见 §5.2；先于等待器，因为差分语料用到它）。
6. `feat(cursor): add the __bg handback waiter`（等待器 + 登记 + `__bg` 兼容，L2 交还专项 / L4）。
7. `feat(cursor): rewrite long foreground shell commands in preToolUse`（L1 / L3，含设置说明）。
8. `docs(cursor): record the handback invariants and measurements`（`docs/architecture-invariants.md` 与本文档的落地更新）。
9. `docs(cursor): record the handback real-executor experiment`（本文档 §10 L6 第一轮 / §9 的真机实验结果，调查文档加一句指向）。
10. `docs(cursor): record the installed-build handback verification`（§10 L6 第二轮：正式安装包 + 用户级 hook 的 6 个场景与回合结束清理；R17 结案，§7 补「回合结束时作业仍在跑」一行，并更正第一轮表里关于作业存活原因的措辞）。

提交信息遵循 Conventional Commits，非用户可见变更带 `Release-Note: skip`，并按功能拆分，不做一个大提交。（面向用户的 release note 等特性可以对用户宣布时再补；Run Everything 下的真机实验已通过，非 Run Everything 与沙箱未实测。）

## 附录 A · 备选「权限中性」形态（B2-N，未采用，D10）

约束：改写后 Cursor 解析出的可执行命令集合 = 原命令集合 ∪ {`AskHuman`}；重定向只用 `/dev/null` 与 `2>&1`；不出现 `exec` / `trap` / `eval` / `wait` / `echo`、`$(…)`、`>(…)`、临时文件。则 Allowlist 下与原命令同样自动批准（只要求 `AskHuman` 已在白名单）。

```zsh
if [[ -z ${CURSOR_SANDBOX-} && -x 'A' ]]; then
  ( ( ORIGINAL
  'A' __bg handback done 'ID' $? ) 2>&1 3</dev/null 4>/dev/null & ) \
    | 'A' __bg handback pump 'ID' --ms T 3</dev/null 4>/dev/null
else
  ORIGINAL
fi
```

- 作业输出走**匿名管道**进 `pump`；到 T 时 `pump` 打印提示、留一个 drainer 继续接管道（避免作业收到 SIGPIPE）、**自己先退出**，zsh 随之正常结束；`done` 在作业末尾记录 `$?`，`pump` 读到 EOF 后以它退出。
- **本机 zsh 5.9（macOS 27.2.1 arm64）实测（2026-12-11）**：右端 `pump` 约 1 s 退出、作业再跑 3 s：
  - `( job & ) | pump`：zsh 约 1.16 s 结束，作业继续 ✅；
  - `{ job & } | pump`：zsh **等满 3.1 s** ❌（大括号组会等其中的后台作业）；
  - `{ job & } &!`（`&!` 禁用作业）：约 1.03 s ✅，但 `&!` 是 zsh 专有语法，Cursor 的 bash 解析器很可能判为解析失败 ⇒ 弹审批，不可用。
- 代价：作业 stdin 为 `/dev/null`（zsh 异步语义）；stdout / stderr 合并成一路；`pump` 若被外部杀掉，作业会收到 SIGPIPE；每次多两次 AskHuman 进程启动；`else` 分支复制原命令。
- 不采用的原因：用户决定接受审批变多并保留 exec + trap 形态（D9），且 B2-N 实现更复杂。若 R9 在使用中不可接受，再切换。
