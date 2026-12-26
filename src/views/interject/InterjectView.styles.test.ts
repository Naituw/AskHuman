import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import interjectView from "../InterjectView.vue?raw";
import { createCascade, styleBlock } from "../popup/cssCascade.testkit";

// Vitest stubs `.css` imports even with `?raw`, so read shared entry stylesheets from disk.
let cascade!: ReturnType<typeof createCascade>;
beforeAll(async () => {
  const { readFileSync } = await vi.importActual<{ readFileSync(path: string, encoding: "utf8"): string }>("node:fs");
  const baseCss = readFileSync("src/styles/base.css", "utf8");
  const controlsCss = readFileSync("src/styles/controls.css", "utf8");
  // Secondary windows load tokens/base/controls plus the view's own stylesheet without popup.css.
  cascade = createCascade(
    `${baseCss}\n${controlsCss}\n${styleBlock(interjectView)}`,
    { ":focus-within": ".is-focus-within", ":focus-visible": ".is-focus-visible", ":focus": ".is-focused" },
  );
});

afterEach(() => { document.body.innerHTML = ""; });

describe("standalone InterjectView secondary-entry styles", () => {
  it("styles the composer, floating attachment button, footer alignment, and button shortcuts without popup.css", () => {
    document.body.innerHTML = `
      <div class="interject">
        <div class="ij-body">
          <div class="answer-composer ij-composer">
            <div class="input-wrap is-focus-within">
              <textarea class="textarea is-focused is-focus-visible"></textarea>
              <button class="img-btn" type="button"><svg></svg></button>
            </div>
          </div>
        </div>
        <footer class="footer ij-footer">
          <button type="button" class="btn">Cancel <kbd class="sc">⌘W</kbd></button>
          <span class="spacer"></span>
          <button type="button" class="btn btn-primary">Send <kbd class="sc">⌘↩</kbd></button>
        </footer>
      </div>`;

    const composer = document.querySelector(".ij-composer")!;
    const inputWrap = document.querySelector(".ij-composer .input-wrap")!;
    const textarea = document.querySelector(".ij-composer .textarea")!;
    const imgBtn = document.querySelector(".ij-composer .img-btn")!;
    const imgIcon = document.querySelector(".ij-composer .img-btn svg")!;
    const footer = document.querySelector(".ij-footer")!;
    const spacer = document.querySelector(".ij-footer .spacer")!;
    const cancelBtn = document.querySelector(".ij-footer .btn")!;
    const cancelSc = document.querySelector(".ij-footer .btn .sc")!;
    const primarySc = document.querySelector(".ij-footer .btn-primary .sc")!;

    expect(cascade(composer, "display")).toBe("flex");
    expect(cascade(composer, "flex-direction")).toBe("column");
    expect(cascade(inputWrap, "position")).toBe("relative");
    expect(cascade(inputWrap, "display")).toBe("flex");
    expect(cascade(inputWrap, "content", "::after")).toBe('""');
    expect(cascade(inputWrap, "position", "::after")).toBe("absolute");
    expect(cascade(inputWrap, "box-shadow", "::after")).toBe("var(--focus-ring)");
    expect(cascade(textarea, "box-shadow")).toBe("var(--clickable-shadow)");

    expect(cascade(imgBtn, "position")).toBe("absolute");
    expect(cascade(imgBtn, "right")).toBe("8px");
    expect(cascade(imgBtn, "bottom")).toBe("8px");
    expect(cascade(imgBtn, "width")).toBe("26px");
    expect(cascade(imgBtn, "height")).toBe("26px");
    expect(cascade(imgBtn, "background")).toBe("transparent");
    expect(cascade(imgIcon, "width")).toBe("17px");
    expect(cascade(imgIcon, "height")).toBe("17px");

    expect(cascade(footer, "display")).toBe("flex");
    expect(cascade(footer, "align-items")).toBe("center");
    expect(cascade(footer, "padding")).toBe("var(--space-3) var(--space-4)");
    expect(cascade(spacer, "flex")).toBe("1 1 auto");
    expect(cascade(cancelBtn, "white-space")).toBe("nowrap");
    expect(cascade(cancelSc, "font-size")).toBe("11px");
    expect(cascade(cancelSc, "margin-left")).toBe("6px");
    expect(cascade(cancelSc, "opacity")).toBe("0.75");
    expect(cascade(primarySc, "opacity")).toBe("0.85");
  });
});
