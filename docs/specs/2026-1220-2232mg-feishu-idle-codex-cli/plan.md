# Implementation plan for Feishu continuation

## Context, goals and non-goals

Build [the design](design.md) for the [specified](spec.md) macOS command. Preserve the [confirmed](requirements.md) exclusion of history loading, other interfaces and changed approval behavior. The daemon already has a read-only observer, a number registry and an interjection route.

## Plan-level decisions

Use the verified upstream baseline and implement the two independent local primitives first. This permits isolated checks before attaching either primitive to real events. Reuse existing Rust dependencies and the project's private instance state. Follow the repository's isolation, machine-health, public hygiene and no-workaround rules. A compatible macOS SDK is required for the existing Swift bridge. Run independent preliminary checks before scheduling the Fork jobs. Test the same source in a separate Fork build and verify the Dev binary identity locally before login or channel setup. This adds build latency but avoids changing the daily installation.

## Phases

### P1. Foundations

Covers: REQ-002, REQ-003, REQ-004, REQ-005. Design: B, C, D2, D3.

- In `src-tauri/src/agents/registry.rs`, retain the minimal retired registration and number. Exercise expiry, revival and ordinary cleanup. Covers: REQ-002. Design: B, D2.
- In `src-tauri/src/agents/codex_cli.rs` and its module, exercise profile-scoped enumeration, eligibility, single submission and attribution against a fake Unix socket. Preserve read-only observer tests. Use a controlled clock to test the approved ten-read limit, late history visibility, early completion and slow responses. Verify a single provisional notice on valid acknowledgment and no repeat submission. Covers: REQ-002, REQ-003, REQ-004, REQ-005. Design: C, D3.

### P2. Route authorized input and status

Covers: REQ-001, REQ-002, REQ-003, REQ-004, REQ-005, NFR-001. Design: A, B, C, D1, D2, D3.

- In `src-tauri/src/daemon/runtime/inbound.rs` and related routing code, apply B to Feishu status and direct resolution after P1. Check pagination, the View action on each card, page fallback and callback capacity across overlapping listeners, stale working labels and subsequent loss of availability, one coherent snapshot, incomplete enumeration of enabled profiles, unbound Dev and lookup after eviction. Covers: REQ-001, REQ-002. Design: A, B, D2.
- Connect the sender-checked observer, command reservation, private identity claim, pending-response guard and localized outcomes. Test parallel and repeated events, input order across listener replacement and transitions to idle, single delivery across competing hooks and answers, interrupted working handoff recovery with one warning, a second interruption, checkpoint failures and disconnect recovery, rejection of stale queueing after incomplete history until fresh work, permissions, receipt order under fast consumption, both orders of automatic exit and command admission, first-frame ordering for identified tools and excluded routes. Covers: REQ-001, REQ-003, REQ-004, REQ-005, NFR-001. Design: A, C, D1, D3.

### P3. Verification

Covers: REQ-001, REQ-002, REQ-003, REQ-004, REQ-005, NFR-001, NFR-002. Design: E.

- Inspect the complete diff, exercise isolated tests and run the Dev installation script on the compatible runner. Include the working interjection and pending-response checks. Match commit, source, signature and binary fingerprints. Covers: REQ-005, NFR-001, NFR-002. Design: E.
- Perform the real Mac procedure in the specification with a dedicated test bot. Capture per-case observations and compare the exact session number, thread and input delta. Covers: REQ-001, REQ-002, REQ-003, REQ-004, NFR-002. Design: E.

## Risks and verification

Check the full isolated matrix in the specification, including duplicate delivery during an unknown result. If confirmation evidence is missing, diagnose the protocol before reporting success. In one open terminal, verify the normal expiry of a registration without a dedicated process ID. Either wait more than one hour or set the isolated registration’s last activity to at least 3,601 seconds ago before the sweep. A rebuild or restarted test instance invalidates an affected continuity measurement. Keep operational evidence private and separate from public test reports.

## Requirements coverage

| Requirement | Coverage |
| --- | --- |
| REQ-001 | P2 A/D1, P3 E |
| REQ-002 | P1 B/C, P2 D2, P3 E |
| REQ-003 | P1 C, P2 C, P3 E |
| REQ-004 | P1 C/D3, P2 A, P3 E |
| REQ-005 | P1 C/D3, P2 A/D1, P3 E |
| NFR-001 | P2 A/D1, P3 E |
| NFR-002 | P3 E |

## Verification order after the first candidate

Complete the repair and independent review cycle before repeating the operator-assisted Mac tests. Use simulated expiry, isolated regression and automated build evidence during repair. Preserve previous real observations with their tested commits. After the reviewers identify no outstanding defects, verify the final candidate with the operator once. Keep the final acceptance result separate from the code verdict.
