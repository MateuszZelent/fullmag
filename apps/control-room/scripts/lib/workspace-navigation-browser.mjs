import assert from "node:assert/strict";

/** Observe requests before any fixture handler can mask an unintended command. */
export async function verifyReadOnlyNavigation(page, exercise) {
  const writes = [];
  const observe = (request) => {
    const path = new URL(request.url()).pathname;
    if (!["GET", "HEAD", "OPTIONS"].includes(request.method()) &&
        /\/v2\/sessions\/[^/]+\/(?:simulation|model\/transactions|meshing\/(?:builds|policies))(?:\/|$)/.test(path)) {
      writes.push(`${request.method()} ${path}`);
    }
  };
  page.on("request", observe);
  try {
    const evidence = await exercise();
    assert.deepEqual(writes, [], "Navigation sent a simulation, model or mesh mutation.");
    return { ...evidence, commandWrites: writes.length };
  } finally {
    page.off("request", observe);
  }
}

// A blocked traverse must visit its neighbour and return. Checking the final
// URL alone would also pass when the Back or Forward entry was missing.
async function assertBlockedTraverse(page, method, neighbour, accepted) {
  const hops = [];
  const observe = (frame) => {
    if (frame === page.mainFrame() && frame.url() !== (hops.at(-1) ?? accepted)) {
      hops.push(frame.url());
    }
  };
  page.on("framenavigated", observe);
  try {
    await page[method]({ waitUntil: "commit", timeout: 10_000 });
    await page.waitForURL((url) => url.href === accepted, { waitUntil: "commit", timeout: 10_000 });
    assert.deepEqual(hops, [neighbour, accepted], `${method} failed to restore the pending view.`);
  } finally {
    page.off("framenavigated", observe);
  }
}

export async function verifyPendingMeshHistory(page, inspector, selectInspectorNode, reload) {
  const select = async (target, owner) => {
    await selectInspectorNode(page, inspector, `model:object:film:${target}`, { owner, label: `Film ${target}` });
    await page.waitForURL((url) => url.pathname.endsWith(`/objects/film/${target}`));
    return page.url();
  };
  await select("mesh", "object-mesh-policy");
  const mode = { name: "Refinement & Fields", exact: true };
  await inspector.getByRole("tab", mode).click();
  await page.waitForURL((url) =>
    url.pathname.endsWith("/objects/film/mesh") && url.searchParams.get("tab") === "refinement",
  );
  const selectedMode = inspector.getByRole("tab", { ...mode, selected: true });
  await selectedMode.waitFor({ state: "visible" });
  const link = page.url();
  const response = await reload();
  assert.ok(response?.ok(), "The linked mesh document failed to reload.");
  assert.equal(response.url(), link);
  await page.locator('[data-node-id="model:object:film:mesh"][aria-selected="true"]').waitFor({ state: "visible" });
  await selectedMode.waitFor({ state: "visible" });
  assert.equal(await inspector.getAttribute("data-inspector-owner"), "object-mesh-policy");
  assert.equal(page.url(), link);

  const previous = await select("geometry", "geometry-object");
  const mesh = await select("mesh", "object-mesh-policy");
  const next = await select("visualization", "object-visualization");
  await page.goBack();
  await page.waitForURL((url) => url.href === mesh);
  const policy = inspector.getByRole("radio", { name: "Custom object policy", exact: true });
  await policy.click();
  const apply = inspector.locator('[data-slot="commit-bar-staged-actions"] button').last();
  const revert = inspector.getByRole("button", { name: "Revert", exact: true });
  await apply.click({ trial: true });
  const accepted = page.url();
  const draft = await policy.elementHandle();
  const checkDraft = async () => {
    assert.equal(page.url(), accepted);
    assert.ok(await draft.evaluate((element) => element.isConnected), "Pending mesh control was remounted.");
    assert.equal(await inspector.getAttribute("data-inspector-owner"), "object-mesh-policy");
    assert.ok(await page.locator('[data-node-id="model:object:film:mesh"][aria-selected="true"]').isVisible());
    assert.ok(await policy.isChecked(), "The custom mesh draft was lost.");
    assert.ok(await apply.isEnabled() && await revert.isEnabled(), "A valid draft must enable Apply and Revert.");
  };
  try {
    await checkDraft();
    await assertBlockedTraverse(page, "goBack", previous, accepted);
    await checkDraft();
    await assertBlockedTraverse(page, "goForward", next, accepted);
    await checkDraft();

    const [dialogType] = await Promise.all([
      page.waitForEvent("dialog", { timeout: 10_000 }).then(async (dialog) => {
        await dialog.dismiss();
        return dialog.type();
      }),
      // A dismissed beforeunload has no navigation commit for Playwright to await.
      page.evaluate(() => window.location.reload()),
    ]);
    assert.equal(dialogType, "beforeunload");
    await checkDraft();
    return { reloadedTab: "refinement", blockedBack: true, blockedForward: true, cancelledReload: true };
  } finally {
    await draft.dispose();
  }
}

/** Fail the initial collection read and both GET retries. Only the API is
 * intercepted. Chromium must fetch the linked document from the real server. */
export function createSessionListOutage(page, headers, timeout) {
  const pattern = "**/v2/sessions";
  const statuses = [];
  let injected = 0;
  let reported = 0;
  let failedUrl = null;
  const failInitialList = async (route) => {
    if (route.request().method() !== "GET" || injected >= 3) return route.fallback();
    injected += 1;
    failedUrl = route.request().url();
    await route.fulfill({ status: 502, headers, json: { error: "Temporary session collection outage" } });
  };
  const observeResponse = (response) => {
    if (response.request().method() === "GET" && new URL(response.url()).pathname === "/v2/sessions") {
      statuses.push(response.status());
    }
  };
  return {
    expectedError(message) {
      if (reported >= injected || !/^Failed to load resource: .*\b502\b/.test(message.text()) ||
          message.location().url !== failedUrl) return false;
      reported += 1;
      return true;
    },
    async verifyReload(waitForTarget) {
      const address = page.url();
      const detours = [];
      const observeAddress = (frame) => {
        if (frame === page.mainFrame() && frame.url() !== address) detours.push(frame.url());
      };
      await page.route(pattern, failInitialList);
      page.on("response", observeResponse);
      page.on("framenavigated", observeAddress);
      try {
        const [response] = await Promise.all([
          page.reload({ waitUntil: "domcontentloaded", timeout }),
          page.waitForResponse((response) =>
            response.status() === 502 && new URL(response.url()).pathname === "/v2/sessions", { timeout }),
        ]);
        assert.ok(response?.ok(), "The linked session document failed to reload.");
        assert.equal(response.url(), address);
        // An explicit session link stays in SessionAssembly. The Home banner
        // belongs to visits without a pending session destination.
        const connecting = page.locator('dialog[data-state="session-reconnecting"]');
        await connecting.waitFor({ state: "visible", timeout });
        assert.equal(page.url(), address, "The session URL changed while offline.");
        await waitForTarget();
        await connecting.waitFor({ state: "hidden", timeout });
        assert.deepEqual(statuses.slice(0, 4), [502, 502, 502, 200], "The session collection did not reconnect.");
        assert.deepEqual(detours, [], "The linked workspace URL was overwritten while reconnecting.");
        assert.equal(page.url(), address);
        return statuses;
      } finally {
        page.off("framenavigated", observeAddress);
        page.off("response", observeResponse);
        await page.unroute(pattern, failInitialList);
      }
    },
  };
}
