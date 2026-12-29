import assert from "node:assert/strict";
import { it } from "node:test";
import { browserQaReadTimeout } from "./browser-qa-loopback-proxy.mjs";

it("allows the Control Room CAD operation budget only for CAD catalog reads", () => {
  for (const id of ["current", "session-example"]) {
    const path = "/v2/sessions/" + id + "/meshing/cad-entities.bin?revision=1";
    assert.equal(browserQaReadTimeout("GET", path), 375_000);
    assert.equal(browserQaReadTimeout("PUT", path), 30_000);
    assert.equal(browserQaReadTimeout("GET", "/other?next=" + path), 30_000);
    assert.equal(browserQaReadTimeout("GET", path.replace(".bin", ".bin/other")), 30_000);
  }
  assert.equal(browserQaReadTimeout("GET", "/v2/sessions/current/status"), 30_000);
});
