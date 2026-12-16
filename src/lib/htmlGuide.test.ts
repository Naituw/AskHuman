import { describe, expect, it } from "vitest";
import guideSource from "../../src-tauri/src/cli/html_guide.rs?raw";
import {
  HTML_PREVIEW_MAX_AUTO_BLOCKS,
  HTML_PREVIEW_MAX_BYTES,
  HTML_SEAMLESS_MAX_HEIGHT,
} from "./htmlSandbox";
import { sandboxTokenDeclarations } from "./htmlSandboxTokens";

// `AskHuman help html` prints a guide that the binary carries (src-tauri/src/cli/html_guide.rs). What it tells an agent about this app has to stay true: the numbers
// are the front end's own constants, and every variable it names has to be published to the page.

function guide(name: "EN" | "ZH"): string {
  const match = new RegExp(`const ${name}: &str = r#"([\\s\\S]*?)"#;`).exec(guideSource);
  if (!match) throw new Error(`no ${name} guide in html_guide.rs`);
  return match[1];
}

const GUIDES = { EN: guide("EN"), ZH: guide("ZH") } as const;

describe("the HTML guide an agent reads before it writes a preview", () => {
  it("states the limits the front end enforces", () => {
    const kilobytes = `${HTML_PREVIEW_MAX_BYTES / 1024} KB`;
    const height = `${HTML_SEAMLESS_MAX_HEIGHT} px`;
    expect(GUIDES.EN).toContain(kilobytes);
    expect(GUIDES.ZH).toContain(kilobytes);
    expect(GUIDES.EN).toContain(height);
    expect(GUIDES.ZH).toContain(height);
    expect(GUIDES.EN).toContain(`The first ${HTML_PREVIEW_MAX_AUTO_BLOCKS} previews of a message`);
    expect(GUIDES.ZH).toContain(`前 ${HTML_PREVIEW_MAX_AUTO_BLOCKS} 个预览`);
  });

  it("names only variables that every inline preview is given", () => {
    for (const theme of ["light", "dark"] as const) {
      const published = new Set(
        Array.from(sandboxTokenDeclarations(theme).matchAll(/(--[a-z][a-z0-9-]*)\s*:/g), (m) => m[1]),
      );
      for (const [language, text] of Object.entries(GUIDES)) {
        const named = new Set(text.match(/--[a-z][a-z0-9-]*/g) ?? []);
        expect(named.size, `${language} names no variables`).toBeGreaterThan(8);
        for (const variable of named) {
          expect(published.has(variable), `${language} guide names ${variable}, not published in ${theme}`).toBe(true);
        }
      }
    }
  });

  it("names the series variables as the range the page can use", () => {
    const published = sandboxTokenDeclarations("light");
    for (let n = 1; n <= 6; n += 1) expect(published).toContain(`--viz-series-${n}:`);
    expect(published).not.toContain("--viz-series-7:");
  });

  it("keeps the two languages in step", () => {
    const variables = (text: string) => [...new Set(text.match(/--[a-z][a-z0-9-]*/g) ?? [])].sort();
    expect(variables(GUIDES.ZH)).toEqual(variables(GUIDES.EN));
    for (const text of Object.values(GUIDES)) {
      expect(text).toContain("```html preview");
      expect(text).toContain("prefers-color-scheme");
      expect(text).toContain("[user_annotations]");
    }
  });
});
