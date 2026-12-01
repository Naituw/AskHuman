export function noteContent(visit: Element) {
  return visit.querySelector<HTMLElement>(".content")!;
}

export function noteRoots(content: HTMLElement, id: string) {
  return [...content.querySelectorAll<HTMLElement>(`:scope > [data-note-member="${CSS.escape(id)}"]`)];
}

export function noteRoot(content: HTMLElement, id: string, selector: string) {
  return content.querySelector<HTMLElement>(`:scope > ${selector}[data-note-member="${CSS.escape(id)}"]`);
}

export function noteHeads(content: HTMLElement) {
  return [...content.querySelectorAll<HTMLElement>(":scope > .ng-head[data-note-member]")];
}
