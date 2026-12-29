import assert from "node:assert/strict";

const SETTINGS = /(?:^|\/)v2\/workspace\/settings\/([^/]+)$/;
const JSON_HEADERS = { "content-type": "application/json", "x-api-contract-version": "1.0.0" };

/** Click the Home telemetry switch using only an in-memory settings API mock. */
export async function runStartTelemetrySmoke(page, { url, timeout = 30_000 } = {}) {
  assert.ok(url, "Pass the isolated release's Home URL.");
  const pin = new URL(url).searchParams.get("fullmag_api_instance");
  let enabled = false;
  const reads = [];
  const writes = [];
  const deniedWrites = [];

  await page.addInitScript(() => {
    window.__FULLMAG_CONFIG__ = { ...(window.__FULLMAG_CONFIG__ ?? {}), disableRealtime: true };
  });
  const mockApi = async (route) => {
    const request = route.request();
    const { pathname } = new URL(request.url());
    const origin = request.headers().origin;
    const cors = {
      ...(origin ? { "access-control-allow-origin": origin, "access-control-allow-credentials": "true" } : {}),
      "access-control-allow-methods": "GET, PUT, OPTIONS",
      "access-control-allow-headers": request.headers()["access-control-request-headers"] ?? "*",
    };
    const reply = (status, body) => route.fulfill({
      status,
      headers: { ...JSON_HEADERS, ...cors, ...(pin ? { "x-fullmag-api-instance": pin } : {}) },
      body: JSON.stringify(body),
    });

    if (request.method() === "OPTIONS") return route.fulfill({ status: 204, headers: cors });
    const match = pathname.match(SETTINGS);
    const key = match ? decodeURIComponent(match[1]) : null;
    if (key && request.method() === "GET") {
      reads.push(key);
      if (key !== "telemetry.enabled" && key !== "update.available") return reply(404, {});
      return reply(200, {
        key,
        value: key === "telemetry.enabled" ? enabled : null,
        is_default: key === "telemetry.enabled" ? !enabled : true,
        writable: key === "telemetry.enabled",
      });
    }
    if (key === "telemetry.enabled" && request.method() === "PUT") {
      let value;
      try { value = request.postDataJSON()?.value; } catch { value = undefined; }
      if (typeof value !== "boolean") {
        deniedWrites.push({ method: request.method(), pathname });
        return reply(400, { error: "Expected a boolean setting value." });
      }
      enabled = value;
      writes.push(value);
      return reply(200, { key, value, is_default: false, writable: true });
    }
    if (request.method() !== "GET") {
      deniedWrites.push({ method: request.method(), pathname });
      return reply(403, { error: "Writes are disabled in this smoke test." });
    }
    if (pathname.endsWith("/v2/sessions")) return reply(200, { schema_version: "2.0.0", sessions: [] });
    return reply(404, {});
  };

  await page.route("**/v2/**", mockApi);
  try {
    await page.goto(url, { waitUntil: "domcontentloaded", timeout });
    const footer = page.locator('footer[aria-label="Status"]');
    const toggle = footer.getByRole("switch", { name: "Telemetry", exact: true });
    await toggle.waitFor({ state: "visible", timeout });

    const waitForPosition = (checked) => page.waitForFunction((expected) => {
      const track = document.querySelector('[role="switch"][aria-label="Telemetry"]');
      const thumb = track?.querySelector('[data-slot="switch-thumb"]');
      if (!track || !thumb || track.getAttribute("aria-checked") !== String(expected)) return false;
      if (track.getAttribute("aria-busy") === "true" || thumb.getAnimations().length) return false;
      const t = track.getBoundingClientRect();
      const c = thumb.getBoundingClientRect();
      const offset = (c.left + c.right - t.left - t.right) / 2;
      return expected ? offset > t.width * 0.1 : offset < -t.width * 0.1;
    }, checked, { timeout });
    const measure = () => toggle.evaluate((track) => {
      const thumb = track.querySelector('[data-slot="switch-thumb"]');
      if (!thumb) throw new Error("Telemetry switch thumb is missing.");
      const box = (el) => {
        const { left, right, top, bottom, width, height } = el.getBoundingClientRect();
        return { left, right, top, bottom, width, height };
      };
      const style = getComputedStyle(track);
      return {
        checked: track.getAttribute("aria-checked"), track: box(track), thumb: box(thumb),
        borderLeft: Number.parseFloat(style.borderLeftWidth) || 0,
        borderRight: Number.parseFloat(style.borderRightWidth) || 0,
      };
    });
    const verify = (g, checked) => {
      const cx = (g.thumb.left + g.thumb.right) / 2;
      const cy = (g.thumb.top + g.thumb.bottom) / 2;
      const tx = (g.track.left + g.track.right) / 2;
      const ty = (g.track.top + g.track.bottom) / 2;
      assert.equal(g.checked, String(checked), "aria-checked reflects the stored choice");
      assert.ok(g.thumb.left >= g.track.left + g.borderLeft - 0.75, "thumb stays inside the track's left edge");
      assert.ok(g.thumb.right <= g.track.right - g.borderRight + 0.75, "thumb stays inside the track's right edge");
      assert.ok(Math.abs(cy - ty) <= 1.5, "thumb is vertically centered in the track");
      assert.ok(checked ? cx > tx + g.track.width * 0.1 : cx < tx - g.track.width * 0.1,
        `thumb is on the ${checked ? "right" : "left"} side of the track`);
      return cx;
    };

    await waitForPosition(false);
    const description = async () => toggle.evaluate((node) =>
      document.getElementById(node.getAttribute("aria-describedby"))?.textContent);
    assert.equal(await description(), "Telemetry off — this build sends no usage data");
    const initial = await measure();
    let previousCenter = verify(initial, false);
    for (const checked of [true, false]) {
      if (checked) await footer.locator("label[for]").filter({ hasText: "Telemetry" }).click();
      else await toggle.press("Space");
      await waitForPosition(checked);
      const label = checked
        ? "Telemetry on — preference saved, no usage data is sent"
        : "Telemetry off — this build sends no usage data";
      assert.equal(await description(), label, "description follows the saved choice");
      const next = await measure();
      assert.ok(Math.abs(next.track.left - initial.track.left) < 1, "the track stays still");
      const center = verify(next, checked);
      assert.ok(checked ? center > previousCenter : center < previousCenter, "click moves the thumb to the other side");
      previousCenter = center;
    }
    assert.deepEqual(writes, [true, false], "only the mock receives the two preference changes");
    assert.deepEqual(deniedWrites, [], "no other API writes are attempted");
    assert.ok(reads.includes("telemetry.enabled") && reads.includes("update.available"), "both settings use the mock");
    return { writes, reads, deniedWrites };
  } finally {
    await page.unroute("**/v2/**", mockApi);
  }
}
