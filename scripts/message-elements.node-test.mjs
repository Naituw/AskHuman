// The register of message elements (docs/message-elements.json) against the repository: every element
// answers the whole checklist, and every file it names is still there.
import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const register = JSON.parse(readFileSync(path.join(root, "docs/message-elements.json"), "utf8"));
const page = readFileSync(path.join(root, "docs/message-elements.md"), "utf8");

const TEXT_FIELDS = ["syntax", "text", "sidecar", "capability", "legacy", "security"];
const LIST_FIELDS = ["specs", "fixtures", "implementations"];
const STATUSES = new Set(["shipped", "planned", "none"]);

test("the register has elements with unique names", () => {
  assert.ok(register.elements.length > 0);
  const names = register.elements.map((element) => element.name);
  assert.equal(new Set(names).size, names.length, `duplicate names in ${names}`);
});

test("every element answers the whole checklist", () => {
  const families = new Set(Object.keys(register.families));
  for (const element of register.elements) {
    const where = `element ${element.name}`;
    assert.match(element.name, /^[a-z][a-z0-9-]*$/, where);
    assert.ok(families.has(element.family), `${where}: unknown family ${element.family}`);
    for (const field of TEXT_FIELDS) {
      assert.equal(typeof element[field], "string", `${where}: ${field}`);
      assert.notEqual(element[field].trim(), "", `${where}: ${field} is empty`);
    }
    for (const surface of register.surfaces) {
      const entry = element[surface];
      assert.ok(entry, `${where}: no ${surface} entry`);
      assert.ok(STATUSES.has(entry.status), `${where}: ${surface} status ${entry.status}`);
      assert.notEqual(String(entry.behavior ?? "").trim(), "", `${where}: ${surface} behavior`);
    }
    for (const field of LIST_FIELDS) {
      assert.ok(Array.isArray(element[field]), `${where}: ${field} is not a list`);
    }
    assert.ok(element.implementations.length > 0, `${where}: names no implementation`);
  }
});

test("every path the register names exists", () => {
  for (const element of register.elements) {
    for (const field of LIST_FIELDS) {
      for (const file of element[field]) {
        assert.ok(existsSync(path.join(root, file)), `${element.name}: ${field} names missing ${file}`);
      }
    }
  }
});

test("the page names every element and family", () => {
  for (const element of register.elements) {
    assert.ok(page.includes(`\`${element.name}\``), `docs/message-elements.md does not name ${element.name}`);
  }
  for (const family of Object.keys(register.families)) {
    assert.ok(
      page.toLowerCase().includes(`| ${family} |`),
      `docs/message-elements.md has no row for the ${family} family`
    );
  }
});
