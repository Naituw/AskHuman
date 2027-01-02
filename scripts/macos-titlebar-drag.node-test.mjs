import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

test("MacTitlebarDrag hides hole controls before removal so AppKit recomputes empty-hole drag regions and resyncs on display/fullscreen changes", {
  skip: process.platform !== "darwin" && "requires macOS",
}, t => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "askhuman-titlebar-drag-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const main = path.join(root, "main.swift");
  fs.writeFileSync(main, String.raw`
import AppKit
import WebKit

final class SpyContentView: NSView {
    var removedControlHiddenStates: [Bool] = []

    override func willRemoveSubview(_ subview: NSView) {
        if subview is NSControl {
            removedControlHiddenStates.append(subview.isHidden)
        }
        super.willRemoveSubview(subview)
    }
}

final class SpyWebView: WKWebView {
    var evaluatedScripts: [String] = []

    override func evaluateJavaScript(_ javaScriptString: String, completionHandler: ((Any?, Error?) -> Void)? = nil) {
        evaluatedScripts.append(javaScriptString)
        completionHandler?(nil, nil)
    }
}

func fail(_ msg: String) -> Never {
    fputs("FAIL: \(msg)\n", stderr)
    exit(1)
}

let app = NSApplication.shared
app.setActivationPolicy(.prohibited)

let window = NSWindow(
    contentRect: NSRect(x: -10000, y: -10000, width: 820, height: 600),
    styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView],
    backing: .buffered,
    defer: false
)
window.titlebarAppearsTransparent = true
window.titleVisibility = .hidden

let contentView = SpyContentView(frame: window.contentView!.bounds)
contentView.autoresizingMask = [.width, .height]
let webView = SpyWebView(frame: contentView.bounds, configuration: WKWebViewConfiguration())
webView.autoresizingMask = [.width, .height]
contentView.addSubview(webView)
window.contentView = contentView

let winPtr = Unmanaged.passUnretained(window).toOpaque()
let wvPtr = Unmanaged.passUnretained(webView).toOpaque()

guard ahTitlebarDragInstall(winPtr, wvPtr) == 1 else {
    fail("ahTitlebarDragInstall returned 0")
}

var width = 0.0
var bandHeight = 0.0
var originX = 0.0
var pageZoom = 0.0
guard ahTitlebarDragMetrics(winPtr, &width, &bandHeight, &originX, &pageZoom) == 1 else {
    fail("ahTitlebarDragMetrics returned 0")
}
guard abs(width - 820.0) <= 0.5 && bandHeight > 40.0 else {
    fail("unexpected metrics width=\(width) bandHeight=\(bandHeight)")
}

// Before frontend sync, the full-band default safety hole blocks dragging everywhere in the band.
let topY = Double(window.frame.height) - 20.0
guard !ahTitlebarDragOwnsPoint(winPtr, 200.0, topY) else {
    fail("expected full-band default hole to block drag before frontend sync")
}

// 1. Transition from full-band default hole to zero holes (History default open: 820x71 header).
contentView.removedControlHiddenStates.removeAll()
guard ahTitlebarDragSetHoles(winPtr, nil, 0) == 1 else {
    fail("ahTitlebarDragSetHoles(empty) returned 0")
}
guard ahTitlebarDragOwnsPoint(winPtr, 200.0, topY) else {
    fail("expected ownsPoint == true in titlebar after clearing holes")
}
// 4pt resize margin must still be excluded.
guard !ahTitlebarDragOwnsPoint(winPtr, 2.0, topY) else {
    fail("expected 4pt resize edge to stay excluded")
}
// Critical AppKit invariant: every removed NSControl hole must be hidden BEFORE removeFromSuperview()
// so AppKit's visibility-change path marks WindowServer's drag region dirty even when next == [].
guard contentView.removedControlHiddenStates == [true] else {
    fail("expected removed initial hole to be hidden before removal, got \(contentView.removedControlHiddenStates)")
}

// 2. Transition [] -> [partial hole] -> [] (e.g., History opening and closing a menu/popover).
let holeRects: [Double] = [150.0, 0.0, 200.0, bandHeight]
guard holeRects.withUnsafeBufferPointer({ buf in
    ahTitlebarDragSetHoles(winPtr, buf.baseAddress, 1)
}) == 1 else {
    fail("ahTitlebarDragSetHoles(partial) returned 0")
}
guard !ahTitlebarDragOwnsPoint(winPtr, 220.0, topY) else {
    fail("expected ownsPoint == false inside partial hole")
}
guard ahTitlebarDragOwnsPoint(winPtr, 450.0, topY) else {
    fail("expected ownsPoint == true outside partial hole")
}

contentView.removedControlHiddenStates.removeAll()
guard ahTitlebarDragSetHoles(winPtr, nil, 0) == 1 else {
    fail("ahTitlebarDragSetHoles(empty after partial) returned 0")
}
guard ahTitlebarDragOwnsPoint(winPtr, 220.0, topY) else {
    fail("expected ownsPoint == true after removing partial hole")
}
guard contentView.removedControlHiddenStates == [true] else {
    fail("expected removed partial hole to be hidden before removal, got \(contentView.removedControlHiddenStates)")
}

// 3. Display, backing-scale, and fullscreen-exit transitions must request a frontend resync even
// when JS innerWidth/innerHeight does not change, and must force the next applyHoles to re-apply
// even when the point dimensions and hole rects did not change.
for note in [
    NSWindow.didChangeScreenNotification,
    NSWindow.didChangeBackingPropertiesNotification,
    NSWindow.didExitFullScreenNotification,
] {
    guard holeRects.withUnsafeBufferPointer({ buf in
        ahTitlebarDragSetHoles(winPtr, buf.baseAddress, 1)
    }) == 1 else {
        fail("ahTitlebarDragSetHoles(re-seed before \(note.rawValue)) returned 0")
    }
    webView.evaluatedScripts.removeAll()
    contentView.removedControlHiddenStates.removeAll()
    NotificationCenter.default.post(name: note, object: window)
    guard webView.evaluatedScripts.contains(where: { $0.contains("__ahTitlebarDragResync") }) else {
        fail("expected \(note.rawValue) to invoke __ahTitlebarDragResync, got \(webView.evaluatedScripts)")
    }
    // Re-applying identical rects after an environment change must bypass the dedup guard so
    // AppKit refreshes WindowServer's drag region on the new display/scale.
    guard holeRects.withUnsafeBufferPointer({ buf in
        ahTitlebarDragSetHoles(winPtr, buf.baseAddress, 1)
    }) == 1 else {
        fail("ahTitlebarDragSetHoles(resync after \(note.rawValue)) returned 0")
    }
    guard contentView.removedControlHiddenStates == [true] else {
        fail("expected \(note.rawValue) resync to re-apply holes without hitting dedup guard, got \(contentView.removedControlHiddenStates)")
    }
}

window.close()
`);
  const source = fileURLToPath(new URL("../src-tauri/swift/MacTitlebarDrag.swift", import.meta.url));
  const binary = path.join(root, "verify-titlebar-drag");
  const compile = spawnSync("xcrun", ["swiftc", source, main, "-o", binary], { encoding: "utf8", timeout: 60000 });
  assert.equal(compile.status, 0, compile.stderr || compile.error?.message);
  const run = spawnSync(binary, [], { encoding: "utf8", timeout: 30000 });
  assert.equal(run.status, 0, run.stderr || run.stdout || run.error?.message);
});
