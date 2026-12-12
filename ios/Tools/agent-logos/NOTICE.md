# Agent logos

The marks of the Agents the iOS app shows next to their requests and sessions. They only identify
the Agent a request comes from; the names and marks belong to their owners (Anthropic, Anysphere,
OpenAI, xAI, DeepSeek and the Pi project) and AskHuman is not affiliated with any of them.

| File | Mark | Source |
|---|---|---|
| `claude.svg` | Claude | [LobeHub Icons](https://github.com/lobehub/lobe-icons) `claude` |
| `cursor.svg` | Cursor | LobeHub Icons `cursor` |
| `codex.svg` | Codex | LobeHub Icons `codex` |
| `grok.svg` | Grok | LobeHub Icons `grok` |
| `pi.svg` | Pi | The official logo from https://pi.dev/logo-auto.svg, cropped to its bounds |
| `dsh.svg` | DeepSeek Harness | LobeHub Icons `deepseek` |
| `antigravity.svg` | Antigravity | The arch outline of LobeHub Icons `antigravity` (it matches the outline of Google's own icon, see its [press page](https://antigravity.google/press/), by eye); the colors are redrawn as plain gradients after Google's full-colour icon |

`make-logos.sh` turns the sources into the vector assets in
`ios/AskHuman/Resources/Assets.xcassets/AgentLogos`. The Mac setup wizard imports these same SVG files
(`src/views/setup/brandBadges.ts`), so a logo exists once; renaming or replacing one affects both apps.

LobeHub Icons is distributed under the MIT License:

MIT License

Copyright (c) 2023 LobeHub

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
