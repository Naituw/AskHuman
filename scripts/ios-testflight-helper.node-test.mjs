// Offline unit tests for Keychain Developer ID lookup (`signing_identity`) in
// `.agents/skills/ios-testflight/scripts/helper.py`.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import test from "node:test";
import { fileURLToPath } from "node:url";

const scriptsDir = fileURLToPath(
  new URL("../.agents/skills/ios-testflight/scripts/", import.meta.url)
);

test("helper.py signing_identity picks the single valid Developer ID cert for TEAM_ID and fails closed otherwise", () => {
  const probe = String.raw`
import importlib.util, pathlib, subprocess, sys

sys.dont_write_bytecode = True
spec = importlib.util.spec_from_file_location("helper", pathlib.Path(sys.argv[1]) / "helper.py")
helper = importlib.util.module_from_spec(spec)
spec.loader.exec_module(helper)

def stub_output(stdout):
    def fake_run(cmd, **kwargs):
        assert cmd == ["/usr/bin/security", "find-identity", "-v", "-p", "codesigning"]
        return subprocess.CompletedProcess(cmd, 0, stdout=stdout, stderr="")
    helper.subprocess.run = fake_run

good_hash = "A" * 40
stub_output("\n".join([
    f'  1) {"1" * 40} "Developer ID Application: Revoked (DMJXDB9H6Q)" (CSSMERR_TP_CERT_REVOKED)',
    f'  2) {"2" * 40} "Developer ID Application: Example Corp (CORP000001)"',
    f'  3) {"3" * 40} "Apple Development: Maintainer (DMJXDB9H6Q)"',
    f'  4) {good_hash.lower()} "Developer ID Application: Maintainer (DMJXDB9H6Q)"',
    f'  5) {good_hash.lower()} "Developer ID Application: Maintainer (DMJXDB9H6Q)"',
]))
assert helper.signing_identity() == good_hash

# Zero valid matches fails closed.
stub_output(f'  1) {"2" * 40} "Developer ID Application: Example Corp (CORP000001)"\n')
try:
    helper.signing_identity()
except RuntimeError as exc:
    assert "found 0" in str(exc)
else:
    raise AssertionError("expected RuntimeError for 0 matches")

# Multiple distinct valid hashes fail closed.
stub_output("\n".join([
    f'  1) {"A" * 40} "Developer ID Application: Maintainer (DMJXDB9H6Q)"',
    f'  2) {"B" * 40} "Developer ID Application: Maintainer (DMJXDB9H6Q)"',
]))
try:
    helper.signing_identity()
except RuntimeError as exc:
    assert "found 2" in str(exc)
else:
    raise AssertionError("expected RuntimeError for ambiguous matches")

print("ok")
`;
  const run = spawnSync("python3", ["-B", "-c", probe, scriptsDir], { encoding: "utf8" });
  assert.equal(run.status, 0, run.stderr);
  assert.equal(run.stdout.trim(), "ok");
});
