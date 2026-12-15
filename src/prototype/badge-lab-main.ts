// Every registered badge in the compact tile, bare, with a corner chip and with a state dot.
import { createApp, h } from "vue";
import "../styles/tokens.css";
import "../styles/base.css";
import "../styles/workspace-shared.css";
import "../views/console/shell.css";
import { applyTheme } from "../lib/theme";
import type { SessionMark } from "../lib/sessionMarks";
import BrandBadge from "../views/setup/BrandBadge.vue";
import { KNOWN_AGENT_IDS } from "../views/setup/brandBadges";

const params = new URLSearchParams(location.search);
applyTheme(params.has("dark") ? "dark" : "light");
const size = (params.get("size") ?? "compact") as "compact" | "list";

const marks: (SessionMark | null)[] = [
  null,
  { glyph: "A", color: "teal", label: "" },
  { glyph: "i:globe", color: "pink", label: "UI" },
  { glyph: "i", color: "blue", label: "iOS" },
];
const ids = [...KNOWN_AGENT_IDS, "askhuman", "newagent"];

createApp({
  render: () =>
    h(
      "div",
      { class: "agent-ws", style: "display:block;padding:14px 18px;background:var(--ws-soft);color:var(--text-primary);width:420px;height:auto" },
      ids.map((id) =>
        h(
          "div",
          { style: "display:flex;align-items:center;gap:26px;height:34px" },
          [
            ...marks.map((mark) =>
              h("span", { style: "position:relative;display:inline-flex;--cutout:var(--ws-soft)" }, [
                h(BrandBadge, { id, label: id === "newagent" ? "Newagent" : "", size, mark }),
                mark === marks[0]
                  ? h("span", { style: "position:absolute;right:-2.5px;top:-2.5px;width:7px;height:7px;box-sizing:border-box;border-radius:50%;border:1.25px solid var(--ws-soft);background:#30d158" })
                  : null,
              ]),
            ),
            h("span", { style: "font-size:13px;font-weight:500" }, id),
          ],
        ),
      ),
    ),
}).mount("#app");
