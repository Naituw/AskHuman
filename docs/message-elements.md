# Message elements

What a message can show besides plain Markdown, and what every surface does with it.
[`message-elements.json`](message-elements.json) is the register; this page explains how to use it.
`scripts/message-elements.node-test.mjs` checks the register against the repository, so a path or a
fixture named there cannot silently go away.

## Families

| Family | What it is | In the register |
|---|---|---|
| Formatting | Inert markup, footnotes and read-only task lists. | `markdown-html`, `markdown-notes` |
| Embed | A block inside the text, written as a fenced code block with a directive. | `html-preview`, `mermaid` |
| Reference | A Markdown link or image that names something outside the message. | `file-link`, `todo-ref`, `agent-ref` |
| Attachment | A file that travels beside the text, not inside it. | `attachment` |

## What the register records

Each element answers the same questions, one field each. A surface says whether it is `shipped`,
`planned` or `none`, and what it does.

| Field | Question |
|---|---|
| `syntax` | What does an author write? |
| `family` | Embed, reference or attachment? |
| `desktop`, `phone`, `im` | How does each surface render it, and what is its status? |
| `text` | What do search, copy and annotation see? |
| `sidecar` | Does a remote surface need data resolved on the origin device, and how much of it? |
| `capability` | Which capability bit negotiates it? |
| `legacy` | What does a client that does not know it show? |
| `security` | What is the trust boundary? |
| `specs`, `fixtures`, `implementations` | Where the design, the shared test cases and the code are. |

## Rules that hold for every element

- A client that does not know an element shows its label or source as ordinary text. It never fails.
- Text bound for an IM channel carries no link an IM client cannot open: the element is written out as
  plain text first (`todo_refs::flatten` for a todo reference, `agent_refs::flatten_with` for an agent session reference).
- Data a remote surface needs beside the text is resolved only for what the message actually names,
  negotiated by a capability bit, and capped.
- Decoration (a state dot, an icon) is drawn beside the text and is not part of it: search, copy and
  annotation work on what the author wrote.
- Nothing an Agent writes is handed to the system to open. Elements open inside the application.

## Adding an element

1. Answer every field of the register for the new element.
2. Write the shared test cases as a fixture under `ios/Fixtures/wire-v1/` first, then make each
   implementation pass them (Rust, TypeScript, and Swift or `render.js` for the phone).
3. Register it in `message-elements.json` in the same change, with `planned` for the surfaces still to come.
   Flip the status when a surface ships.
4. Name every element on this page's tables if it introduces a new family.

The elements today are `markdown-html`, `markdown-notes`, `html-preview`, `mermaid`, `file-link`, `todo-ref`, `agent-ref` and `attachment`.
