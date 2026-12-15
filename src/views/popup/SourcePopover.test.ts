import { h, nextTick } from "vue";
import { mount, flushPromises, type VueWrapper } from "@vue/test-utils";
import { createI18n } from "vue-i18n";
import { beforeEach, afterEach, describe, expect, it, vi } from "vitest";
import en from "../../i18n/en";
const mocks=vi.hoisted(()=>({ agent:vi.fn(), project:vi.fn(), terminal:vi.fn(), copy:vi.fn(), click:vi.fn(), timeline:vi.fn(), openHistory:vi.fn() }));
vi.mock("../../lib/ipc",()=>({ popupAgentInfo:mocks.agent,popupProjectInfo:mocks.project,popupOpenTerminal:mocks.terminal,sessionTitleTimeline:mocks.timeline,openHistorySession:mocks.openHistory }));
import SourcePopover from "./SourcePopover.vue";
describe("source information cards",()=>{
  const wrappers:VueWrapper[]=[];
  beforeEach(()=>{
    vi.useFakeTimers();vi.clearAllMocks();
    Object.defineProperty(navigator,"clipboard",{ configurable:true,value:{ writeText:mocks.copy.mockResolvedValue(undefined) } });
    mocks.agent.mockResolvedValue({ model:"current-model",reasoning:"high",context:{usedTokens:20000,windowTokens:200000,remainingPercent:90,estimated:false} });
    mocks.project.mockResolvedValue({ branch:"main",detached:false,changes:{total:3,staged:1,unstaged:1,untracked:1} });
    mocks.terminal.mockResolvedValue(undefined);
    mocks.timeline.mockResolvedValue([]);
    mocks.openHistory.mockResolvedValue(undefined);
  });
  afterEach(()=>{wrappers.forEach(w=>w.unmount());wrappers.length=0;vi.useRealTimers();vi.restoreAllMocks();document.body.innerHTML="";});
  function start(kind:"agent"|"project"="agent") {
    const wrapper=mount(SourcePopover,{attachTo:document.body,props:{kind,requestId:"request-a",active:true,label:kind==="agent"?"Codex":"Repo",agentKind:"codex",sessionId:"exact-session",sessionTitle:"Native task name",project:"/repo/a",callerCwd:"/tmp/report"},
      slots:{default:()=>h("button",{class:"brand-chip",onClick:mocks.click},kind==="agent"?"Codex":"Repo")},global:{plugins:[createI18n({legacy:false,locale:"en",messages:{en}})]}});
    wrappers.push(wrapper);return wrapper;
  }
  async function hover(wrapper:VueWrapper) { await wrapper.find(".source-popover-anchor").trigger("mouseenter");await vi.advanceTimersByTimeAsync(100);await flushPromises(); }
  it("waits exactly 100ms, displays exact session facts in a floating card and keeps the original click",async()=>{
    const wrapper=start();await wrapper.find(".source-popover-anchor").trigger("mouseenter");await vi.advanceTimersByTimeAsync(99);
    expect(document.querySelector('[role="dialog"]')).toBeNull();expect(mocks.agent).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(1);await flushPromises();
    expect(document.querySelector('[role="dialog"]')?.textContent).toContain("Native task name");
    expect(document.querySelector('[role="dialog"]')?.textContent).toContain("current-model");
    expect(wrapper.find('[role="dialog"]').exists()).toBe(false);
    expect(mocks.agent).toHaveBeenCalledWith("request-a");expect(mocks.project).not.toHaveBeenCalled();
    await wrapper.find("button").trigger("click");expect(mocks.click).toHaveBeenCalledOnce();
  });
  it("opens the workspace session on click and targets its existing terminal", async () => {
    const wrapper = start();
    await wrapper.setProps({ clickOnly: true, canFocusTerminal: true, receivedAt: Date.now() });
    await hover(wrapper);
    expect(mocks.agent).not.toHaveBeenCalled();
    await wrapper.find("button").trigger("click");
    await flushPromises();
    const card = document.querySelector(".session-card")!;
    expect(card.textContent).toContain("Received");
    expect(card.textContent).toContain("High");
    expect(card.textContent).toContain("90% left");
    expect(card.querySelector<HTMLElement>(".session-usage span")!.style.width).toBe("10%");
    expect(wrapper.emitted("focusTerminal")).toBeUndefined();
    card.querySelector<HTMLButtonElement>(".session-terminal")!.click();
    await nextTick();
    expect(wrapper.emitted("focusTerminal")).toHaveLength(1);
    expect(mocks.terminal).not.toHaveBeenCalled();
    expect(document.querySelector(".session-card")).toBeNull();
  });
  it("uses just the remote identity when no local session actions are available", async () => {
    const wrapper = start();
    await wrapper.setProps({ clickOnly: true, remote: "Mac mini" });
    await wrapper.find("button").trigger("click");
    await flushPromises();
    const card = document.querySelector(".session-card")!;
    expect(card.textContent).toContain("Mac mini");
    expect(card.querySelector(".session-terminal")).toBeNull();
    expect(card.querySelector(".session-settings")).toBeNull();
    expect(mocks.agent).not.toHaveBeenCalled();
  });
  it("copies the full identity and closes on Escape without cancelling the question",async()=>{
    const cancel=vi.fn();window.addEventListener("keydown",cancel);
    const wrapper=start();await hover(wrapper);
    (document.querySelector('[aria-label="Copy session ID"]') as HTMLButtonElement).click();await flushPromises();
    expect(mocks.copy).toHaveBeenCalledWith("exact-session");
    window.dispatchEvent(new KeyboardEvent("keydown",{key:"Escape",bubbles:true,cancelable:true}));await nextTick();
    expect(document.querySelector('[role="dialog"]')).toBeNull();expect(cancel).not.toHaveBeenCalled();window.removeEventListener("keydown",cancel);
  });
  it("puts paths and Git in the project card and restricts terminal actions to known targets",async()=>{
    const wrapper=start("project");await hover(wrapper);
    const card=document.querySelector('[role="dialog"]')!;
    expect(card.textContent).toContain("/repo/a");expect(card.textContent).toContain("/tmp/report");expect(card.textContent).toContain("main");
    expect(card.textContent).not.toContain("exact-session");expect(mocks.agent).not.toHaveBeenCalled();
    const terminal=card.querySelectorAll<HTMLButtonElement>('[aria-label="Open in terminal"]');terminal[1].click();await flushPromises();
    expect(mocks.terminal).toHaveBeenCalledWith("request-a","caller");
    card.querySelector<HTMLButtonElement>('[aria-label="Copy path"]')!.click();await flushPromises();expect(mocks.copy).toHaveBeenCalledWith("/repo/a");
  });
  it("does not poll an open card and drops a late result when the request is hidden",async()=>{
    const wrapper=start();await hover(wrapper);await vi.advanceTimersByTimeAsync(5000);expect(mocks.agent).toHaveBeenCalledOnce();
    await wrapper.setProps({active:false});expect(document.querySelector('[role="dialog"]')).toBeNull();
    await wrapper.setProps({active:true});let resolve!:(value:unknown)=>void;mocks.agent.mockReturnValueOnce(new Promise(r=>{resolve=r;}));
    await wrapper.find(".source-popover-anchor").trigger("mouseenter");await vi.advanceTimersByTimeAsync(100);
    await wrapper.setProps({active:false});resolve({model:"late-wrong-request"});await flushPromises();
    expect(document.querySelector('[role="dialog"]')).toBeNull();
  });
  it("marks a session that runs in Max mode and says nothing otherwise",async()=>{
    mocks.agent.mockResolvedValue({ model:"big-model",maxMode:true });
    const on=start();await hover(on);
    const badge=document.querySelector('[data-testid="source-max"]');
    expect(badge?.textContent).toBe("Max");
    expect(badge?.getAttribute("title")).toContain("billed at API rates");
    on.unmount();wrappers.length=0;document.body.innerHTML="";
    for (const maxMode of [false,null,undefined]) {
      mocks.agent.mockResolvedValue({ model:"small-model",maxMode });
      const off=start();await hover(off);
      expect(document.querySelector('[role="dialog"]')?.textContent).toContain("small-model");
      expect(document.querySelector('[data-testid="source-max"]')).toBeNull();
      off.unmount();wrappers.length=0;document.body.innerHTML="";
    }
  });
  describe("title history",()=>{
    const periods=[
      { title:"Fix popup",src:"agent",fromMs:1000,toMs:2000,requests:2 },
      { title:"Hopper analysis",src:"manual",fromMs:2000,toMs:3000,requests:1 },
      { title:"Native task name",src:"agent",fromMs:3000,toMs:null,requests:0 },
    ];
    it("lists the titles the session has had under its facts, newest first",async()=>{
      mocks.timeline.mockResolvedValue(periods);
      const wrapper=start();await hover(wrapper);
      expect(mocks.timeline).toHaveBeenCalledWith("codex","exact-session");
      const section=document.querySelector('[data-testid="source-titles"]')!;
      expect([...section.querySelectorAll(".stl-title")].map(node=>node.textContent)).toEqual(["Native task name","Hopper analysis","Fix popup"]);
      expect(document.querySelector('[role="dialog"]')?.textContent).toContain("current-model");
    });
    it("shows nothing extra for a session with a single title",async()=>{
      mocks.timeline.mockResolvedValue(periods.slice(2));
      const wrapper=start();await hover(wrapper);
      expect(document.querySelector('[data-testid="source-titles"]')).toBeNull();
      expect(document.querySelector('[role="dialog"]')?.textContent).toContain("current-model");
    });
    it("keeps the other facts when the history cannot be read, and asks nothing for a project card",async()=>{
      mocks.timeline.mockRejectedValue(new Error("daemon unavailable"));
      const agent=start();await hover(agent);
      expect(document.querySelector('[data-testid="source-titles"]')).toBeNull();
      expect(document.querySelector('[role="dialog"]')?.textContent).toContain("current-model");
      agent.unmount();wrappers.length=0;document.body.innerHTML="";mocks.timeline.mockClear();
      const project=start("project");await hover(project);
      expect(mocks.timeline).not.toHaveBeenCalled();
    });
    it("keeps the history when the Agent's facts cannot be read",async()=>{
      mocks.timeline.mockResolvedValue(periods);
      mocks.agent.mockRejectedValue(new Error("popup request is no longer pending"));
      const wrapper=start();await hover(wrapper);
      const section=document.querySelector('[data-testid="source-titles"]')!;
      expect([...section.querySelectorAll(".stl-title")].map(node=>node.textContent)).toEqual(["Native task name","Hopper analysis","Fix popup"]);
      expect(document.querySelector('[role="dialog"]')?.textContent).not.toContain("current-model");
    });
    it("draws the history without waiting for slow facts, and the facts when they arrive",async()=>{
      mocks.timeline.mockResolvedValue(periods);
      let resolve!:(value:unknown)=>void;
      mocks.agent.mockReturnValueOnce(new Promise(r=>{resolve=r;}));
      const wrapper=start();await hover(wrapper);
      expect(document.querySelector('[data-testid="source-titles"]')).not.toBeNull();
      expect(document.querySelector('[role="dialog"]')?.textContent).not.toContain("late-model");
      resolve({ model:"late-model" });await flushPromises();
      expect(document.querySelector('[data-testid="source-titles"]')).not.toBeNull();
      expect(document.querySelector('[role="dialog"]')?.textContent).toContain("late-model");
    });
    it("drops a history that arrives after the card has closed",async()=>{
      let resolve!:(value:unknown)=>void;
      mocks.timeline.mockReturnValueOnce(new Promise(r=>{resolve=r;}));
      const wrapper=start();await hover(wrapper);
      await wrapper.setProps({active:false});
      resolve(periods);await flushPromises();
      expect(document.querySelector('[role="dialog"]')).toBeNull();
      await wrapper.setProps({active:true});mocks.timeline.mockResolvedValue([]);
      await hover(wrapper);
      expect(document.querySelector('[data-testid="source-titles"]')).toBeNull();
    });
    it("closes the card once it has opened History",async()=>{
      mocks.timeline.mockResolvedValue(periods);
      const wrapper=start();await hover(wrapper);
      document.querySelector<HTMLButtonElement>('[data-testid="session-title-open-session"]')!.click();await flushPromises();
      expect(mocks.openHistory).toHaveBeenCalledWith("codex","exact-session",undefined,undefined);
      expect(document.querySelector('[role="dialog"]')).toBeNull();
    });
  });
  it("omits unavailable fields and only keeps one source card open",async()=>{
    mocks.agent.mockResolvedValue({});const a=start(),p=start("project");await hover(a);
    expect(document.querySelector('[role="dialog"]')?.textContent).not.toContain("Model");
    await hover(p);expect(document.querySelectorAll('[role="dialog"]').length).toBe(1);
    expect(document.querySelector('[role="dialog"]')?.textContent).toContain("/repo/a");
  });
  describe("focus",()=>{
    const card=()=>document.querySelector('[role="dialog"]');
    const chipOf=(wrapper:VueWrapper)=>wrapper.find(".brand-chip").element as HTMLButtonElement;
    const tab=()=>window.dispatchEvent(new KeyboardEvent("keydown",{key:"Tab",bubbles:true,cancelable:true}));
    it("drops the initial focus WebKit gives a page that owns no focus, and does not open the card",async()=>{
      // The first control of a freshly loaded page is focused while its window is still hidden, long before anyone looks.
      vi.spyOn(document,"hasFocus").mockReturnValue(false);
      const wrapper=start(),chip=chipOf(wrapper);chip.focus();await vi.advanceTimersByTimeAsync(500);await flushPromises();
      expect(card()).toBeNull();expect(mocks.agent).not.toHaveBeenCalled();expect(document.activeElement).not.toBe(chip);
    });
    it("keeps a focus restored while the page is focused but does not open the card for it",async()=>{
      const wrapper=start(),chip=chipOf(wrapper);chip.focus();await vi.advanceTimersByTimeAsync(500);await flushPromises();
      expect(card()).toBeNull();expect(mocks.agent).not.toHaveBeenCalled();expect(document.activeElement).toBe(chip);
    });
    it("opens the card when Tab reaches the chip, and ignores a Tab that is long past",async()=>{
      const wrapper=start(),chip=chipOf(wrapper);
      tab();chip.focus();await flushPromises();expect(card()?.textContent).toContain("Native task name");
      chip.blur();await vi.advanceTimersByTimeAsync(200);expect(card()).toBeNull();
      tab();await vi.advanceTimersByTimeAsync(500);chip.focus();await vi.advanceTimersByTimeAsync(200);await flushPromises();expect(card()).toBeNull();
    });
    it("opens the card when the chip is pressed, but not when something else is",async()=>{
      const wrapper=start(),chip=chipOf(wrapper);
      document.body.dispatchEvent(new Event("pointerdown",{bubbles:true}));chip.focus();await flushPromises();expect(card()).toBeNull();
      chip.blur();await wrapper.find(".brand-chip").trigger("pointerdown");chip.focus();await flushPromises();expect(card()).not.toBeNull();
    });
    it("gives the focus back to the chip on Escape without opening the card again",async()=>{
      const wrapper=start(),chip=chipOf(wrapper);
      tab();chip.focus();await flushPromises();await vi.advanceTimersByTimeAsync(500);
      window.dispatchEvent(new KeyboardEvent("keydown",{key:"ArrowDown",bubbles:true,cancelable:true}));await flushPromises();
      expect(card()?.contains(document.activeElement)).toBe(true);
      window.dispatchEvent(new KeyboardEvent("keydown",{key:"Escape",bubbles:true,cancelable:true}));await vi.advanceTimersByTimeAsync(500);await flushPromises();
      expect(card()).toBeNull();expect(document.activeElement).toBe(chip);
    });
    it("closes a card that is open when the window is hidden",async()=>{
      const wrapper=start();await hover(wrapper);expect(card()).not.toBeNull();
      vi.spyOn(document,"visibilityState","get").mockReturnValue("hidden");
      document.dispatchEvent(new Event("visibilitychange"));await nextTick();expect(card()).toBeNull();
    });
  });
});
