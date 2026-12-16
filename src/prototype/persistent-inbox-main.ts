// The real inbox and compact window with a local, in-memory replacement for the desktop host.
import { createApp, type App } from "vue";
import { mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import { emit } from "@tauri-apps/api/event";
import "../styles/tokens.css";
import "../styles/base.css";
import "../styles/controls.css";
import { i18n, applyLanguage } from "../i18n";
import { applyTheme } from "../lib/theme";
import type { PopupInboxRequest, Question, ReloadSnapshotInput, TodoEntry } from "../lib/types";
import type { SessionMark, StoredSessionMark } from "../lib/sessionMarks";
import type { CompactList, WorkspaceAction } from "../views/popup/inboxWorkspace";
import "./persistent-inbox.css";

const el = (id: string) => document.getElementById(id)!;
const frame = el("frame"), desk = el("desk"), bubble = el("bubble");
const params = new URLSearchParams(location.search);
const caption = el("caption").textContent!;
const state = el("window-state") as HTMLSelectElement;
let handoff: ReloadSnapshotInput | undefined;
function showReloadActions(on: boolean) {
  state.hidden = on;
  el("finish-reload").hidden = el("abort-reload").hidden = !on;
  if (on) el("caption").textContent = "模拟换新中 · 在上方选择结果。成功会重建窗口并恢复示例草稿，中止会回到原窗口。";
}
function updateState() {
  return { available:state.value === "available", pending:state.value === "pending", latestVersion:"1.2.3", applyMode:"automatic" };
}
const native = params.has("native") || !!document.querySelector('meta[name="inbox-native"]');
if (native) params.set("dark", "1");
document.documentElement.classList.toggle("native-review", native);
let theme = params.has("dark") ? "dark" as const : "light" as const;
let sequence = 0, revision = 0, scene = "";
let pending: PopupInboxRequest[] = [], focus = "";
let list: CompactList | null = null;
let main: App | undefined, mini: App | undefined;
let sidebar = true, sideWidth = 250;
const reviewHost = (window as Window & {
  __TAURI_INTERNALS__?: { invoke<T>(command: string, args: Record<string, unknown>): Promise<T> };
}).__TAURI_INTERNALS__;
let preview: { base: number; answer: number; expanded: number; withSidebar: boolean } | undefined;
let preferredPreview = 700;
// The drawer's width as the user dragged it in this opening; it never becomes the preference.
let dragged: number | undefined;
const landscape = "data:image/svg+xml," + encodeURIComponent(`<svg xmlns="http://www.w3.org/2000/svg" width="800" height="600">
<defs><linearGradient id="sky" x2="0" y2="1"><stop stop-color="#779bbe"/><stop offset=".74" stop-color="#ffc996"/></linearGradient>
<linearGradient id="water" x2="0" y2="1"><stop stop-color="#a7bec2"/><stop offset="1" stop-color="#33546f"/></linearGradient></defs>
<path fill="url(#sky)" d="M0 0h800v600H0z"/><circle cx="565" cy="246" r="54" fill="#ffebc7"/>
<path fill="#9b94a8" d="M0 258 131 161 208 222 260 217 431 310 612 246 633 264 759 204 800 252V444H0Z"/>
<path fill="#657991" d="M0 255 88 238 206 286 310 244 534 333 666 287 800 257V457H0Z"/>
<path fill="url(#water)" d="M0 344H800V600H0z"/><path fill="#34566a" d="M800 219 763 237 684 289 650 300 631 343 504 353 800 355z"/>
<path fill="#254357" d="M0 175 41 222 50 217 137 281 211 316 312 349 354 355 0 368z"/>
<path fill="#c3d1c9" d="M426 366h234l-184 3zM133 385h80l96 4zM316 431h209l-30 4zM502 493h239l-111 4z"/>
<path fill="#f9eedb" d="M552 386v49h-32zM556 405v30h16z"/><path fill="#173242" d="M513 439h66l-7 6h-53zM0 443l82 28 71 43 108 26 94 60H0z"/></svg>`);
const image = { name: "山湖日落.svg", path: "/demo/山湖日落.svg", size: 1640, isImage: true };
const option = (text: string, recommended = false) => ({ text, recommended });
const sessions = new Map<string, string>();
// `?marks` puts marks on some of the sample sessions. They are read and written through the same commands as in the app.
const marks = new Map<string, StoredSessionMark>();
// The marks another Mac sent, by its id (the demo's remote rows are edited like this Mac's own, with the Mac's reply faked).
const remoteMarks = new Map<string, Map<string, StoredSessionMark>>();
const sampleMarks: Record<string, SessionMark> = {
  "优化附件预览": { glyph: "i:fire", color: "orange", label: "" },
  "调整相册布局": { glyph: "F", color: "blue", label: "前端" },
  "旅行手记封面": { glyph: "i:rocket", color: "teal", label: "iOS发版" },
  "整理窗口交互": { glyph: "7", color: "pink", label: "" },
};
function seedMarks() {
  marks.clear();
  if (!params.has("marks")) return;
  for (const request of pending) {
    const mark = sampleMarks[request.agentSessionTitle ?? ""];
    if (mark && request.agentKind) marks.set(`${request.agentKind}:${request.agentSessionId}`, { ...mark, updatedAtMs: Date.now() });
  }
}
function item(session: string, text: string, questions: Question[], minutes: number, agent = "codex", project = "AskHuman", remote = "", file = false): PopupInboxRequest {
  const id = "sample-" + ++sequence;
  const note = !questions.length;
  if (!sessions.has(session)) sessions.set(session, `019d24e7-c8be-7b0a-8343-29377aae${String(sessions.size + 1).padStart(4,"0")}`);
  return {
    requestId: id, sequence, project: (remote ? "mac:" + remote + ":" : "") + "/Projects/" + project, lang: "zh", source: agent === "claude" ? "Claude Code" : "Codex",
    agentKind: agent, agentSessionId: sessions.get(session), agentSessionTitle: session, createdAtMs: Date.now() - minutes * 60_000,
    // The daemon matches a session of this Mac strictly, which is what the Agent window opens on; another Mac's is not matched here.
    ...(remote ? {} : { agentConsoleSessionId: sessions.get(session) }),
    ...(remote ? { origin: { kind: "remote", hostId: remote, hostName: remote, originRequestId: id,
      originProjectKey: project, displayProject: project, popupKind: "ask", bodyState:"ready" } as const } : {}),
    interaction: { type: "ask", request: { id, single: true, isMarkdown: true, selectOnly: note,
      ...(note ? { async: true, replyMode: "interject" } : {}), outputFormat: "json", annotatable: true,
      message: { text, files: file ? [image] : [] }, questions: note ? [{ message:"", predefinedOptions:[option("已收到")] }] : questions } },
  };
}
const question = (message: string, ...texts: string[]): Question => ({ message, predefinedOptions: texts.map((text,i) => option(text, i === 0)) });
let tasks: TodoEntry[] = [];
function fixtures() {
  tasks = [];
  if (scene === "todos" || scene === "todos-long") {
    const titles = ["统一侧栏和正文的留白", "检查深色模式的按钮对比度", "补充窄屏下的附件示例"];
    if (scene === "todos-long") titles.push(
      "远程桌面切换到手机分辨率后，检查 AskHuman 窗口里的待办、快捷键和回复框能否对齐",
      "测试窗口换新时能否保留草稿",
      "检查滚动时的文字位置",
      "更新使用说明",
    );
    tasks = titles.map((text, i) => ({ id:String(i), text, createdAtMs:Date.now() }));
    if (scene === "todos-long") {
      tasks[2].attachments = [{ ...image, id:"sample", sourcePath:image.path, storage:"reference", available:true }];
    }
    const next = item("整理窗口交互", "窗口调整已经完成。", [question("接下来做什么？", "查看预览", "结束本轮")], 1);
    if (next.interaction.type === "ask") next.interaction.request.whatsNext = true;
    focus = next.requestId;
    return [next];
  }
  if (scene === "notes") {
    const note = item("检查相册布局", "我已按拍摄时间排好了照片，重复项也已移除。", [], 1);
    focus = note.requestId;
    return [note, item("检查相册布局", "封面会保留完整画面。", [], 0)];
  }
  const first = item("优化附件预览", "现在点开图片会占满整个窗口。分栏预览时，左边可以继续作答，右边可以放大看细节。", [
    question("图片默认怎么显示？", "在右侧预览", "在独立窗口打开"),
    question("切换问题后，保留上次的预览吗？", "记住每个问题正在看的附件", "每次切换都收起预览")
  ], 6);
  if (scene === "scroll" && first.interaction.type === "ask") {
    const ask = first.interaction.request;
    first.agentSessionTitle = "设计旅行相册的阅读体验";
    ask.message.text = "相册里有 **128 张照片**，其中 37 张来自手机。预览时可以左右对照，同时给需要调整的照片留下修改意见。";
    ask.questions = [
      question("相册首页按什么顺序排列？", "按拍摄时间，从最早的一天开始", "最近拍摄的照片排在前面", "按地点分组，同一天的照片放在一起"),
      question("点开照片后，在哪里看大图？", "在右侧展开预览，左边保留当前问题", "在独立窗口打开，方便放到另一块屏幕"),
      question("竖拍的照片怎样排版？", "保留原始比例，让相邻的两张并排出现", "居中裁切，让每一行的高度相同"),
      question("封面上需要哪些信息？", "地点、拍摄日期和照片数量", "只显示地点", "只放照片，文字放到下一页"),
      question("回到相册时，继续从哪里看？", "回到刚看过的那一张", "从整个相册的第一页开始"),
    ];
  }
  const photo = item("旅行手记封面", "选了一张横构图的照片。帆船在画面右下角，裁成正方形时需要保留它。", [
    question("封面用哪种比例？", "保留原图比例", "裁成正方形")
  ], 4, "codex", "Field Notes", "", true);
  const progress = item("调整相册布局", "已经按拍摄时间排好了照片，重复项目也已移除。", [], 3, "claude", "Field Notes");
  const album = item("调整相册布局", "旅行相册里横向构图的照片较多。三列能看清主体，四列可以更快浏览。", [
    question("每行展示几张照片？", "每行三张", "每行四张")
  ], 2, "claude", "Field Notes");
  const synced = item("同步离线笔记", "离线内容已经同步，保留了本地编辑。", [], 1, "codex", "旅行手记", "Mac mini");
  if (scene === "devices") {
    if (photo.interaction.type === "ask") {
      const ask = photo.interaction.request;
      ask.message.text = "这张湖景用作旅行手记的封面。帆船在画面右侧，裁成方形时会靠近边缘。";
      ask.questions = [
        question("封面用哪种比例？", "保留横构图，完整呈现湖面", "裁成方形，和相册缩略图一致"),
        question("标题放在哪里？", "放在照片下方，单独留一行", "叠在左上角的天空里"),
      ];
    }
    const route = item("整理自驾路线", "两条路线的车程相差半小时，湖边公路沿途有三个观景台。",
      [question("保留哪条路线？", "沿湖公路", "走高速")], 3, "claude", "旅行手记", "Mac mini");
    const colors = item("插画配色", "我从封面提取了两组颜色。",
      [question("插画用哪组配色？", "雾蓝和松绿", "浅沙和海棠红")], 2, "codex", "Sketchbook", "Studio");
    const reading = item("同步阅读进度", "阅读进度已同步到手机和电脑。", [], 1, "claude", "Reading", "书房的 MacBook Pro");
    focus = photo.requestId;
    return [photo, progress, album, route, synced, colors, reading];
  }
  focus = (scene === "mixed" ? album : scene === "file" ? photo : first).requestId;
  if (scene === "empty") { focus = ""; return []; }
  return scene === "one" ? [album] : [first, photo, progress, album, synced];
}
// Mirrors `Geometry::fit` in popup_inbox_geometry.rs (D138). A preview floats over the window as a drawer when the
// window could not widen by the smallest preview; the answer and the Sidebar then keep the layout the closed window has.
const floating = () => !!preview && preview.expanded - preview.base < 326;
// Whether a window that grew is still narrower than the answer it had plus the preview the user prefers.
const short = (width: number) => !!preview && width + 1 < preview.base + Math.max(preferredPreview, 320) + 6;
// `drag` is the answer width a divider drag asks for while a grown window is short of its preferred preview; the next
// layout snaps back. A drawer's divider is handled by `dragged` instead.
function layout(width = frame.clientWidth, drag?: number) {
  const height = frame.clientHeight;
  const cover = !!preview && width < 719;
  const drawer = floating() && !cover;
  const showList = sidebar && (!preview || preview.withSidebar) && !cover;
  const left = showList && width >= (preview && !drawer ? 935 : 617)
    ? Math.min(sideWidth, width - (preview && !drawer ? 725 : 426)) : 0;
  const body = width - (left ? left + 6 : 0);
  let mainWidth = body, previewWidth = 0;
  if (cover) {
    // Too narrow for anything beside the answer: the preview takes its place.
    mainWidth = 1;
    previewWidth = width - 7;
  } else if (drawer) {
    // As wide as asked, leaving 160 at the window's left edge to click on.
    previewWidth = Math.min(Math.max(dragged ?? preferredPreview, 320), width - 160);
  } else if (preview) {
    const room = body - 6;
    mainWidth = drag !== undefined ? Math.min(Math.max(drag, 240), room - 320) : Math.max(360, Math.min(body - 326, preview.answer));
    previewWidth = body - mainWidth - 6;
  }
  return { revision: ++revision, mainWidth, sidebarWidth: left, sidebarPreferred: sideWidth, mainHeight: height,
    previewWidth, frame: { width, height, x:0, y:0 }, limited: cover || drawer, overlay: drawer };
}
async function changeLayout(showList: boolean, open: boolean) {
  sidebar = showList;
  if (open === !!preview) return layout();
  const before = layout();
  const base = before.frame.width;
  if (preview && !floating() && base !== preview.expanded && !short(base) && before.mainWidth === preview.answer) {
    preferredPreview = before.previewWidth;
  }
  const width = preview ? preview.base : preferredPreview;
  preview = open ? { base, answer: before.mainWidth, expanded: base, withSidebar: !!before.sidebarWidth } : undefined;
  dragged = undefined;
  if (!native) {
    desk.style.setProperty("--preview-extra", `${preferredPreview + 6}px`);
    desk.classList.toggle("expanded", open);
  }
  const actual = native && reviewHost ? await reviewHost.invoke<number>("review_attachment", { open, width }) : frame.clientWidth;
  if (preview) preview.expanded = actual;
  return layout(actual);
}
function showMini(visible: boolean) {
  frame.style.visibility = visible ? "hidden" : "";
  frame.hidden = false;
  bubble.hidden = !visible;
  el("reopen").hidden = true;
  if (visible) bubble.style.height = 44 + Math.min(desk.classList.contains("narrow") ? 2 : 3, list?.rows.length || 1) * 66 + "px";
}
function workspace(action: WorkspaceAction) {
  switch (action.kind) {
    case "read": {
      const current = list;
      if (current) list = { ...current, arrivals: [] };
      return current && { ...current, style: "list" };
    }
    case "update":
      list = { ...action.list, arrivals: action.arrival ? [action.arrival] : [] };
      if (!bubble.hidden || (scene === "mini" && list.rows.length)) {
        showMini(true);
        void emit("popup-mini-changed",action.arrival);
      }
      return null;
    case "select":
      scene = "all";
      showMini(false);
      void emit("popup-inbox-focus", action.id);
      return null;
    case "reveal": if (scene !== "mini") showMini(false); return null;
    case "close":
    case "hide":
      if (action.kind === "close" && pending.length) { showMini(true); void emit("popup-mini-changed", null); }
      else { bubble.hidden = true; frame.hidden = true; el("reopen").hidden = false; }
      return null;
    default: return null;
  }
}
function previewAction(command: string) {
  const names: Record<string, string> = {
    open_history: "历史记录", open_settings: "设置", open_todos: "待办",
    open_path: "项目目录", open_console_target: "Agent", open_agent_console: "Agent", focus_agent_terminal: "终端",
    popup_open_terminal: "终端", popup_remote_todos_open: "远端待办",
  };
  const label = names[command];
  if (!label) return;
  const hint = el("caption");
  hint.textContent = `界面预览 · 此处将打开${label}`;
  if (!native) return;
  hint.classList.add("action-hint");
  hint.getAnimations().forEach(animation => animation.cancel());
  const animation = hint.animate([{ opacity:0 }, { opacity:1, offset:.08 }, { opacity:1, offset:.86 }, { opacity:0 }], 1800);
  animation.onfinish = () => hint.classList.remove("action-hint");
}
function mock() {
  mockWindows("popup");
  mockIPC((cmd, data) => {
    const args = data as { requestId?: string; action: WorkspaceAction; preview: boolean; sidebar: boolean; paths: string[]; width: number; mainExtent: number };
    const request = pending.find(x => x.requestId === args?.requestId) ?? pending[0];
    switch(cmd) {
      case "plugin:window|start_dragging": return reviewHost?.invoke(cmd, { label: "review" });
      case "popup_inbox_init": return { persistent:true, recovered:state.value === "recovered", presented:true,
        requests:pending.slice(), focusedRequestId:focus, reloaded:!!handoff, reloadView:handoff?.view };
      case "popup_inbox_reload": return emit("popup-host-reload", { handoffId:"demo" });
      case "popup_inbox_reload_commit":
        handoff = (data as { snapshot: ReloadSnapshotInput }).snapshot;
        showReloadActions(true);
        return null;
      case "popup_reload_draft_take": {
        const ask = args.requestId && handoff?.asks[args.requestId];
        return ask ? { kind:"ask", ...ask, missingImages:0, annotations:ask.annotations ?? [] } : null;
      }
      case "popup_inbox_layout": return changeLayout(args.sidebar, args.preview);
      case "popup_inbox_resize_preview": {
        if (!preview) return layout();
        // A drawer's divider is its left edge: the drag lasts for this opening and is no preference, as in the app.
        if (floating()) {
          dragged = layout().mainWidth - args.mainExtent;
          return layout();
        }
        // A window short of its preferred preview never remembers a divider drag, as in the app.
        if (short(frame.clientWidth)) return layout(frame.clientWidth, args.mainExtent);
        preview.answer = args.mainExtent;
        const current = layout();
        if (current.mainWidth > 1 && preview.expanded > preview.base) {
          preview.answer = current.mainWidth;
          preview.base = current.frame.width - current.previewWidth - 6;
          preferredPreview = current.previewWidth;
        }
        return current;
      }
      case "popup_inbox_resize_sidebar": sideWidth = args.width || 250; return layout();
      case "popup_workspace": return workspace(args.action);
      case "popup_init": return { callerCwd: request.project, interaction: request.interaction, theme, alwaysOnTop:false,
        sourceName:request.source, project:request.project, projectName:request.project.split("/").pop(), agentKind:request.agentKind,
        agentSessionId:request.agentSessionId, agentConsoleSessionId:request.agentConsoleSessionId, agentSessionTitle:request.agentSessionTitle, agentPid:1234, language:"zh",
        speechLanguage:"auto", speechShortcut:"", popupSubmitKey:"cmdEnter", verticalQuestions:true, warm:false,
        createdAtMs:request.createdAtMs, origin:request.origin };
      case "popup_app_active": case "speech_available": return true;
      case "popup_agent_info": return { model:"GPT-5.5", reasoning:"high", reportedAt:Math.floor(Date.now()/1000)-40, context:{usedTokens:62000,windowTokens:200000,remainingPercent:69} };
      case "popup_agent_resolved": return { kind:request.agentKind, pid:1234, launchId:null, replyMode:"interject" };
      case "popup_project_info": return {branch:"main", changes:{ total:3, staged:1, unstaged:2, untracked:0 }};
      case "popup_agent_terminal": return "apple-terminal";
      case "popup_preview_thumbnail": case "file_icon_data_url": return landscape;
      case "popup_preview_read": return {...args, content:{kind:"image",url:landscape,width:800,height:600}};
      case "attachments_exist": return args.paths.map(() => true);
      case "todos_list": return tasks.slice();
      case "todos_add": {
        const task = { id:"demo-" + ++sequence, text:(data as { text:string }).text, createdAtMs:Date.now() };
        tasks.push(task);
        return task;
      }
      case "todos_remove": case "todos_complete":
        tasks = tasks.filter(task => task.id !== (data as { id:string }).id);
        return true;
      case "session_marks_load": return Object.fromEntries(marks);
      case "session_marks_remote_load": return Object.fromEntries([...remoteMarks].map(([host, table]) => [host, Object.fromEntries(table)]));
      case "session_edit_mark": {
        const edit = data as { agent: string; sessionId: string; mark: SessionMark | null; hostId?: string | null };
        const table = edit.hostId ? (remoteMarks.get(edit.hostId) ?? remoteMarks.set(edit.hostId, new Map()).get(edit.hostId)!) : marks;
        if (edit.mark) table.set(`${edit.agent}:${edit.sessionId}`, { ...edit.mark, updatedAtMs: Date.now() });
        else table.delete(`${edit.agent}:${edit.sessionId}`);
        void emit("session-marks-updated");
        return { mark: edit.mark };
      }
      case "session_edit_title": return { title: (data as { title: string }).title, layers: [
        { id: "askhuman", state: "done", detail: "saved" },
        { id: "terminal", state: "done", detail: "written" },
        { id: "native", state: "queued", detail: "the Agent takes it up by itself", level: "later" },
      ] };
      case "session_title_pinned": return false;
      case "popup_update_state": return updateState();
      case "update_get_notes": return "示例版本 · 改进了窗口拖动和状态栏菜单。";
      case "submit_popup": case "cancel_popup":
        pending = pending.filter(x => x !== request);
        void emit("popup-inbox-terminal", { requestId:request.requestId, winner:"popup", completion:cmd === "submit_popup" ? "sent" : "cancelled" });
        return null;
      default:
        previewAction(cmd);
        return null;
    }
  }, {shouldMockEvents:true});
}
function setTheme() {
  applyTheme(theme);
  el("dark").classList.toggle("on",theme === "dark");
}
async function start() {
  mock();
  setTheme();
  applyLanguage("zh");
  const { default: Inbox } = await import("../views/PopupInboxView.vue");
  const { default: Mini } = await import("../views/popup/InboxMiniView.vue");
  const buttons = Array.from(document.querySelectorAll<HTMLButtonElement>("[data-scene]"));
  let fileObserver: MutationObserver | null = null;
  function choose(next: string, mode: "new" | "recovered" | "reloaded" = "new") {
    fileObserver?.disconnect();
    if (mode !== "reloaded") handoff = undefined;
    state.value = mode === "recovered" ? "recovered" : "";
    showReloadActions(false);
    preview = undefined;
    dragged = undefined;
    desk.classList.remove("expanded");
    main?.unmount();
    mini?.unmount();
    scene = next;
    showMini(false);
    if (mode === "new") pending = fixtures();
    if (mode === "new") seedMarks();
    list = null;
    el("caption").textContent = caption;
    buttons.forEach(b => b.classList.toggle("on", b.dataset.scene === scene));
    if (scene === "devices") el("caption").textContent = "示例数据 · 点待答和留言数量切换设备。点项目旁的设备名也能直接筛选。";
    mini = createApp(Mini).use(i18n);
    mini.mount(bubble);
    main = createApp(Inbox).use(i18n);
    main.mount(el("app"));
    if (scene === "file" && mode === "new") {
      const observer = new MutationObserver(() => {
        const target = frame.querySelector<HTMLElement>(".attachment[title*='山湖日落']");
        if (target) { observer.disconnect(); target.click(); }
      });
      fileObserver = observer;
      observer.observe(frame, {childList:true,subtree:true});
    }
  }
  state.onchange = async () => {
    if (!bubble.hidden || frame.hidden) workspace({ kind:"select", id:focus });
    if (state.value === "recovered") {
      choose(scene, "recovered");
      el("caption").textContent = "模拟异常重开 · 请检查未提交内容。此场景会重新载入示例窗口。";
      return;
    }
    frame.querySelector<HTMLButtonElement>('.host-notice[data-kind="recovered"] .hn-x')?.click();
    await emit("popup-connection", state.value === "updating");
    await emit("popup-host-outdated", state.value === "outdated");
    await emit("update-state", updateState());
    el("caption").textContent = state.value === "outdated"
      ? "模拟换新 · 先输入一段文字，再点「换新」。可分别查看成功和中止的效果。"
      : caption;
  };
  el("finish-reload").onclick = () => choose(scene, "reloaded");
  el("abort-reload").onclick = () => {
    showReloadActions(false);
    el("caption").textContent = "模拟中止 · 可以继续编辑，或再次点「换新」。";
    void emit("popup-host-reload-aborted", "这次未能重新加载，已返回原窗口。");
  };
  buttons.forEach(button => button.onclick = () => choose(button.dataset.scene!));
  el("dark").onclick = () => { theme = theme === "light" ? "dark" : "light"; setTheme(); };
  function narrow(on: boolean) {
    el("narrow").classList.toggle("on",on);
    if (!native) desk.classList.toggle("narrow",on);
    if (!bubble.hidden) showMini(true);
  }
  el("narrow").onclick = () => narrow(!desk.classList.contains("narrow"));
  el("arrive").onclick = () => {
    const incoming = scene === "devices"
      ? item("检查深色模式", "我已经调整了夜间阅读的底色。", [question("夜间自动切换外观吗？", "跟随系统", "保留当前外观")], 0, "claude", "Reading", "客厅 iMac")
      : item("改进搜索体验","已整理常用筛选条件。", [question("先展示最近搜索吗？","保留最近五条","不保留")],0,"claude");
    pending.push(incoming);
    if (!el("reopen").hidden) scene = "mini";
    void emit("popup-inbox-show",incoming);
  };
  el("reopen").onclick = () => workspace({kind:"select",id:""});
  narrow(params.has("narrow"));
  choose(params.get("scene") ?? (native ? "scroll" : "devices"));
  new ResizeObserver(() => {
    if (frame.clientWidth) void emit("popup-inbox-layout",layout());
  }).observe(frame);
}
void start();
