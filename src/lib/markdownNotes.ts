import type MarkdownIt from "markdown-it";

// Keep definitions in document order, including unreferenced ones, as in the file renderer.
export function installNotes(md: MarkdownIt) {
  md.disable(["footnote_inline", "footnote_tail"]);
  md.core.ruler.after("inline", "notes_and_tasks", state => {
    const numbers = new Map<string, number>();
    const number = (label: string) => {
      if (!numbers.has(label)) numbers.set(label, numbers.size + 1);
      return numbers.get(label);
    };
    const tokens = state.tokens;
    for (const [index, token] of tokens.entries()) {
      if (token.type === "footnote_reference_open") token.meta.number = number(token.meta.label);
      if (token.type !== "inline" || !token.children) continue;
      for (const child of token.children) {
        if (child.type === "footnote_ref") child.meta.number = number(child.meta.label);
      }
      if (tokens[index - 2]?.type !== "list_item_open" || tokens[index - 1].type !== "paragraph_open") continue;
      const marker = /^\[([ xX])\](?:[ \t]+|$)/.exec(token.content);
      const first = token.children[0];
      if (!marker || first?.type !== "text") continue;
      first.content = first.content.slice(marker[0].length);
      const checkbox = new state.Token("task_checkbox", "input", 0);
      checkbox.attrSet("disabled", "");
      checkbox.attrSet("type", "checkbox");
      if (marker[1] !== " ") checkbox.attrSet("checked", "");
      token.children.unshift(checkbox);
    }
  });
  const { escapeHtml } = md.utils;
  md.renderer.rules.footnote_ref = (tokens, i) => {
    const { label, number } = tokens[i].meta;
    return '<sup class="footnote-reference"><a href="#' + escapeHtml(encodeURIComponent(label)) + '">' + number + "</a></sup>";
  };
  md.renderer.rules.footnote_reference_open = (tokens, i) => {
    const { label, number } = tokens[i].meta;
    return '<div class="footnote-definition" id="' + escapeHtml(label) + '"><sup class="footnote-definition-label">' + number + "</sup>\n";
  };
  md.renderer.rules.footnote_reference_close = () => "</div>\n";
  md.renderer.rules.task_checkbox = (tokens, i, options, _, self) => self.renderToken(tokens, i, options) + "\n";
}
