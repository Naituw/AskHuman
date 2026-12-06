---
name: ios-testflight
description: Build, upload, and deliver AskHuman Mobile updates through both internal and external TestFlight by default. Use for remote iOS updates, friend beta invitations, Beta App Review, or troubleshooting this project's TestFlight delivery.
---

# iOS TestFlight

External boundaries for **AskHuman Mobile** (App ID `6828712684`, Bundle ID `com.naituw.humaninloop.ios`, Team `DMJXDB9H6Q`):

## Audience & credential boundaries
- Default delivery targets all three existing groups: **AskHuman Internal**, **AskHuman Friends**, and **AskHuman Public** (link in `docs/public/ios/testflight.json`). Use `--audience internal` only on explicit request.
- Routine updates never invite new testers, never modify group membership, and never open/resize/close the public link.
- Credentials live in macOS login Keychain (`com.naituw.askhuman.testflight`) + `testflight-signing.keychain-db`, accessed only by the Developer ID-signed `testflight-helper` (never plaintext `.p8` or passwords in argv/env). Non-secret config: `~/.config/askhuman-release/app-store-connect.json`.
- Do not revoke unrelated certificates, increase API privileges, or use ad-hoc signing.

## Delivery steps & release notes
1. Start from a clean commit (`HEAD`); check `node .agents/skills/ios-testflight/scripts/status.mjs` and `changes.mjs` (verify Apple's largest build equals local tag `ios-testflight-N`). Do not ask to confirm notes unless the user explicitly asked.
2. Regenerate Xcode project (`cd ios && xcodegen generate`), archive Release (`CURRENT_PROJECT_VERSION=<N+1>`), run `upload.py <archive>` preflight, then `upload.py <archive> --upload`.
3. Wait for VALID, write `zh-Hans` + `en-US` release notes via `helper.py notes --build <N> --mode write`, then run external flow (`update` Friends → `submit` Beta Review → `start` → `public` preserving existing limit).
4. Create local-only annotated tag `ios-testflight-<N>` (never `git push --tags`).
5. **Release notes**: concise plain text (no Markdown, no commit hashes, no QA checklists, no `Build N` header, 1:1 zh/en bullets with `•`). Avoid Apple-rejected symbols (`✓`, `✕`).
