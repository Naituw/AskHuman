import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

test("popup quotes override only WebKit quote substitution in the current process", {
  skip: process.platform !== "darwin" && "requires macOS",
}, t => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "askhuman-quotes-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const main = path.join(root, "main.swift");
  fs.writeFileSync(main, String.raw`
import AppKit

let defaults = UserDefaults.standard
let domain = UserDefaults.argumentDomain
let key = "WebAutomaticQuoteSubstitutionEnabled"
let app = ProcessInfo.processInfo.processName
let persistent = defaults.persistentDomain(forName: app) as NSDictionary?
let systemQuotes = NSSpellChecker.isAutomaticQuoteSubstitutionEnabled
for initial in [nil, true, false] as [Bool?] {
    var arguments = defaults.volatileDomain(forName: domain)
    arguments[key] = initial
    arguments["WebAutomaticDashSubstitutionEnabled"] = true
    defaults.setVolatileDomain(arguments, forName: domain)
    precondition(defaults.volatileDomain(forName: domain)[key] as? Bool == initial)

    preservePopupQuotes()
    arguments[key] = false
    precondition(defaults.object(forKey: key) as? Bool == false)
    precondition(defaults.volatileDomain(forName: domain) as NSDictionary == arguments as NSDictionary)
    preservePopupQuotes()
    precondition(defaults.volatileDomain(forName: domain) as NSDictionary == arguments as NSDictionary)
}
precondition(defaults.persistentDomain(forName: app) as NSDictionary? == persistent)
precondition(NSSpellChecker.isAutomaticQuoteSubstitutionEnabled == systemQuotes)
`);
  const source = fileURLToPath(new URL("../src-tauri/swift/PopupQuotes.swift", import.meta.url));
  const binary = path.join(root, "verify");
  for (const [command, args] of [["xcrun", ["swiftc", source, main, "-o", binary]], [binary, []]]) {
    const result = spawnSync(command, args, { encoding: "utf8", timeout: 60000 });
    assert.equal(result.status, 0, result.stderr || result.error?.message);
  }
});
