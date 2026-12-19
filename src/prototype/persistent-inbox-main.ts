// The real inbox and compact window with a local, in-memory replacement for the desktop host.
import "./sandboxStorage";
import { createApp, type App } from "vue";
import { mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import { emit } from "@tauri-apps/api/event";
import "../styles/tokens.css";
import "../styles/base.css";
import "../styles/controls.css";
import { i18n, applyLanguage } from "../i18n";
import { applyTheme } from "../lib/theme";
import type { IosOp, PopupInboxRequest, Question, ReloadSnapshotInput, TodoEntry } from "../lib/types";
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
let macReceivePaused: Record<string, boolean> = {};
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
const portrait = "data:image/svg+xml," + encodeURIComponent(`<svg xmlns="http://www.w3.org/2000/svg" width="600" height="800">
<defs><linearGradient id="fog" x2="0" y2="1"><stop stop-color="#e3e9ee"/><stop offset=".5" stop-color="#bfd0d6"/><stop offset="1" stop-color="#7d9aa3"/></linearGradient></defs>
<path fill="url(#fog)" d="M0 0h600v800H0z"/><circle cx="428" cy="196" r="66" fill="#fff4de" opacity=".92"/>
<path fill="#a8bcc2" d="M0 430 118 338 214 398 334 306 474 408 600 336V800H0Z" opacity=".8"/>
<path fill="#7b979d" d="M0 524 96 474 204 546 336 456 452 544 600 484V800H0Z" opacity=".9"/>
<path fill="#4a6970" d="M0 640 112 592 244 664 372 584 504 672 600 622V800H0Z"/>
<g fill="#2d4850"><path d="M84 800V650L52 700 84 596 60 628 96 520 132 628 108 596 140 700 108 650V800Z"/>
<path d="M468 800V690L444 724 468 646 452 668 478 586 504 668 488 646 512 724 488 690V800Z"/></g></svg>`);
// One message with several attachments of different kinds: two cover candidates, the plan, and two files of numbers.
const attachments = [
  image,
  { name: "晨雾竖版.svg", path: "/demo/晨雾竖版.svg", size: 2210, isImage: true },
  { name: "封面方案.md", path: "/demo/封面方案.md", size: 3180, isImage: false },
  { name: "裁切参数.json", path: "/demo/裁切参数.json", size: 820, isImage: false },
  { name: "取景比例.rs", path: "/demo/取景比例.rs", size: 1260, isImage: false },
  { name: "旅行手记封面方案汇总-2026年第四季度版本（修订三稿）.md", path: "/demo/旅行手记封面方案汇总-2026年第四季度版本（修订三稿）.md", size: 48200, isImage: false },
];
const planText = `## 封面方案

两张备选照片都保留了天空和水面的比例。

- **方案一**：横构图，完整保留帆船和远山
- **方案二**：竖构图，雾气更重，适合做手机封面

| 方案 | 比例 | 保留 |
| --- | --- | --- |
| 一 | 4:3 | 帆船、倒影 |
| 二 | 3:4 | 雾、松林 |
`;
const planHtml = `<h2>封面方案</h2><p>两张备选照片都保留了天空和水面的比例。</p>
<ul><li><strong>方案一</strong>：横构图，完整保留帆船和远山</li><li><strong>方案二</strong>：竖构图，雾气更重，适合做手机封面</li></ul>
<table><thead><tr><th>方案</th><th>比例</th><th>保留</th></tr></thead><tbody><tr><td>一</td><td>4:3</td><td>帆船、倒影</td></tr><tr><td>二</td><td>3:4</td><td>雾、松林</td></tr></tbody></table>`;
const cropText = `{
  "cover": "山湖日落.svg",
  "ratio": "4:3",
  "anchor": { "x": 0.71, "y": 0.64 },
  "keep": ["帆船", "倒影"],
  "fallback": { "ratio": "1:1", "padding": 24 }
}
`;
const ratioText = `/// How much of the photo the cover keeps.
pub fn keep(width: u32, height: u32, ratio: f32) -> (u32, u32) {
    let target = (height as f32 * ratio) as u32;
    if target <= width {
        (target, height)
    } else {
        (width, (width as f32 / ratio) as u32)
    }
}
`;
function attachmentOf(request: PopupInboxRequest, index: number) {
  return request.interaction.type === "ask" ? request.interaction.request.message.files?.[index] : undefined;
}
function previewContent(request: PopupInboxRequest, index: number) {
  const file = attachmentOf(request, index);
  const extension = file?.name.split(".").pop();
  if (extension === "md") return { kind: "markdown", text: planText, html: planHtml };
  if (extension === "json") return { kind: "text", text: cropText };
  if (extension === "rs") return { kind: "text", text: ratioText };
  return file?.name.includes("竖版")
    ? { kind: "image", url: portrait, width: 600, height: 800 }
    : { kind: "image", url: landscape, width: 800, height: 600 };
}
// The files that are not pictures keep the generic icon, as in the app.
function thumbnail(request: PopupInboxRequest, index: number) {
  const file = attachmentOf(request, index);
  return !file?.isImage ? null : file.name.includes("竖版") ? portrait : landscape;
}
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
function item(session: string, text: string, questions: Question[], minutes: number, agent = "codex", project = "AskHuman", remote = "", file: boolean | typeof attachments = false): PopupInboxRequest {
  const id = "sample-" + ++sequence;
  const note = !questions.length;
  if (remote) macReceivePaused[remote] ??= remote === "Studio";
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
      message: { text, files: Array.isArray(file) ? file : file ? [image] : [] }, questions: note ? [{ message:"", predefinedOptions:[option("已收到")] }] : questions } },
  };
}
const question = (message: string, ...texts: string[]): Question => ({ message, predefinedOptions: texts.map((text,i) => option(text, i === 0)) });
let tasks: TodoEntry[] = [];
function fixtures() {
  tasks = [];
  macReceivePaused = {};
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
  ], 4, "codex", "Field Notes", "", scene === "files" ? attachments : true);
  if (scene === "files" && photo.interaction.type === "ask") {
    photo.interaction.request.message.text = "封面有两张备选照片，另附方案说明和两份裁切数据。可以在预览里逐个翻看，再回答下面的问题。";
  }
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
  focus = (scene === "mixed" ? album : scene === "file" || scene === "files" ? photo : first).requestId;
  if (scene === "empty") { focus = ""; return []; }
  return scene === "one" ? [album] : [first, photo, progress, album, synced];
}
// Mirrors `Geometry::fit` in popup_inbox_geometry.rs (D138). A preview floats over the window as a drawer when the
// window could not widen by the smallest preview; the answer and the Sidebar then keep the layout the closed window has.
// This desk is simpler than the product's rule (`preview_growth`, D134, D146, D149): the window never hangs off the
// desk's edge, and a window the reviewer sized grows only as far as the desk's edge, however little of the preview that
// leaves beyond the smallest one. So the product's other minimums (a share of the preview that must stay visible, and
// the half of it a window held to the edge must give) do not apply here. The native review window
// (examples/persistent_inbox_preview.rs) shares the product's rule, and answers a refusal with no growth, which is a
// floating preview here too.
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
    previewWidth = drawerWidth(width);
  } else if (preview) {
    const room = body - 6;
    mainWidth = drag !== undefined ? Math.min(Math.max(drag, 240), room - 320) : Math.max(360, Math.min(body - 326, preview.answer));
    previewWidth = body - mainWidth - 6;
  }
  return { revision: ++revision, mainWidth, sidebarWidth: left, sidebarPreferred: sideWidth, mainHeight: height,
    previewWidth, frame: { width, height, x:0, y:0 }, limited: cover || drawer, overlay: drawer };
}
async function changeLayout(showList: boolean, open: boolean, avoidInWindowPreview = false) {
  sidebar = showList;
  const inWindowOpen = !!preview && (floating() || frame.clientWidth < 719);
  if (open === !!preview && !(open && avoidInWindowPreview && inWindowOpen)) return layout();
  const before = layout();
  const base = before.frame.width;
  if (preview && !floating() && base !== preview.expanded && !short(base) && before.mainWidth === preview.answer) {
    preferredPreview = before.previewWidth;
  }
  const width = preview && !open ? preview.base : preferredPreview;
  preview = open ? { base, answer: before.mainWidth, expanded: base, withSidebar: !!before.sidebarWidth } : undefined;
  dragged = undefined;
  if (!native) {
    // "drawer" stands for a window that cannot widen (it fills the screen), so the preview always floats over it.
    const grow = fitSelect.value === "drawer" ? 0 : preferredPreview + 6;
    desk.style.setProperty("--preview-extra", `${grow}px`);
    desk.classList.toggle("expanded", open);
    if (sized) {
      // A window the reviewer sized widens by what the desk has room for, and gives it back on closing unless it was
      // sized again meanwhile.
      if (open) frame.style.width = `${Math.min(base + grow, Math.max(base, desk.clientWidth - frame.offsetLeft - EDGE))}px`;
      else if (!resizedOpen) frame.style.width = `${width}px`;
    }
    if (!open) resizedOpen = false;
  }
  const actual = native && reviewHost
    ? await reviewHost.invoke<number>("review_attachment", { open, width, avoidInWindowPreview })
    : frame.clientWidth;
  if (preview) {
    preview.expanded = actual;
    if (avoidInWindowPreview && (floating() || actual < 719)) {
      preview = undefined;
      if (!native) {
        desk.classList.remove("expanded");
        if (sized) frame.style.width = `${base}px`;
      }
    }
  }
  showSize();
  return layout(preview ? actual : frame.clientWidth);
}
// The window's size belongs to the reviewer: its right and bottom edges are dragged like a real window's, never below the
// app's own minimum. Once taken, the growth a preview asks for is done here instead of by the preset widths in the style sheet.
const MIN_WIDTH = 420, MIN_HEIGHT = 480, EDGE = 8;
let sized = false, resizedOpen = false;
const fitSelect = el("fit") as HTMLSelectElement;
fitSelect.value = params.get("fit") ?? "";
const drawerWidth = (width: number) => Math.min(Math.max(dragged ?? preferredPreview, 320), width - 160);
function modeName(width: number) {
  if (!preview) return "未开预览";
  if (width < 719) return "整窗覆盖";
  return floating() ? `浮层 · 预览宽 ${Math.round(drawerWidth(width))}` : "并排";
}
function showSize() {
  const away = native || frame.hidden || !bubble.hidden;
  for (const id of ["sizer", "rs-e", "rs-s", "rs-se"]) el(id).hidden = away;
  if (away) return;
  const width = frame.clientWidth, height = frame.clientHeight;
  el("sizer").textContent = `${width} × ${height} pt · ${modeName(width)}`;
  const d = desk.getBoundingClientRect(), f = frame.getBoundingClientRect();
  const x = f.left - d.left, y = f.top - d.top;
  const at = (id: string, style: Record<string, string>) => Object.assign(el(id).style, style);
  // A handle lies a quarter of its thickness inside the window, the rest over the desk; the corner's is the larger.
  const side = el("rs-e").offsetWidth / 4, floor = el("rs-s").offsetHeight / 4, corner = el("rs-se").offsetWidth / 4;
  at("rs-e", { left: `${x + f.width - side}px`, top: `${y + 14}px`, height: `${Math.max(0, f.height - 14)}px` });
  at("rs-s", { left: `${x + 14}px`, top: `${y + f.height - floor}px`, width: `${Math.max(0, f.width - 14)}px` });
  at("rs-se", { left: `${x + f.width - corner}px`, top: `${y + f.height - corner}px` });
}
function resetSize() {
  sized = resizedOpen = false;
  Object.assign(frame.style, { width: "", height: "", margin: "", justifySelf: "", alignSelf: "" });
  showSize();
}
// A smaller desk (the review page was resized) takes the frame back inside it.
function keepInside() {
  if (!sized) return;
  const room = desk.clientWidth - frame.offsetLeft - EDGE, tall = desk.clientHeight - frame.offsetTop - EDGE;
  if (frame.offsetWidth > room) frame.style.width = `${Math.max(MIN_WIDTH, room)}px`;
  if (frame.offsetHeight > tall) frame.style.height = `${Math.max(MIN_HEIGHT, tall)}px`;
}
function dragEdge(edge: "e" | "s" | "se", down: PointerEvent) {
  down.preventDefault();
  const handle = down.currentTarget as HTMLElement;
  handle.setPointerCapture(down.pointerId);
  handle.classList.add("on");
  document.body.classList.add("sizing");
  const d = desk.getBoundingClientRect(), f = frame.getBoundingClientRect();
  const left = f.left - d.left, top = f.top - d.top;
  // From now on the frame stays where it is and grows to the right and down, as a window does when those edges are dragged.
  desk.classList.remove("narrow");
  el("narrow").classList.remove("on");
  Object.assign(frame.style, { justifySelf: "start", alignSelf: "start", margin: `${top}px 0 0 ${left}px`,
    width: `${f.width}px`, height: `${f.height}px` });
  sized = true;
  if (preview) resizedOpen = true;
  const clamp = (value: number, min: number, max: number) => Math.round(Math.min(Math.max(value, min), Math.max(min, max)));
  const move = (e: PointerEvent) => {
    if (edge !== "s") frame.style.width = `${clamp(f.width + e.clientX - down.clientX, MIN_WIDTH, d.width - left - EDGE)}px`;
    if (edge !== "e") frame.style.height = `${clamp(f.height + e.clientY - down.clientY, MIN_HEIGHT, d.height - top - EDGE)}px`;
    showSize();
  };
  const end = () => {
    handle.classList.remove("on");
    document.body.classList.remove("sizing");
    handle.removeEventListener("pointermove", move);
    handle.removeEventListener("pointerup", end);
    handle.removeEventListener("pointercancel", end);
  };
  handle.addEventListener("pointermove", move);
  handle.addEventListener("pointerup", end);
  handle.addEventListener("pointercancel", end);
}
function showMini(visible: boolean) {
  frame.style.visibility = visible ? "hidden" : "";
  frame.hidden = false;
  bubble.hidden = !visible;
  el("reopen").hidden = true;
  if (visible) bubble.style.height = 44 + Math.min(desk.classList.contains("narrow") ? 2 : 3, list?.rows.length || 1) * 66 + "px";
  showSize();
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
      else { bubble.hidden = true; frame.hidden = true; el("reopen").hidden = false; showSize(); }
      return null;
    default: return null;
  }
}
function previewAction(command: string, data?: unknown) {
  const args = (data ?? {}) as { requestId?: string; dir?: string | null; targetHost?: string; tab?: string };
  const device = args.targetHost === "local" ? "本机" : args.targetHost;
  const names: Record<string, string> = {
    open_history: args.requestId ? "历史记录窗口，定位到这个会话" : "历史记录窗口（已开窗保持现状，新开为全部）",
    open_settings: args.tab === "remote/ios#ios-macs" ? "设备设置（Mac 互联）" : args.tab === "remote/ios#channel-ios" ? "设备设置（iOS 渠道）" : "设置",
    open_todos: args.dir ? "待办窗口，切到这个项目" : "待办窗口（已开窗保持现状，新开为全部待办）",
    open_console_target: device ? `Agent 状态，查看「${device}」` : "Agent",
    open_path: "项目目录", open_agent_console: "Agent", focus_agent_terminal: "终端",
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
    const args = data as { requestId?: string; index: number; action: WorkspaceAction; preview: boolean; sidebar: boolean; paths: string[]; width: number; mainExtent: number; avoidInWindowPreview?: boolean };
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
      case "popup_inbox_layout": return changeLayout(args.sidebar, args.preview, !!args.avoidInWindowPreview);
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
      case "ios_op": {
        const { op } = data as { op: IosOp };
        if (op.op === "state") {
          const macPeers = Object.entries(macReceivePaused).map(([hostId, receivePaused]) => ({ hostId, receivePaused }));
          return { kind: "state", state: { macPeers } };
        }
        if (op.op === "macSetReceivePaused") {
          macReceivePaused[op.hostId] = op.paused;
          return { kind: "done", found: true };
        }
        return null;
      }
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
      case "popup_preview_thumbnail": return thumbnail(request, args.index);
      case "file_icon_data_url": return landscape;
      case "popup_preview_read": return {...args, content:previewContent(request, args.index)};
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
        previewAction(cmd, data);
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
    if (sized && preview && !resizedOpen) frame.style.width = `${preview.base}px`;
    resizedOpen = false;
    preview = undefined;
    dragged = undefined;
    desk.classList.remove("expanded");
    main?.unmount();
    mini?.unmount();
    scene = next;
    syncUrl();
    showMini(false);
    if (mode === "new") pending = fixtures();
    if (mode === "new") seedMarks();
    list = null;
    el("caption").textContent = caption;
    buttons.forEach(b => b.classList.toggle("on", b.dataset.scene === scene));
    showSize();
    if (scene === "devices") el("caption").textContent = "示例数据 · 点数量切换设备。点项目旁的设备名打开菜单，可筛选请求、查看 Agent、暂停或恢复接收、打开设备设置。";
    mini = createApp(Mini).use(i18n);
    mini.mount(bubble);
    main = createApp(Inbox).use(i18n);
    main.mount(el("app"));
    if ((scene === "file" || scene === "files") && mode === "new") {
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
  el("dark").onclick = () => { theme = theme === "light" ? "dark" : "light"; setTheme(); syncUrl(); };
  // The script in the page's head sizes the virtual screen; changing the zoom starts the page over so the browser applies it afresh.
  const zoom = el("zoom") as HTMLSelectElement;
  const zoomed = (window as Window & { __reviewZoom?: { value: string; device: number; width: number } }).__reviewZoom;
  zoom.value = zoomed?.value ?? "auto";
  if (zoomed && zoom.value === "auto") zoom.options[0].textContent = `缩放 · 自动 ${Math.round(zoomed.device / zoomed.width * 100)}%`;
  zoom.onchange = () => {
    try { localStorage.setItem("ah-prototype-zoom", zoom.value); } catch { /* storage may be off */ }
    const next = new URL(location.href);
    next.searchParams.set("zoom", zoom.value);
    location.assign(next);
  };
  // What is being reviewed lives in the address, so a reload (a new zoom, the phone turned around) comes back to the same view.
  function syncUrl() {
    if (native) return;
    const next = new URL(location.href);
    const put = (key: string, value: string | false) => value === false ? next.searchParams.delete(key) : next.searchParams.set(key, value);
    put("scene", scene || false);
    put("fit", fitSelect.value || false);
    put("dark", theme === "dark" && "1");
    put("narrow", desk.classList.contains("narrow") && "1");
    // Inside the app's HTML sandbox the page has an opaque origin and cannot rewrite its own address.
    try { history.replaceState(null, "", next); } catch { /* the view is then simply not kept across a reload */ }
  }
  fitSelect.onchange = syncUrl;
  function narrow(on: boolean) {
    el("narrow").classList.toggle("on",on);
    if (!native) desk.classList.toggle("narrow",on);
    if (!bubble.hidden) showMini(true);
    syncUrl();
  }
  el("narrow").onclick = () => { resetSize(); narrow(!desk.classList.contains("narrow")); };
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
    showSize();
  }).observe(frame);
  new ResizeObserver(() => { keepInside(); showSize(); }).observe(desk);
  for (const edge of ["e", "s", "se"] as const) {
    const handle = el(`rs-${edge}`);
    handle.onpointerdown = event => dragEdge(edge, event);
    handle.ondblclick = resetSize;
  }

}
void start();
