import type { CompactList } from "./inboxWorkspace";

export type MiniRow = CompactList["rows"][number];
interface Face {
  top?: string;
  title: string;
  choice?: boolean;
  meta?: boolean;
}

export function miniFace(row: MiniRow, card: boolean, side: number, count: (n: number) => string, time: string): Face {
  const { body, question, answers, session, host, project, agent, title } = row;
  const info = project || host || agent;
  const withTime = (label: string) => [label, time].filter(Boolean).join(" · ");
  const text = answers.join(" / ");
  const options = answers.length > 3 || text.length > (card ? 16 : 13) ? count(answers.length) : text;
  if (!card) {
    const one = session || question || options || body || title;
    const two = [body, question, options].find(s => s && s !== one);
    if (side && !two) return { title: withTime(host || info), meta: true };
    const line = side ? two! : one;
    return { title: line, choice: !!text && line === text };
  }

  const main = body || question || options || session || title;
  const top = session && session !== main ? session : info;
  let first: Face = { top, title: main };
  if (question && options && options !== question) {
    const pair = { top: question, title: options, choice: true };
    if ((body && body !== question) || session) return side ? pair : first;
    first = pair;
  } else if (question && question !== main && question !== top) {
    if (side) return { top, title: question };
  } else if (options && options !== main) {
    if (side) return { top, title: options, choice: true };
  }
  if (!side) return first;
  const source = [project, agent, host].find(s => s && s !== first.top && s !== (host || project)) || agent;
  return { top: withTime(source), title: first.choice ? question : main };
}
