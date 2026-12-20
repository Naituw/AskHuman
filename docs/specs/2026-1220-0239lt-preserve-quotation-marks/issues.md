# Popup quotation marks — verification constraints

<a id="native-build"></a>

## Native application build

**Status** Resolved on the SDK 26.5 runner for task 3.1. The local SDK limit remains.

The installed Xcode 16.2 provides macOS SDK 15.2. The existing Swift speech module requires SDK 26. The SDK search found no compatible local copy. Running `xcrun swiftc -swift-version 5 -parse-as-library -typecheck src-tauri/swift/*.swift` reported missing `SpeechAnalyzer`, `SpeechTranscriber` and `AnalyzerInput` in `SpeechEngine.swift`. The [build script](https://github.com/Naituw/AskHuman/blob/b4de3cb052890321d83f5c1c0609e3ecfa9040e0/src-tauri/build.rs#L100-L165) collects the module even on an older deployment target.

A two-job isolated install started under the machine health warning. A later health check exited 2 with 8 GiB of swap in use. After the separate Swift type check confirmed the SDK problem, the build was stopped during dependency compilation (exit 130). It produced no binary. The [original application](implementation.md#original-popup) cannot verify the candidate.

The unchanged [CI workflow](https://github.com/Naituw/AskHuman/blob/b4de3cb052890321d83f5c1c0609e3ecfa9040e0/.github/workflows/build.yml#L90-L104) built the application with SDK 26.5. The [real popup comparison](implementation.md#candidate-results) passed using that binary in temporary app bundles. The [install script](https://github.com/Naituw/AskHuman/blob/b4de3cb052890321d83f5c1c0609e3ecfa9040e0/scripts/install.sh#L358-L370) runs its own Cargo build with development features. It cannot install this prebuilt artifact through that path. The [separate install run](https://github.com/Zts0hg/AskHuman/actions/runs/50583198767) installed the current source in a Dev target. The first health check treated a warning as a failure, another runner had insufficient resources, and a later isolated smoke test rejected the executable's Dev directory. The successful run respected the resource stop and checked a byte-identical copy outside that directory. See the [installed build comparison](implementation.md#installed).

<a id="suite"></a>

## Complete test baseline

**Status** Green for the [current tree](https://github.com/Zts0hg/AskHuman/actions/runs/50581388299) across all nine jobs.

The first single-worker Node script suite failed the existing 200 ms threshold for scanning large lines in `scripts/lint-public-hygiene.node-test.mjs`. The same test passed alone. The full repeat of all 48 Node test files passed with 403 passes, 24 skips and zero failures. No threshold or policy was changed.

The earlier full frontend run on the unmodified checkout had 13 failures across three files. All three passed on targeted rerun. The current branch has 190 passing targeted popup tests. The candidate CI run passed the full frontend and script checks on Apple Silicon, Windows and Linux. Rust tests passed on Apple Silicon and Linux. The [dependency audit](#dependency-audit) and [Windows test](#windows-test) blocked the first baseline. The feature now uses upstream v0.22.0 with both upstream fixes. The quotation patch changes neither the audit nor the Windows path logic.

<a id="dependency-audit"></a>

## Dependency audit

**Status** Resolved by advancing the base. The [audit](https://github.com/Zts0hg/AskHuman/actions/runs/50581388299/job/156075124248) passed.

The [cargo audit job](https://github.com/Zts0hg/AskHuman/actions/runs/50568840191/job/156035803173) reported RUSTSEC-2026-0694 for `ws_stream_tungstenite` 0.15.0. The base and candidate use exactly the same `src-tauri/Cargo.lock` blob (`2e3638ca46fad3c4927112fb9da14e16d56dddb5`). The build matrix runs separately. The quote change leaves the dependencies and audit policy intact. A successful application comparison cannot turn this workflow green.

<a id="windows-test"></a>

## Windows launch command test

**Status** Resolved on the new base. The [Windows job](https://github.com/Zts0hg/AskHuman/actions/runs/50581388299/job/156075124303) passed tests and release compilation.

The [Windows job](https://github.com/Zts0hg/AskHuman/actions/runs/50568840191/job/156035803270) passed frontend checks and Clippy. The Rust test suite reported 4,958 passed, 1 failed and 11 ignored in the main test binary. `windows_script_paths_require_powershell_and_skip_command_lookup` compares a string ending in `System32\WindowsPowerShell\v1.0\powershell.exe` with one ending in `System32/WindowsPowerShell/v1.0/powershell.exe`. The [resolver](https://github.com/Naituw/AskHuman/blob/b4de3cb052890321d83f5c1c0609e3ecfa9040e0/src-tauri/src/integrations/launch_command.rs#L294-L308) joins individual path components. The [test](https://github.com/Naituw/AskHuman/blob/b4de3cb052890321d83f5c1c0609e3ecfa9040e0/src-tauri/src/integrations/launch_command.rs#L668-L697) appends a string containing forward slashes. Neither changed in this patch. No Windows release artifact was built. The earlier upstream job stopped at a different step and does not demonstrate this specific failure.

## Original popup samples

**Status** Baseline and [candidate evidence](implementation.md#candidate-results) are both available for the current macOS host. The [installation and second comparison](implementation.md#installed) cover the current candidate.

Early samples with incomplete steps, unavailable automation or no submission were excluded from end-to-end conclusions. Later tests used separate temporary app bundles, verified original binary identity, isolated accounts and synthetic inputs. See the [field results](implementation.md#original-popup). Preserve original and candidate labels in any further user-visible test.
