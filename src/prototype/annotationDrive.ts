// Drives the product's own annotation layer the way a person does (select a passage of the message, press the button,
// type, add), so a prototype state with an annotation can be reached on load. The same steps as AnnotationsFrame.vue.
const sleep = (ms: number) => new Promise<void>((resolve) => window.setTimeout(resolve, ms));

async function waitFor<T>(find: () => T | null | undefined, ms = 6000): Promise<T | null> {
  const until = Date.now() + ms;
  for (;;) {
    const found = find();
    if (found) return found;
    if (Date.now() > until) return null;
    await sleep(60);
  }
}

const $ = <T extends Element>(selector: string) => document.querySelector<T>(selector);

/** Select a passage of the annotatable text as a mouse drag would: press, the selection forms, release. */
async function select(phrase: string): Promise<boolean> {
  const root = await waitFor(() => $<HTMLElement>("[data-annotation-root]"));
  if (!root) return false;
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    const index = (node as Text).data.indexOf(phrase);
    if (index < 0) continue;
    const range = document.createRange();
    range.setStart(node, index);
    range.setEnd(node, index + phrase.length);
    root.dispatchEvent(new MouseEvent("pointerdown", { bubbles: true }));
    const selection = window.getSelection()!;
    selection.removeAllRanges();
    selection.addRange(range);
    document.dispatchEvent(new MouseEvent("pointerup", { bubbles: true }));
    return !!(await waitFor(() => $(".an-fab")));
  }
  return false;
}

/** Add one annotation on `phrase` with `text` as its note. */
export async function addAnnotation(phrase: string, text: string): Promise<void> {
  await waitFor(() => $("[data-annotation-root]") && $(".popup-main > .footer"));
  await sleep(250);
  if (!(await select(phrase))) return;
  $<HTMLButtonElement>(".an-fab")?.click();
  const box = await waitFor(() => $<HTMLTextAreaElement>(".an-editor .an-textarea"));
  if (!box) return;
  box.value = text;
  box.dispatchEvent(new Event("input", { bubbles: true }));
  await sleep(60);
  $<HTMLButtonElement>(".an-editor .btn-primary")?.click();
  await waitFor(() => !$(".an-editor"));
  await sleep(60);
}
