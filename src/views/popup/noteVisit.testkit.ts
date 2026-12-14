export function noteContent(visit: Element) {
  return visit.querySelector<HTMLElement>(".content")!;
}

export function noteRoots(content: HTMLElement, id: string) {
  return [...content.querySelectorAll<HTMLElement>(`:scope > [data-note-member="${CSS.escape(id)}"]`)];
}

export function noteRoot(content: HTMLElement, id: string, selector: string) {
  const member = `:scope > [data-note-member="${CSS.escape(id)}"]`;
  return content.querySelector<HTMLElement>(`${member}:is(${selector}), ${member} ${selector}`);
}

export function noteHeads(content: HTMLElement) {
  return [...content.querySelectorAll<HTMLElement>(":scope > .ng-head[data-note-member]")];
}
