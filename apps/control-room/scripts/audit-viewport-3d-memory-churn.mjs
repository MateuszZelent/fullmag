import { isMicroLabDeviceRead, NO_MICROLAB_ACCOUNT } from "./lib/microlab-device-fixture.mjs";
import { mkdir, readFile, writeFile } from "node:fs/promises";
import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { checkFooterReadability } from "./lib/viewport-layout-browser-qa.mjs";
import { createServer } from "node:net";
import path from "node:path";

import {
  assertNoSettledR3FFrames,
  assertQuantitySwitchPerformanceDelta,
  assertViewportPerformanceTrace,
  captureViewportPerformanceSnapshot,
  installViewportPerformanceProbe,
} from "./lib/viewport-performance-proof.mjs";
import { openAppMenu } from "./lib/app-menu-browser.mjs";

const configuredUrl = process.env.CONTROL_ROOM_URL ?? null;
const requestedAuditPort = Number(process.env.CONTROL_ROOM_AUDIT_PORT ?? 0);
const auditArtifactsDirectory = path.resolve(
  process.env.CONTROL_ROOM_AUDIT_ARTIFACTS_DIR ??
    ".artifacts/viewport-3d-browser-audit",
);
const apiBase =
  process.env.CONTROL_ROOM_API_BASE_URL ??
  process.env.NEXT_PUBLIC_CONTROL_ROOM_API_BASE_URL ??
  process.env.NEXT_PUBLIC_RUNTIME_HTTP_BASE ??
  process.env.NEXT_PUBLIC_API_URL ??
  "http://localhost:8081";

// The gate measures ownership/lifecycle across many real WebGL uploads, not
// throughput at production field sizes. Keep the fixture dense enough to
// exercise every pass while bounded enough for 120 rendered transitions in CI.
const FIELD_GRID = [24, 16, 2];
const FDM_DOMAIN_ORIGIN = [-6e-7, -4e-7, -1e-7];
const FDM_DOMAIN_SPACING = [1.25e-8, 1.25e-8, 5e-8];
const FDM_DOMAIN_BOUNDS_MIN = Object.freeze([...FDM_DOMAIN_ORIGIN]);
const FDM_DOMAIN_BOUNDS_MAX = Object.freeze(
  FIELD_GRID.map(
    (count, axis) =>
      FDM_DOMAIN_ORIGIN[axis] + count * FDM_DOMAIN_SPACING[axis],
  ),
);
const FDM_GRID_FINGERPRINT = "0".repeat(64);
const FDM_MEMBERSHIP_ENDPOINT =
  "/v2/sessions/current/data/fdm-region-membership";
const FDM_MEMBERSHIP_BINARY_PATH = "mesh/fdm_region_membership.v2.bin";
const FDM_FMRM_HEADER_BYTES = 64;
const FDM_FMRM_WORD_BYTES = 4;
const FDM_MEMORY_OBJECT_ID = "fdm-core";
const FDM_MEMORY_REGION_ID = "fdm-core:core";
const FDM_FMRM_INACTIVE_REGION_ID = 0xffff_ffff;
const FDM_MEMORY_SUPPORT_RANGE = Object.freeze({
  xStart: 4,
  xEnd: 20,
  yStart: 3,
  yEnd: 13,
  zStart: 0,
  zEnd: 2,
});
const FDM_PARTIAL_LAYER_ID = "layer:partial";
const FDM_DENSE_LAYER_ID = "layer:dense";
const FDM_MULTILAYER_LAYOUT_REVISION = 7;
const FDM_MULTILAYER_GRID_FINGERPRINT = "a1".repeat(32);
const FDM_MULTILAYER_AIRBOX_GRID_FINGERPRINT = "b2".repeat(32);
const FDM_MULTILAYER_AIRBOX_SHAPE = [12, 8, 2];
const FDM_MULTILAYER_AIRBOX_ORIGIN = [-7.5e-7, -5e-7, -1e-7];
const FDM_MULTILAYER_AIRBOX_CELL_SIZE = [2.5e-8, 2.5e-8, 5e-8];
const FDM_MULTILAYER_AIRBOX_CELL_COUNT = FDM_MULTILAYER_AIRBOX_SHAPE.reduce(
  (product, count) => product * count,
  1,
);
const COLD_VECTOR_PROOF_SESSION_KEY = "__fullmag_viewport_cold_vector_proof__";
const FDM_PARTIAL_INACTIVE_CELL_INDICES = [0, 23, 384, 767];
const FDM_PARTIAL_ACTIVE_MASK = createPartialActiveMask();
const FDM_PARTIAL_PACKED_MASK = packActiveMask(FDM_PARTIAL_ACTIVE_MASK);
const FDM_PARTIAL_MASK_HASH = createHash("sha256")
  .update(FDM_PARTIAL_PACKED_MASK)
  .digest("hex");
const QUANTITY_SEQUENCE = Array.from(
  { length: 120 },
  (_, index) => ["m", "H_eff", "H_demag", "H_ex"][index % 4],
);
const WARM_QUANTITIES = ["m", "H_eff", "H_demag", "H_ex"];
const MAX_HEAP_GROWTH_BYTES = 25 * 1024 * 1024;
const QUANTITY_SWITCH_TIMEOUT_MS = 20_000;
const CAPTURE_SETTLE_TIMEOUT_MS = 5_000;
const UNMOUNT_SETTLE_TIMEOUT_MS = 10_000;
const UNMOUNT_RESOURCE_STABLE_SAMPLES = 3;
const VIEWPORT_2D_MOUNT_TIMEOUT_MS = 10_000;
// Warm every pass combination exercised by QUANTITY_SEQUENCE once per field
// quantity. The stress loop has three independent binary layer predicates, so
// these indices are one representative for each of its 2^3 combinations.
const WARMUP_STYLE_INDICES = [20, 4, 5, 1, 0, 12, 15, 3];
const WARMUP_STYLES = Object.freeze(
  WARMUP_STYLE_INDICES.map((index) => ({
    colorMode: index % 2 === 0 ? "magnitude" : "orientation",
    fieldComponent: index % 2 === 0 ? "x" : "magnitude",
    id: `stress-style-${index}`,
    pointsVisible: index % 3 === 0,
    vectorsVisible: index % 4 !== 0,
    wireframeVisible: index % 5 !== 0,
  })),
);
// The three explicit shader checks run after stress index 119, whose layer
// mask is points=false, vectors=true, wireframe=true.
const WARMUP_SHADER_STYLES = Object.freeze([
  {
    colorMode: "magnitude",
    fieldComponent: "magnitude",
    id: "shader-scalar",
    pointsVisible: false,
    vectorsVisible: true,
    wireframeVisible: true,
  },
  {
    colorMode: "orientation",
    fieldComponent: "magnitude",
    id: "shader-orientation",
    pointsVisible: false,
    vectorsVisible: true,
    wireframeVisible: true,
  },
  {
    colorMode: "magnitude",
    fieldComponent: "x",
    id: "shader-component",
    pointsVisible: false,
    vectorsVisible: true,
    wireframeVisible: true,
  },
]);
const injectDroppedPublication =
  process.env.CONTROL_ROOM_AUDIT_INJECT_DROPPED_PUBLICATION === "1";
const injectBlankScene = process.env.CONTROL_ROOM_AUDIT_INJECT_BLANK_SCENE === "1";
const injectListenerLeak = process.env.CONTROL_ROOM_AUDIT_INJECT_LISTENER_LEAK === "1";
const injectIdleLoop = process.env.CONTROL_ROOM_AUDIT_INJECT_IDLE_LOOP === "1";
const injectWorkerLeak = process.env.CONTROL_ROOM_AUDIT_INJECT_WORKER_LEAK === "1";
const injectGpuBufferLeak =
  process.env.CONTROL_ROOM_AUDIT_INJECT_GPU_BUFFER_LEAK === "1";

async function loadPlaywright() {
  try {
    return await import("playwright");
  } catch {
    try {
      return await import("@playwright/test");
    } catch {
      return null;
    }
  }
}

const playwright = await loadPlaywright();
if (!playwright?.chromium) {
  console.error(
    "Viewport 3D memory-churn audit requires Playwright or @playwright/test.",
  );
  process.exit(2);
}

const managedRuntime = configuredUrl ? null : await startAuditRuntime();
const url = configuredUrl ?? managedRuntime.url;
const browser = await playwright.chromium.launch({
  args: ["--js-flags=--expose-gc"],
});
const page = await browser.newPage({
  viewport: { height: 900, width: 1440 },
});
const cdp = await page.context().newCDPSession(page);
await cdp.send("Performance.enable");
await cdp.send("HeapProfiler.enable").catch(() => undefined);

const errors = [];
const fixtureRequests = [];
const fieldRequests = [];
const topologyRequests = [];
const auditedRequests = [];
const fixture = createFdmFixture();
let auditActive = false;
const gpuCheckpoints = [];
let coldBaseline = null;
let coldWarmup = null;
let firstUnmount = null;
let first2DLayout = null;
let final2DLayout = null;
let steadyWarmup = null;

await installFdmFixtureApi(page, fixture, fixtureRequests);
await installBrowserAuditInstrumentation(page);
await installViewportPerformanceProbe(page);
await page.addInitScript(({ baseUrl }) => {
  window.__FULLMAG_CONFIG__ = {
    ...(window.__FULLMAG_CONFIG__ ?? {}),
    allowMissingSessionSmoke: true,
    controlRoomApiBase: baseUrl,
    disableRealtime: true,
  };
}, { baseUrl: apiBase });

const FDM_FIXTURE_SESSION_ID = "fdm-memory-churn-fixture";

function normalizeFdmFixtureSessionPath(pathname) {
  return pathname.replace(
    /^\/v2\/sessions\/fdm-memory-churn-fixture(?=\/|$)/,
    "/v2/sessions/current",
  );
}

page.on("console", (message) => {
  if (message.type() !== "error") return;
  const text = message.text();
  if (
    /\/v2\/sessions\/(?:current|fdm-memory-churn-fixture)\/events\/ws/.test(text) &&
    text.includes("ERR_CONNECTION_REFUSED")
  ) {
    return;
  }
  errors.push(text);
});
page.on("pageerror", (error) => {
  errors.push(error.message);
});
page.on("response", (response) => {
  const status = response.status();
  if (status >= 400) errors.push(`${status} ${response.url()}`);
});
page.on("request", (request) => {
  if (!auditActive) return;
  const requestUrl = request.url();
  let normalizedPath = requestUrl;
  try {
    normalizedPath = normalizeFdmFixtureSessionPath(new URL(requestUrl).pathname);
  } catch {
    normalizedPath = requestUrl;
  }
  auditedRequests.push(`${request.method()} ${requestUrl}`);
  if (normalizedPath.startsWith("/v2/sessions/current/data/fields/")) {
    fieldRequests.push(`${request.method()} ${requestUrl}`);
  }
  if (
    normalizedPath === "/v2/sessions/current/data/domain/topology" ||
    normalizedPath === "/v2/sessions/current/meshing/meshes/shared-domain/topology"
  ) {
    topologyRequests.push(`${request.method()} ${requestUrl}`);
  }
});

try {
  await mkdir(auditArtifactsDirectory, { recursive: true });
  const rawPerformanceTrace = [];
  auditLog("goto", url);
  await page.goto(url, { waitUntil: "domcontentloaded" });
  const viewport = page.locator(".fm-viewport-3d");
  const canvas = page.locator(".fm-viewport-3d canvas");
  auditLog("waiting for viewport canvas");
  await canvas.waitFor({ state: "visible", timeout: 15_000 });
  await waitForCanvasReady(canvas);
  auditLog("waiting for render diagnostics");
  await waitForDiagnostics(viewport);

  auditLog("warming cold allocation paths");
  coldWarmup = await warmViewportForChurn(
    page,
    fixture,
    fixtureRequests,
    viewport,
  );

  auditLog("reading cold allocation baseline diagnostics");
  coldBaseline = {
    diagnostics: await readDiagnostics(viewport),
    gpu: await readBrowserAuditCounters(page),
    runtime: await readViewportAuditRuntime(page),
    heapBytes: await readJsHeapBytes(cdp),
  };
  gpuCheckpoints.push(makeGpuCheckpoint("cold-baseline", coldBaseline.gpu));
  rawPerformanceTrace.push(
    await captureViewportPerformanceSnapshot(page, "cold-baseline"),
  );

  await openFieldMapViewport(page);
  await page.locator(".fm-viewport-3d canvas").waitFor({ state: "detached", timeout: 10_000 });
  first2DLayout = await waitForComparable2DViewport(
    page,
    "cold 2D viewport mount",
    { expectedCompanionModuleId: null },
  );
  firstUnmount = await waitForViewportUnmountSettled(
    page,
    "cold viewport unmount",
  );
  gpuCheckpoints.push(makeGpuCheckpoint("after-first-unmount", firstUnmount.gpu));
  const unmountedBaselineRuntime = firstUnmount.runtime;
  await openThreeDimensionalViewport(page);
  await canvas.waitFor({ state: "visible", timeout: 10_000 });
  await page.keyboard.press("Escape");
  await waitForDiagnostics(viewport);
  auditLog("warming steady-state remount paths");
  steadyWarmup = await warmViewportForChurn(
    page,
    fixture,
    fixtureRequests,
    viewport,
  );
  // The full warmup ends at H_ex/stress-style-3. Normalize the lifecycle
  // checkpoint to the same m/component-x/layer footprint reached by the final
  // shader pass before taking the live-buffer baseline.
  const lifecycleBaselineStyle =
    WARMUP_SHADER_STYLES[WARMUP_SHADER_STYLES.length - 1];
  advanceVisualizationState(fixture, "m", lifecycleBaselineStyle);
  const lifecycleBaselineGpuBefore = await readBrowserAuditCounters(page);
  await publishVisualizationStateAndWait(
    page,
    fixture,
    viewport,
    "m",
    lifecycleBaselineGpuBefore,
  );
  auditLog("reading steady-state baseline diagnostics");
  // Keep coldBaseline and firstUnmount as independent remount evidence. The
  // lifecycle threshold below uses only this post-remount steady baseline.
  const baseline = {
    diagnostics: await readDiagnostics(viewport),
    gpu: await readBrowserAuditCounters(page),
    runtime: await readViewportAuditRuntime(page),
    heapBytes: await readJsHeapBytes(cdp),
  };
  const baselineLifecycleState = lifecycleVisualizationState(
    fixture.visualizationState,
  );
  gpuCheckpoints.push(makeGpuCheckpoint("steady-baseline", baseline.gpu));
  rawPerformanceTrace.push(
    await captureViewportPerformanceSnapshot(page, "steady-baseline"),
  );
  if (injectListenerLeak) {
    await page.evaluate(() => window.__FULLMAG_CONTROL_ROOM_AUDIT__?.injectViewportAuditListenerLeak());
  }
  if (injectWorkerLeak) {
    await page.evaluate(() => window.__FULLMAG_CONTROL_ROOM_AUDIT__?.injectViewportAuditWorkerLeak());
  }

  auditActive = true;
  const quantitySwitchFieldGetsBefore = fieldRequests.length;
  const quantitySwitchPerformanceBefore = await captureViewportPerformanceSnapshot(
    page,
    "quantity-switch-before",
  );
  rawPerformanceTrace.push(quantitySwitchPerformanceBefore);
  for (const [index, quantity] of QUANTITY_SEQUENCE.entries()) {
    if (index % 12 === 0) {
      auditLog("switching cached quantity batch", `${index + 1}-${index + 12}`);
    }
    advanceVisualizationState(fixture, quantity, {
      colorMode: index % 2 === 0 ? "magnitude" : "orientation",
      fieldComponent: index % 2 === 0 ? "x" : "magnitude",
      pointsVisible: index % 3 === 0,
      vectorsVisible: index % 4 !== 0,
      wireframeVisible: index % 5 !== 0,
    });
    const beforePublicationGpu = await readBrowserAuditCounters(page);
    const ackStart = fixture.visualizationAcks.length;
    await page.evaluate(async ({ state, drop }) => {
      const hook = window.__FULLMAG_CONTROL_ROOM_AUDIT__;
      if (!hook) throw new Error("Fullmag browser audit hook is not installed.");
      if (!drop) hook.publishVisualizationState(state);
    }, { drop: injectDroppedPublication && index === 0, state: fixture.visualizationState });
    await assertPublicationRendered(
      page,
      viewport,
      quantity,
      fixture.visualizationState.revision,
      beforePublicationGpu,
    );
    await waitForCaptureSettled(
      page,
      fixture,
      viewport,
      quantity,
      fixture.visualizationState.revision,
      beforePublicationGpu,
      { ackStart, ...getVisualizationAckIdentity(fixture) },
    );
  }
  const quantitySwitchPerformanceAfter = await captureViewportPerformanceSnapshot(
    page,
    "quantity-switch-after",
  );
  rawPerformanceTrace.push(quantitySwitchPerformanceAfter);
  const quantitySwitchPerformanceDelta = assertQuantitySwitchPerformanceDelta({
    after: quantitySwitchPerformanceAfter,
    before: quantitySwitchPerformanceBefore,
    fieldGetsAfter: fieldRequests.length,
    fieldGetsBefore: quantitySwitchFieldGetsBefore,
    maxFieldDecodes: 0,
    maxFieldGets: 0,
    maxFieldSwaps: 0,
    plan: "warmed-cache",
  });

  auditLog("reading final diagnostics");
  const after = {
    diagnostics: await readDiagnostics(viewport),
    heapBytes: await readJsHeapBytes(cdp),
  };

  const heapGrowth = after.heapBytes - baseline.heapBytes;
  const allowedHeapGrowth = Math.max(
    MAX_HEAP_GROWTH_BYTES,
    Math.floor(baseline.heapBytes * 0.35),
  );
  const cacheGrowth =
    after.diagnostics.cacheBytes - baseline.diagnostics.cacheBytes;
  const geometryGrowth = after.diagnostics.geo - baseline.diagnostics.geo;

  if (heapGrowth > allowedHeapGrowth) {
    throw new Error(
      `Viewport quantity churn grew JS heap by ${formatBytes(heapGrowth)}; allowed ${formatBytes(allowedHeapGrowth)}. baseline=${formatBytes(baseline.heapBytes)} after=${formatBytes(after.heapBytes)}.`,
    );
  }
  if (cacheGrowth > 6 * 1024 * 1024) {
    throw new Error(
      `Viewport quantity churn grew decoded cache by ${formatBytes(cacheGrowth)}; baseline=${formatBytes(baseline.diagnostics.cacheBytes)} after=${formatBytes(after.diagnostics.cacheBytes)}.`,
    );
  }
  if (geometryGrowth > 16) {
    throw new Error(
      `Viewport quantity churn leaked geometry resources: baseline=${baseline.diagnostics.geo}, after=${after.diagnostics.geo}.`,
    );
  }
  if (topologyRequests.length > 0) {
    throw new Error(
      `Quantity switching refetched topology resources:\n${topologyRequests.join("\n")}`,
    );
  }
  if (fieldRequests.length > 0) {
    throw new Error(
      `Cached quantity switching refetched field resources:\n${fieldRequests.join("\n")}`,
    );
  }
  if (errors.length > 0) {
    throw new Error(`Browser console/network errors:\n${errors.join("\n")}`);
  }

  if (injectIdleLoop) {
    await injectViewportIdleLoop(page);
  }
  const idleRequestStart = auditedRequests.length;
  const idlePerformanceBefore = await captureViewportPerformanceSnapshot(page, "idle-before");
  const idle = await verifyViewportIdle(page, 5_000);
  const idlePerformanceAfter = await captureViewportPerformanceSnapshot(page, "idle-after");
  assertNoSettledR3FFrames(idlePerformanceBefore, idlePerformanceAfter, idle.observeMs);
  rawPerformanceTrace.push(idlePerformanceBefore, idlePerformanceAfter);
  const idleRequests = auditedRequests.slice(idleRequestStart);
  if (idleRequests.length > 0) {
    throw new Error(
      `Viewport issued resource requests during the ${idle.observeMs}ms idle window:\n${idleRequests.join("\n")}`,
    );
  }
  auditActive = false;
  const fidelity = await assertCanvasHasFidelity(page);
  if (injectBlankScene) {
    await clearViewportCanvas(page);
    await assertCanvasHasFidelity(page);
  }
  const shaderRun = await collectStableShaderSignatures(page, fixture, viewport);
  const shaderSignatures = shaderRun.signatures;
  await waitForFinalCaptureSettled(
    page,
    fixture,
    viewport,
    "m",
    shaderRun.lastRevision,
  );
  const afterStressLifecycleState = lifecycleVisualizationState(
    fixture.visualizationState,
  );
  if (
    JSON.stringify(afterStressLifecycleState) !==
    JSON.stringify(baselineLifecycleState)
  ) {
    throw new Error(
      `GPU lifecycle checkpoints used different visualization footprints: baseline=${JSON.stringify(baselineLifecycleState)}, afterStress=${JSON.stringify(afterStressLifecycleState)}.`,
    );
  }
  await page.screenshot({ path: path.join(auditArtifactsDirectory, "settled-3d.png") });
  if (injectGpuBufferLeak) {
    await injectViewportGpuBufferLeak(page);
  }
  const gpuAfterStress = await readBrowserAuditCounters(page);
  gpuCheckpoints.push(makeGpuCheckpoint("after-stress", gpuAfterStress));
  const baselineLiveBuffers =
    baseline.gpu.buffersCreated - baseline.gpu.buffersDeleted;
  const stressLiveBuffers =
    gpuAfterStress.buffersCreated - gpuAfterStress.buffersDeleted;
  const createdDuringStress =
    gpuAfterStress.buffersCreated - baseline.gpu.buffersCreated;
  if (createdDuringStress < QUANTITY_SEQUENCE.length) {
    throw new Error(
      `GPU lifecycle gate did not observe every rendered transition: created ${createdDuringStress} buffers for ${QUANTITY_SEQUENCE.length} switches.`,
    );
  }
  if (stressLiveBuffers > baselineLiveBuffers + 16) {
    throw new Error(
      `Live WebGL buffers did not return to a post-warmup plateau: baseline=${baselineLiveBuffers}, after=${stressLiveBuffers}.`,
    );
  }
  await assertModelExportDownloads(page, viewport, canvas);
  await openFieldMapViewport(page);
  await page.locator(".fm-viewport-3d canvas").waitFor({ state: "detached", timeout: 10_000 });
  final2DLayout = await waitForComparable2DViewport(
    page,
    "final 2D viewport mount",
    { expectedCompanionModuleId: null },
  );
  assertComparable2DViewportLayout(first2DLayout, final2DLayout);
  const finalUnmount = await waitForViewportUnmountSettled(
    page,
    "final viewport unmount",
    unmountedBaselineRuntime,
  );
  const afterUnmount = finalUnmount.gpu;
  const afterUnmountRuntime = finalUnmount.runtime;
  gpuCheckpoints.push(makeGpuCheckpoint("after-final-unmount", afterUnmount));
  rawPerformanceTrace.push(await captureViewportPerformanceSnapshot(page, "after-unmount"));
  assertViewportPerformanceTrace(rawPerformanceTrace);
  if (afterUnmount.buffersDeleted < gpuAfterStress.buffersDeleted) {
    throw new Error("WebGL buffer delete counter regressed after viewport unmount.");
  }
  const unmountedLiveBuffers =
    afterUnmount.buffersCreated - afterUnmount.buffersDeleted;
  if (unmountedLiveBuffers > 4) {
    throw new Error(
      `Viewport unmount retained ${unmountedLiveBuffers} WebGL buffers; allowed 4 instrumentation/runtime buffers.`,
    );
  }
  assertViewportRuntimeReleased(afterUnmountRuntime, unmountedBaselineRuntime);
  await page.screenshot({ path: path.join(auditArtifactsDirectory, "after-unmount.png") });
  const partialMultilayer = await assertPartialMultilayerNativeMaskRendered(
    page,
    fixture,
    fixtureRequests,
  );
  const coldNativeVectors = await assertColdFdmMultilayerVectorOnlyRendered(
    page,
    fixture,
    auditArtifactsDirectory,
    "native",
  );
  const coldAirboxVectors = await assertColdFdmMultilayerVectorOnlyRendered(
    page,
    fixture,
    auditArtifactsDirectory,
    "airbox",
  );
  if (errors.length > 0) {
    throw new Error(`Browser console/network errors:\n${errors.join("\n")}`);
  }
  // Footer UI has its own bounded checks; it does not depend on a solver run
  // or field materialization in a separate interactive development session.
  const footerReadability = await checkFooterReadability(page, {
    assertCanvas: () => assertCanvasHasFidelity(page),
    timeout: 30_000,
  });
  for (const capture of footerReadability.captures) {
    await writeFile(path.join(auditArtifactsDirectory, `footer-${capture.theme}${capture.variant === "overview" ? "-overview" : ""}.png`), Buffer.from(capture.png_base64, "base64"));
  }
  if (errors.length > 0) throw new Error(`Footer browser errors: ${errors.join("\n")}`);
  await writeAuditArtifact({
    footerReadability,
    after,
    afterUnmount,
    afterUnmountRuntime,
    afterStressLifecycleState,
    baseline,
    baselineLifecycleState,
    coldBaseline,
    coldWarmup,
    firstUnmount,
    first2DLayout,
    final2DLayout,
    gpuCheckpoints,
    unmountedBaselineRuntime,
    steadyWarmup,
    visualizationAckIdentity: fixture.visualizationIdentity,
    shaderSignatures,
    fixtureRequests,
    visualizationAckSummary: summarizeVisualizationAcks(fixture.visualizationAcks),
    gpuAfterStress,
    idle,
    idleRequests,
    partialMultilayer,
    coldNativeVectors,
    coldAirboxVectors,
    quantitySwitchPerformanceDelta,
    rawPerformanceTrace,
    fidelity,
    topologyRequests,
    url,
  });

  console.log(
    "Viewport 3D memory-churn audit passed:",
    `switches=${QUANTITY_SEQUENCE.length}`,
    `heap=${formatBytes(baseline.heapBytes)}->${formatBytes(after.heapBytes)}`,
    `cache=${formatBytes(baseline.diagnostics.cacheBytes)}->${formatBytes(after.diagnostics.cacheBytes)}`,
    `geo=${baseline.diagnostics.geo}->${after.diagnostics.geo}`,
    `frames=${baseline.diagnostics.frames}->${after.diagnostics.frames}`,
    `fieldRequests=${fieldRequests.length}`,
    `fixtureRequests=${fixtureRequests.length}`,
    `gpuBuffers=${gpuAfterStress.buffersCreated}/${gpuAfterStress.buffersDeleted}`,
    `gpuUploaded=${formatBytes(gpuAfterStress.bufferBytesUploaded)}`,
  );
} catch (error) {
  if (error.footerReadability) {
    await mkdir(auditArtifactsDirectory, { recursive: true });
    await writeFile(path.join(auditArtifactsDirectory, "footer-partial.json"), `${JSON.stringify(error.footerReadability, null, 2)}\n`);
    for (const capture of error.footerReadability.captures) {
      await writeFile(path.join(auditArtifactsDirectory, `footer-${capture.theme}${capture.variant === "overview" ? "-overview" : ""}.png`), Buffer.from(capture.png_base64, "base64"));
    }
  }
  await reportAuditFailure(page, fixture, {
    errors,
    fieldRequests,
    fixtureRequests,
    topologyRequests,
    gpuCheckpoints,
    coldBaseline,
    coldWarmup,
    steadyWarmup,
    first2DLayout,
    final2DLayout,
  });
  throw error;
} finally {
  auditActive = false;
  await browser.close();
  await managedRuntime?.stop();
}

async function assertModelExportDownloads(page, viewport, canvas) {
  await setAuditStep(page, "export:model-downloads");
  const dialog = page.getByRole("dialog", { name: "Export 3D model" });
  const download = async (extension) => {
    const [file] = await Promise.all([
      page.waitForEvent("download", { timeout: 15_000 }),
      dialog.getByRole("button", { name: "Download", exact: true }).click(),
    ]);
    if (!file.suggestedFilename().endsWith(extension)) {
      throw new Error(`Unexpected model export file: ${file.suggestedFilename()}`);
    }
    const data = await readFile(await file.path());
    await file.delete();
    await dialog.waitFor({ state: "hidden" });
    return data;
  };

  // The preceding diagnostic reads open two nested, portalled popovers.
  for (const name of ["Render diagnostics", "View layers"]) {
    const popover = page.getByRole("dialog", { name, exact: true });
    if (await popover.isVisible()) {
      await page.keyboard.press("Escape");
      await popover.waitFor({ state: "hidden", timeout: 5_000 });
    }
  }
  await viewport.getByRole("button", { name: "Export", exact: true }).click();
  await page.getByRole("menuitem", { name: "Export 3D model", exact: true }).click();
  await dialog.getByRole("checkbox", { name: "Include vector arrows" }).uncheck();
  const glb = await download(".glb");
  if (glb.length < 20 || glb.readUInt32LE(0) !== 0x46546c67 || glb.readUInt32LE(4) !== 2) {
    throw new Error("The toolbar did not download a valid GLB 2 model.");
  }

  await canvas.click({ button: "right" });
  await page.getByRole("menuitem", { name: "Export 3D model…" }).click();
  await dialog.getByLabel("Format").selectOption("vtu");
  await dialog.getByRole("checkbox", { name: "Include vector field data" }).check();
  await dialog.getByRole("checkbox", { name: "Include Airbox" }).check();
  const vtu = (await download(".vtu")).toString("utf8");
  if (!vtu.includes('type="UnstructuredGrid"') || !vtu.includes('Name="m"')) {
    throw new Error("The canvas menu did not download VTK geometry with the current field.");
  }

  await openAppMenu(page, "File");
  await page.getByRole("menuitem", { name: "Export", exact: true }).hover();
  await page.getByRole("menuitem", { name: "3D model…", exact: true }).click();
  await dialog.getByRole("button", { name: "Close", exact: true }).click();
  await waitForCanvasReady(canvas);
  auditLog("verified GLB and VTU downloads and the File export entry");
}

async function assertCanvasHasFidelity(page) {
  const canvas = page.locator(".fm-viewport-3d canvas");
  const drawingBuffer = await canvas.evaluate((element) => {
    const context = element.getContext("webgl2") ?? element.getContext("webgl");
    return {
      contextLost: context?.isContextLost() ?? true,
      width: context?.drawingBufferWidth ?? 0,
      height: context?.drawingBufferHeight ?? 0,
    };
  });
  if (drawingBuffer.contextLost || drawingBuffer.width <= 0 || drawingBuffer.height <= 0) {
    throw new Error("Viewport fidelity gate requires a live WebGL context and nonzero drawing buffer.");
  }
  const box = await canvas.boundingBox();
  if (!box || box.width <= 0 || box.height <= 0) {
    throw new Error("Viewport fidelity gate could not measure the WebGL canvas.");
  }
  await canvas.evaluate(() => {
    const style = document.createElement("style");
    style.dataset.viewportAuditIsolation = "true";
    style.textContent = `
      /* Render diagnostics is portalled outside the viewport root. Its changing
         timings must not contaminate the drawing-buffer fidelity measurement. */
      .fm-viewport-3d__render-details,
      .fm-viewport-3d *:not(canvas) { visibility: hidden !important; }
      .fm-viewport-3d canvas { visibility: visible !important; }
    `;
    document.head.append(style);
  });
  await page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => resolve(undefined))));
  let screenshot;
  try {
    screenshot = await page.screenshot({ clip: box });
  } finally {
    await canvas.evaluate(() => {
      document.querySelector('[data-viewport-audit-isolation="true"]')?.remove();
    });
  }
  const sample = await page.evaluate(async (encodedPng) => {
    // Decode locally: the application CSP intentionally disallows data: fetches.
    const bytes = Uint8Array.from(atob(encodedPng), (character) => character.charCodeAt(0));
    const bitmap = await createImageBitmap(new Blob([bytes], { type: "image/png" }));
    const target = new OffscreenCanvas(bitmap.width, bitmap.height);
    const context = target.getContext("2d");
    if (!context) return null;
    context.drawImage(bitmap, 0, 0);
    const pixels = context.getImageData(0, 0, bitmap.width, bitmap.height).data;
    let varied = 0;
    let signature = 2166136261;
    const stride = Math.max(1, Math.floor(Math.min(bitmap.width, bitmap.height) / 64));
    const reference = [pixels[0], pixels[1], pixels[2]];
    for (let y = 0; y < bitmap.height; y += stride) {
      for (let x = 0; x < bitmap.width; x += stride) {
        const offset = (y * bitmap.width + x) * 4;
        signature ^= pixels[offset] ^ pixels[offset + 1] ^ pixels[offset + 2] ^ pixels[offset + 3];
        signature = Math.imul(signature, 16777619);
        if (
          Math.abs(pixels[offset] - reference[0]) > 8 ||
          Math.abs(pixels[offset + 1] - reference[1]) > 8 ||
          Math.abs(pixels[offset + 2] - reference[2]) > 8
        ) varied += 1;
      }
    }
    return { height: bitmap.height, signature: String(signature >>> 0), varied, width: bitmap.width };
  }, screenshot.toString("base64"));
  if (!sample || sample.varied === 0) {
    throw new Error("Viewport fidelity gate detected a blank or uniform WebGL drawing buffer.");
  }
  return sample;
}

async function assertPublicationRendered(page, viewport, quantityId, revision, beforeGpu) {
  await waitForCondition(
    async () => {
      const diagnostics = await readDiagnostics(viewport);
      const runtime = await readViewportAuditRuntime(page);
      const gpu = await readBrowserAuditCounters(page);
      return (
        diagnostics.raw.includes(`q:${quantityId}`) &&
        String(runtime.visualizationRevision) === String(revision) &&
        (gpu.frames > beforeGpu.frames || gpu.drawCalls > beforeGpu.drawCalls)
      );
    },
    2_000,
    `Audit publication r${revision} (${quantityId}) was not observed by the mounted viewport.`,
  );
}

async function waitForCaptureSettled(
  page,
  fixture,
  viewport,
  quantityId,
  revision,
  beforeGpu,
  { ackStart, clientId, viewportId } = {},
) {
  const knownIdentity = getVisualizationAckIdentity(fixture);
  const expectedClientId = clientId ?? knownIdentity.clientId;
  const expectedViewportId = viewportId ?? knownIdentity.viewportId;
  await waitForCondition(
    async () => {
      const matchingAck = [...fixture.visualizationAcks]
        .slice(ackStart ?? 0)
        .reverse()
        .find(
          (ack) =>
            Number(ack?.revision) === Number(revision) &&
            typeof ack?.client_id === "string" &&
            typeof ack?.viewport_id === "string" &&
            (expectedClientId === undefined ||
              ack.client_id === expectedClientId) &&
            (expectedViewportId === undefined ||
              ack.viewport_id === expectedViewportId),
        );
      if (matchingAck) {
        pinVisualizationAckIdentity(fixture, matchingAck);
      }
      if (matchingAck?.status === "failed") {
        throw new Error(
          "Viewport render adoption failed for revision " +
            revision +
            ": " +
            JSON.stringify(matchingAck) +
            ".",
        );
      }
      const diagnostics = await readDiagnostics(viewport);
      const runtime = await readViewportAuditRuntime(page);
      const gpu = await readBrowserAuditCounters(page);
      return (
        matchingAck?.status === "rendered" &&
        !matchingAck.error &&
        String(runtime.visualizationRevision) === String(revision) &&
        isCaptureDiagnosticsReady(diagnostics, quantityId) &&
        Number(runtime.workers?.jobs ?? -1) === 0 &&
        (gpu.frames > beforeGpu.frames || gpu.drawCalls > beforeGpu.drawCalls)
      );
    },
    CAPTURE_SETTLE_TIMEOUT_MS,
    `Timed out waiting for rendered ACK, field adoption, and worker settle for visualization revision ${revision}.`,
  );
  await waitForFrameBoundary(
    page,
    `Timed out waiting for the post-adoption frame boundary for visualization revision ${revision}.`,
  );
}

async function waitForFinalCaptureSettled(
  page,
  fixture,
  viewport,
  quantityId,
  revision,
) {
  const { clientId, viewportId } = requireVisualizationAckIdentity(fixture);
  await waitForCondition(
    async () => {
      const matchingAck = [...fixture.visualizationAcks]
        .reverse()
        .find(
          (ack) =>
            Number(ack?.revision) === Number(revision) &&
            ack?.client_id === clientId &&
            ack?.viewport_id === viewportId,
        );
      const diagnostics = await readDiagnostics(viewport);
      const runtime = await readViewportAuditRuntime(page);
      return (
        matchingAck?.status === "rendered" &&
        !matchingAck.error &&
        String(runtime.visualizationRevision) === String(revision) &&
        isCaptureDiagnosticsReady(diagnostics, quantityId) &&
        Number(runtime.workers?.jobs ?? -1) === 0
      );
    },
    CAPTURE_SETTLE_TIMEOUT_MS,
    `Timed out waiting for the final rendered ACK and worker settle for visualization revision ${revision}.`,
  );
  await waitForFrameBoundary(
    page,
    `Timed out waiting for the final post-adoption frame boundary for visualization revision ${revision}.`,
  );
}

function getVisualizationAckIdentity(fixture) {
  const identity = fixture.visualizationIdentity ?? {};
  return {
    ...(typeof identity.clientId === "string"
      ? { clientId: identity.clientId }
      : {}),
    ...(typeof identity.viewportId === "string"
      ? { viewportId: identity.viewportId }
      : {}),
  };
}

function pinVisualizationAckIdentity(fixture, ack) {
  const clientId = ack?.client_id;
  const viewportId = ack?.viewport_id;
  if (typeof clientId !== "string" || typeof viewportId !== "string") {
    throw new Error(
      `Rendered ACK for revision ${ack?.revision} did not include client_id and viewport_id.`,
    );
  }
  const knownIdentity = getVisualizationAckIdentity(fixture);
  if (
    (knownIdentity.clientId !== undefined &&
      knownIdentity.clientId !== clientId) ||
    (knownIdentity.viewportId !== undefined &&
      knownIdentity.viewportId !== viewportId)
  ) {
    throw new Error(
      `Visualization ACK identity changed from ${JSON.stringify(knownIdentity)} to ${JSON.stringify({ clientId, viewportId })}.`,
    );
  }
  fixture.visualizationIdentity = { clientId, viewportId };
}

function requireVisualizationAckIdentity(fixture) {
  const identity = getVisualizationAckIdentity(fixture);
  if (identity.clientId === undefined || identity.viewportId === undefined) {
    throw new Error(
      "Cannot settle the final visualization publication without a pinned client_id and viewport_id.",
    );
  }
  return identity;
}

function isCaptureDiagnosticsReady(diagnostics, quantityId) {
  const raw = diagnostics.raw;
  return (
    raw.includes(`q:${quantityId}`) &&
    !/\bfield:none\b/.test(raw) &&
    /\bsurface:(?:ready|idle)\b/.test(raw) &&
    /\bfield-demands:\d+\[[^\n]*:complete\b/.test(raw)
  );
}

async function waitForFrameBoundary(page, message) {
  await withTimeout(
    page.evaluate(
      () =>
        new Promise((resolve) =>
          requestAnimationFrame(() => resolve(undefined)),
        ),
    ),
    1_000,
    message,
  );
}

async function clickRibbonAction(page, tabName, actionId) {
  await page.getByRole("tab", { exact: true, name: tabName }).click();
  const action = page.locator(`[data-action-id="${actionId}"]`);
  await action.waitFor({
    state: "visible",
    timeout: VIEWPORT_2D_MOUNT_TIMEOUT_MS,
  });
  await action.click({ timeout: VIEWPORT_2D_MOUNT_TIMEOUT_MS });
}

async function openFieldMapViewport(page) {
  await clickRibbonAction(page, "View", "field-map.open");
}

async function openThreeDimensionalViewport(page) {
  await clickRibbonAction(page, "Mesh", "mesh-3d");
}

async function warmViewportForChurn(page, fixture, fixtureRequests, viewport) {
  let quantitySettles = 0;
  let stylePublications = 0;
  const quantityRequestModes = [];
  for (const quantity of WARM_QUANTITIES) {
    auditLog("warming quantity", quantity);
    const previousQuantity = currentFixtureQuantity(fixture);
    const beforeQuantityGpu = await readBrowserAuditCounters(page);
    const quantityAckStart = fixture.visualizationAcks.length;
    const quantityRequest = await withTimeout(
      setGlobalQuantity(page, fixture, fixtureRequests, quantity, {
        allowExistingFieldRequest: true,
        requireFieldRequest: true,
      }),
      QUANTITY_SWITCH_TIMEOUT_MS,
      `Timed out warming viewport quantity ${quantity}.`,
    );
    quantityRequestModes.push({ quantity, ...quantityRequest });
    if (previousQuantity === quantity) {
      await waitForQuantityDiagnosticsSettled(page, viewport, quantity);
    } else {
      await waitForCaptureSettled(
        page,
        fixture,
        viewport,
        quantity,
        fixture.visualizationState.revision,
        beforeQuantityGpu,
        {
          ackStart: quantityAckStart,
          ...getVisualizationAckIdentity(fixture),
        },
      );
    }
    quantitySettles += 1;
    const styles =
      quantity === "m"
        ? [...WARMUP_STYLES, ...WARMUP_SHADER_STYLES]
        : WARMUP_STYLES;
    for (const style of styles) {
      advanceVisualizationState(fixture, quantity, style);
      const beforeStyleGpu = await readBrowserAuditCounters(page);
      await publishVisualizationStateAndWait(
        page,
        fixture,
        viewport,
        quantity,
        beforeStyleGpu,
      );
      stylePublications += 1;
    }
  }
  const stylePasses = [...WARMUP_STYLES, ...WARMUP_SHADER_STYLES];
  return {
    quantities: [...WARM_QUANTITIES],
    quantitySettles,
    quantityRequestModes,
    shaderStyleQuantities: ["m"],
    styleIds: stylePasses.map(({ id }) => id),
    stylePublications,
    stylePasses,
  };
}

async function waitForQuantityDiagnosticsSettled(page, viewport, quantityId) {
  await waitForCondition(
    async () => {
      const diagnostics = await readDiagnostics(viewport);
      const runtime = await readViewportAuditRuntime(page);
      return (
        isCaptureDiagnosticsReady(diagnostics, quantityId) &&
        Number(runtime.workers?.jobs ?? -1) === 0
      );
    },
    CAPTURE_SETTLE_TIMEOUT_MS,
    `Timed out waiting for diagnostics and workers to settle for quantity ${quantityId}.`,
  );
}

function advanceVisualizationState(fixture, quantity, style) {
  fixture.visualizationState = applyPatch(
    fixture.visualizationState,
    makeVisualizationStylePatch(quantity, style),
  );
  fixture.visualizationState.revision += 1;
  fixture.status.resources.visualization_state_revision =
    fixture.visualizationState.revision;
}

function makeVisualizationStylePatch(quantity, style) {
  return {
    active_quantity_id: quantity,
    field_component: style.fieldComponent,
    layers: {
      points: { visible: style.pointsVisible },
      vectors: { visible: style.vectorsVisible },
      wireframe: { visible: style.wireframeVisible },
    },
    quantity: {
      active_quantity_id: quantity,
      field_component: style.fieldComponent,
    },
    vector_style: { color_mode: style.colorMode },
  };
}

async function publishVisualizationStateAndWait(
  page,
  fixture,
  viewport,
  quantityId,
  beforeGpu,
  { drop = false } = {},
) {
  const revision = fixture.visualizationState.revision;
  const ackStart = fixture.visualizationAcks.length;
  await page.evaluate(
    ({ dropPublication, state }) => {
      const hook = window.__FULLMAG_CONTROL_ROOM_AUDIT__;
      if (!hook) throw new Error("Fullmag browser audit hook is not installed.");
      if (!dropPublication) hook.publishVisualizationState(state);
    },
    { dropPublication: drop, state: fixture.visualizationState },
  );
  await assertPublicationRendered(
    page,
    viewport,
    quantityId,
    revision,
    beforeGpu,
  );
  await waitForCaptureSettled(
    page,
    fixture,
    viewport,
    quantityId,
    revision,
    beforeGpu,
    { ackStart, ...getVisualizationAckIdentity(fixture) },
  );
  return { ackStart, revision };
}

async function waitForViewportUnmountSettled(
  page,
  label,
  expectedRuntime = null,
) {
  let settled = null;
  let previousResourceSignature = null;
  let stableResourceSamples = 0;
  let lastSample = null;
  let lastReason = "no unmount settle sample was observed";
  const expectedResourceSnapshot = expectedRuntime
    ? normalizeResourceListenerSnapshot(expectedRuntime)
    : null;
  const expectedResourceSignature = expectedResourceSnapshot
    ? JSON.stringify(expectedResourceSnapshot)
    : null;

  try {
    await waitForCondition(
      async () => {
        const gpu = await readBrowserAuditCounters(page);
        const runtime = await readViewportAuditRuntime(page);
        const workers = runtime.workers ?? {};
        const liveBuffers = gpu.buffersCreated - gpu.buffersDeleted;
        const gpuWorkerIdle =
          liveBuffers <= 4 &&
          workers.disposed === true &&
          Number(workers.activeLeases ?? -1) === 0 &&
          Number(workers.jobs ?? -1) === 0 &&
          Number(workers.timers ?? -1) === 0 &&
          Number(workers.workers ?? -1) === 0;
        const resourceSnapshot = normalizeResourceListenerSnapshot(runtime);
        const resourceSignature = JSON.stringify(resourceSnapshot);
        const resourceChanged =
          previousResourceSignature !== null &&
          resourceSignature !== previousResourceSignature;

        if (!gpuWorkerIdle) {
          stableResourceSamples = 0;
          previousResourceSignature = null;
          lastReason = "GPU/worker runtime is not idle";
        } else if (resourceChanged) {
          stableResourceSamples = 0;
          previousResourceSignature = resourceSignature;
          lastReason = "resource listener snapshot changed";
        } else {
          stableResourceSamples += 1;
          previousResourceSignature = resourceSignature;
          lastReason = `resource listener snapshot stable ${stableResourceSamples}/${UNMOUNT_RESOURCE_STABLE_SAMPLES}`;
        }

        const matchesExpected =
          expectedResourceSignature === null ||
          resourceSignature === expectedResourceSignature;
        if (gpuWorkerIdle && !matchesExpected) {
          lastReason = "resource listener snapshot has not returned to the expected baseline";
        }

        settled = { gpu, runtime };
        lastSample = {
          gpu,
          runtime,
          liveBuffers,
          resourceSnapshot,
          stableResourceSamples,
        };
        return (
          gpuWorkerIdle &&
          stableResourceSamples >= UNMOUNT_RESOURCE_STABLE_SAMPLES &&
          matchesExpected
        );
      },
      UNMOUNT_SETTLE_TIMEOUT_MS,
      `${label} did not release WebGL buffers, worker runtime, and resource subscriptions within the bounded settle window.`,
    );
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    throw new Error(
      `${message} Last settle reason=${lastReason}; sample=${JSON.stringify({
        expectedResourceSnapshot,
        lastSample,
      })}.`,
      { cause: error },
    );
  }
  return settled;
}

function normalizeResourceListenerSnapshot(runtime) {
  const countsByKey = Object.fromEntries(
    Object.entries(runtime.listenerCounts ?? {}).sort(([left], [right]) =>
      left.localeCompare(right),
    ),
  );
  return {
    total: Number(runtime.resources?.listenerCount ?? -1),
    countsByKey,
  };
}

function makeGpuCheckpoint(label, gpu) {
  return {
    label,
    ...gpu,
    liveBuffers: gpu.buffersCreated - gpu.buffersDeleted,
  };
}

function summarizeVisualizationAcks(acks) {
  const statuses = {};
  for (const ack of acks) {
    statuses[ack?.status ?? "unknown"] =
      (statuses[ack?.status ?? "unknown"] ?? 0) + 1;
  }
  return {
    count: acks.length,
    failed: acks
      .filter((ack) => ack?.status === "failed")
      .slice(-10)
      .map(({ client_id, error, revision, status, viewport_id }) => ({
        client_id,
        error,
        revision,
        status,
        viewport_id,
      })),
    renderedRevisions: acks
      .filter((ack) => ack?.status === "rendered")
      .map((ack) => ack.revision),
    statuses,
    tail: acks.slice(-20).map(
      ({ client_id, error, revision, status, viewport_id }) => ({
        client_id,
        error,
        revision,
        status,
        viewport_id,
      }),
    ),
  };
}

async function assertPartialMultilayerNativeMaskRendered(
  page,
  fixture,
  fixtureRequests,
) {
  const activeMaskPath = fdmMultilayerActiveMaskPath(FDM_PARTIAL_LAYER_ID);
  const requestsBeforeReload = countFixtureRequests(fixtureRequests, activeMaskPath);
  fixture.multilayerEnabled = true;
  // This separate case qualifies cell geometry, independently of the display
  // state left by the preceding quantity/style stress scenario.
  fixture.visualizationState = fdmVisualizationStateFixture();
  fixture.status = fdmStatusFixture(fixture);
  await page.reload({ waitUntil: "domcontentloaded" });
  await page.waitForFunction(
    () => Boolean(window.__FULLMAG_CONTROL_ROOM_AUDIT__),
    undefined,
    { timeout: 10_000 },
  );
  await openThreeDimensionalViewport(page);
  const viewport = page.locator(".fm-viewport-3d");
  const canvas = page.locator(".fm-viewport-3d canvas");
  await canvas.waitFor({ state: "visible", timeout: 10_000 });
  await waitForCanvasReady(canvas);
  await waitForDiagnostics(viewport);
  await waitForCondition(
    () => countFixtureRequests(fixtureRequests, activeMaskPath) > requestsBeforeReload,
    10_000,
    `FDM multilayer fixture did not request its declared partial active mask: ${activeMaskPath}`,
  );
  const expectedCellIndices = Array.from(FDM_PARTIAL_ACTIVE_MASK, (active, index) => (
    active ? index : null
  )).filter((cellIndex) => cellIndex !== null);
  let partialModel;
  await waitForCondition(
    async () => {
      const results = await readFdmBuildResults(page);
      partialModel = results.find((result) => (
        sameNumberArray(result.activeMask, Array.from(FDM_PARTIAL_ACTIVE_MASK)) &&
        sameNumberArray(result.shape, FIELD_GRID)
      ));
      return Boolean(partialModel);
    },
    10_000,
    "FDM multilayer partial-mask build did not return an observable worker model.",
  );
  if (!partialModel || partialModel.count !== expectedCellIndices.length) {
    throw new Error(
      `FDM multilayer partial-mask model count was ${partialModel?.count ?? "missing"}; expected ${expectedCellIndices.length} active cells.`,
    );
  }
  if (!sameNumberArray(partialModel.cellIndices, expectedCellIndices)) {
    const inactive = partialModel.cellIndices.filter((cellIndex) => (
      FDM_PARTIAL_ACTIVE_MASK[cellIndex] !== 1
    ));
    throw new Error(
      `FDM multilayer partial-mask model did not preserve exact active membership; inactive cellIndices=${inactive.join(",") || "none"}.`,
    );
  }
  return {
    activeCellCount: partialModel.count,
    inactiveCellIndices: FDM_PARTIAL_INACTIVE_CELL_INDICES,
    maskPath: activeMaskPath,
    requested: countFixtureRequests(fixtureRequests, activeMaskPath) - requestsBeforeReload,
  };
}

async function assertColdFdmMultilayerVectorOnlyRendered(
  page,
  fixture,
  artifactsDirectory,
  targetKind,
) {
  const target = coldVectorOnlyTarget(targetKind);
  fixture.multilayerEnabled = true;
  fixture.multilayerAirboxEnabled = targetKind === "airbox";
  fixture.multilayerLayoutGate = createDeferred();
  fixture.scopedFieldResponses = [];
  fixture.visualizationState = fdmColdVectorOnlyVisualizationStateFixture(targetKind);
  fixture.status = fdmStatusFixture(fixture);

  await page.evaluate((sessionKey) => {
    sessionStorage.setItem(sessionKey, "1");
  }, COLD_VECTOR_PROOF_SESSION_KEY);
  await page.reload({ waitUntil: "domcontentloaded" });
  await page.waitForFunction(
    () => Boolean(window.__FULLMAG_CONTROL_ROOM_AUDIT__),
    undefined,
    { timeout: 10_000 },
  );
  await waitForColdVectorOnlyTargetSettings(page, target, targetKind);

  // Hold the layout carrier until the target-specific vector-only state has
  // reached the browser. The viewport cannot schedule a cell model first.
  const [gpuBefore, drawHistogramBefore] = await Promise.all([
    readBrowserAuditCounters(page),
    readColdGlyphInstancedDrawHistogram(page),
  ]);
  fixture.multilayerLayoutGate.resolve();
  fixture.multilayerLayoutGate = null;
  await openThreeDimensionalViewport(page);

  const viewport = page.locator(".fm-viewport-3d");
  const canvas = page.locator(".fm-viewport-3d canvas");
  await canvas.waitFor({ state: "visible", timeout: 10_000 });
  await waitForCanvasReady(canvas);

  const expectedField = targetKind === "native"
    ? { quantityId: "m", scopeId: FDM_PARTIAL_LAYER_ID, scopeKind: "layer" }
    : { quantityId: "H_demag", scopeId: "airbox", scopeKind: "airbox" };
  await waitForCondition(
    () => fixture.scopedFieldResponses.some((response) => (
      response.quantityId === expectedField.quantityId &&
      response.scopeId === expectedField.scopeId &&
      response.scopeKind === expectedField.scopeKind &&
      response.formatVersion === 3
    )),
    15_000,
    `Cold ${targetKind} fixture did not return its correctly scoped FMVP v3 field.`,
  );
  const fieldResponse = fixture.scopedFieldResponses.find((response) => (
    response.quantityId === expectedField.quantityId &&
    response.scopeId === expectedField.scopeId &&
    response.scopeKind === expectedField.scopeKind
  ));
  if (!fieldResponse) throw new Error(`Cold ${targetKind} scoped field response is missing.`);
  if (targetKind === "airbox" && fieldResponse.carrierFingerprint !== FDM_MULTILAYER_AIRBOX_GRID_FINGERPRINT) {
    throw new Error(
      `Cold Airbox field carrier fingerprint was ${fieldResponse.carrierFingerprint ?? "missing"}; expected ${FDM_MULTILAYER_AIRBOX_GRID_FINGERPRINT}.`,
    );
  }

  let vectorOnlyResult = null;
  await waitForCondition(
    async () => {
      const results = await readFdmBuildResults(page);
      vectorOnlyResult = results.find((result) => (
        result.vectorOnly === true &&
        (targetKind === "native"
          ? result.layerId === FDM_PARTIAL_LAYER_ID
          : result.carrierFingerprint === `sha256:${FDM_MULTILAYER_AIRBOX_GRID_FINGERPRINT}`)
      ));
      return Boolean(vectorOnlyResult);
    },
    20_000,
    `Cold ${targetKind} vector-only build did not return an observable worker result.`,
  );
  assertColdVectorOnlyBuildResult(vectorOnlyResult, targetKind);

  let glyphBuild = null;
  await waitForCondition(
    async () => {
      const results = await readVectorGlyphBuildResults(page);
      glyphBuild = results.find((result) => (
        result.inputSegmentCount === vectorOnlyResult.vectorSegmentCount &&
        result.transformsCount === vectorOnlyResult.vectorSegmentCount
      ));
      return Boolean(glyphBuild);
    },
    15_000,
    `Cold ${targetKind} vector segments were not adopted by the glyph-build worker.`,
  );
  if (!glyphBuild || glyphBuild.transformsCount <= 0) {
    throw new Error(`Cold ${targetKind} glyph transform count was empty.`);
  }

  const drawEvidence = await waitForColdVectorInstancedDraws(
    page,
    gpuBefore,
    drawHistogramBefore,
    glyphBuild.transformsCount,
    targetKind,
  );
  const [gpuAfter, targetSettings] = await Promise.all([
    readBrowserAuditCounters(page),
    readColdVectorOnlyTargetSettings(page, target),
  ]);
  assertColdVectorOnlySettings(targetSettings, targetKind);

  const viewportState = await viewport.evaluate((element) => ({
    airboxBuildStatus: element.getAttribute("data-fdm-airbox-build-status"),
    airboxDomainCellCount: Number(element.getAttribute("data-fdm-airbox-domain-cell-count")),
    airboxModelCount: Number(element.getAttribute("data-fdm-airbox-model-count")),
    airboxTarget: element.getAttribute("data-fdm-airbox-target"),
    airboxVectorSegmentCount: Number(element.getAttribute("data-fdm-airbox-vector-segment-count")),
    airboxVectorsVisible: element.getAttribute("data-fdm-airbox-vectors-visible"),
    fdmModelCount: Number(element.getAttribute("data-fdm-model-count")),
  }));
  if (viewportState.fdmModelCount !== 0) {
    throw new Error(
      `Cold ${targetKind} viewport retained ${viewportState.fdmModelCount} cell instances; expected a vector-only frame.`,
    );
  }
  if (targetKind === "airbox") {
    if (
      viewportState.airboxTarget !== "airbox" ||
      viewportState.airboxBuildStatus !== "ready" ||
      viewportState.airboxDomainCellCount !== FDM_MULTILAYER_AIRBOX_CELL_COUNT ||
      viewportState.airboxModelCount !== 0 ||
      viewportState.airboxVectorSegmentCount !== vectorOnlyResult.vectorSegmentCount ||
      viewportState.airboxVectorsVisible !== "true"
    ) {
      throw new Error(
        `Cold multilayer Airbox renderer did not adopt its vector-only build: ${JSON.stringify(viewportState)}.`,
      );
    }
  }

  const webgl = await canvas.evaluate((element) => {
    const context = element.getContext("webgl2") ?? element.getContext("webgl");
    return {
      contextAvailable: Boolean(context),
      contextLost: context?.isContextLost() ?? true,
      drawingBufferHeight: context?.drawingBufferHeight ?? 0,
      drawingBufferWidth: context?.drawingBufferWidth ?? 0,
    };
  });
  if (
    !webgl.contextAvailable ||
    webgl.contextLost !== false ||
    webgl.drawingBufferWidth <= 0 ||
    webgl.drawingBufferHeight <= 0
  ) {
    throw new Error(`Cold ${targetKind} WebGL context is unhealthy: ${JSON.stringify(webgl)}.`);
  }
  const fidelity = await assertCanvasHasFidelity(page);
  const screenshot = path.join(
    artifactsDirectory,
    `cold-${targetKind}-vector-only.png`,
  );
  await canvas.screenshot({ path: screenshot });

  // Keep field identity and vectors unchanged while requesting cell geometry.
  // A cached vector-only job must not suppress this subsequent full build.
  fixture.visualizationState = applyPatch(fixture.visualizationState, {
    overrides: fixture.visualizationState.overrides.map((entry) => (
      entry.scope_id === target.id
        ? mergeRecords(entry, { display: { surface: { visible: true } } })
        : entry
    )),
    revision: fixture.visualizationState.revision + 1,
  });
  fixture.status.resources.visualization_state_revision = fixture.visualizationState.revision;
  await page.evaluate((state) => {
    window.__FULLMAG_CONTROL_ROOM_AUDIT__.publishVisualizationState(state);
  }, fixture.visualizationState);
  const modelCountAttribute = targetKind === "native"
    ? "data-fdm-model-count"
    : "data-fdm-airbox-model-count";
  let surfaceEvidence = null;
  // Multilayer fields are target-scoped: the primary-field HUD legitimately
  // says field:none. Qualify this transition with the target model and draw.
  await waitForCondition(
    async () => {
      const [modelCount, runtime, gpu] = await Promise.all([
        viewport.getAttribute(modelCountAttribute),
        readViewportAuditRuntime(page),
        readBrowserAuditCounters(page),
      ]);
      surfaceEvidence = {
        modelCount: Number(modelCount),
        visualizationRevision: runtime.visualizationRevision,
        workerJobs: Number(runtime.workers?.jobs ?? -1),
        drawCalls: gpu.drawCalls - gpuAfter.drawCalls,
      };
      return surfaceEvidence.modelCount > 0 &&
        String(surfaceEvidence.visualizationRevision) === String(fixture.visualizationState.revision) &&
        surfaceEvidence.workerJobs === 0 && surfaceEvidence.drawCalls > 0;
    },
    15_000,
    `Cold ${targetKind} vector-only job prevented the subsequent surface build.`,
  );
  const surfaceModelCount = surfaceEvidence.modelCount;

  return {
    surfaceModelCount,
    surfaceEvidence,
    fieldResponse,
    glyphBuild,
    gpu: {
      viewportBufferBytesUploaded:
        gpuAfter.viewportBufferBytesUploaded - gpuBefore.viewportBufferBytesUploaded,
      drawCalls: gpuAfter.drawCalls,
      instancedDrawCalls: gpuAfter.instancedDrawCalls - gpuBefore.instancedDrawCalls,
      instancedDrawInstanceCountTotal:
        gpuAfter.instancedDrawInstanceCountTotal -
        gpuBefore.instancedDrawInstanceCountTotal,
      matchingInstancedDrawCount: drawEvidence.matchingDrawCount,
      matchingInstancedDrawInstanceCountTotal:
        drawEvidence.matchingDrawCount * glyphBuild.transformsCount,
    },
    screenshot,
    targetKind,
    vectorOnlyBuild: {
      activeCellIndices: vectorOnlyResult.vectorCellIndices,
      layerId: vectorOnlyResult.layerId,
      modelIsNull: vectorOnlyResult.modelIsNull,
      requestedCellIndices: vectorOnlyResult.requestedCellIndices,
      segmentCount: vectorOnlyResult.vectorSegmentCount,
    },
    viewport: viewportState,
    webgl,
    fidelity,
  };
}

async function waitForColdVectorOnlyTargetSettings(page, target, targetKind) {
  await waitForCondition(
    async () => {
      const settings = await readColdVectorOnlyTargetSettings(page, target);
      return settings?.visible === (targetKind === "native" || targetKind === "airbox") &&
        settings?.vectorsVisible === (targetKind === "native" || targetKind === "airbox") &&
        settings?.pointsVisible === false &&
        settings?.wireframeVisible === false &&
        settings?.shaderVisible === false;
    },
    10_000,
    `Cold ${targetKind} vector-only settings were not active before multilayer layout release.`,
  );
  const settings = await readColdVectorOnlyTargetSettings(page, target);
  assertColdVectorOnlySettings(settings, targetKind);
}

async function readColdVectorOnlyTargetSettings(page, target) {
  return page.evaluate((targetRef) => {
    const hook = window.__FULLMAG_CONTROL_ROOM_AUDIT__;
    // The controller getter exposes local patches, not persisted overrides.
    // Admit the layout only after the browser's canonical resource is hydrated;
    // the worker and draw assertions below verify that the viewport applies it.
    const resource = hook?.readViewportAuditResource?.(
      "/v2/sessions/current/visualization/state",
    );
    const scope = targetRef.kind === "fdm-native-layer" ? "fdm_native_layer" : "airbox";
    const override = resource?.data?.overrides?.find((entry) => (
      entry.scope === scope && entry.scope_id === targetRef.id
    ));
    if (!override) return null;
    return {
      visible: override.display?.visible ?? override.visible,
      vectorsVisible: override.display?.vectors?.visible,
      pointsVisible: override.display?.points?.visible,
      wireframeVisible: override.display?.wireframe?.visible,
      shaderVisible: override.display?.surface?.visible,
    };
  }, target);
}

function assertColdVectorOnlySettings(settings, targetKind) {
  const enabled = targetKind === "native" || targetKind === "airbox";
  if (
    settings?.visible !== enabled ||
    settings?.vectorsVisible !== enabled ||
    settings?.pointsVisible !== false ||
    settings?.wireframeVisible !== false ||
    settings?.shaderVisible !== false
  ) {
    throw new Error(
      `Cold ${targetKind} display settings were not vectors-only: ${JSON.stringify(settings)}.`,
    );
  }
}

function coldVectorOnlyTarget(targetKind) {
  if (targetKind === "native") {
    return {
      id: `fdm-native-layer:${encodeURIComponent(FDM_PARTIAL_LAYER_ID)}`,
      kind: "fdm-native-layer",
      label: "partial",
    };
  }
  if (targetKind === "airbox") {
    return { id: "airbox", kind: "airbox", label: "Airbox" };
  }
  throw new Error(`Unknown cold FDM target kind: ${targetKind}.`);
}

function assertColdVectorOnlyBuildResult(result, targetKind) {
  if (
    !result ||
    result.modelIsNull !== true ||
    !Array.isArray(result.requestedCellIndices) ||
    result.requestedCellIndices.length === 0 ||
    !Array.isArray(result.vectorCellIndices) ||
    result.vectorCellIndices.length === 0 ||
    result.vectorSegmentCount <= 0 ||
    result.vectorSegmentCount !== result.vectorCellIndices.length
  ) {
    throw new Error(
      `Cold ${targetKind} vector-only worker result was incomplete: ${JSON.stringify(result)}.`,
    );
  }
  if (targetKind === "native") {
    if (result.layerId !== FDM_PARTIAL_LAYER_ID || !Array.isArray(result.activeMask) || result.activeMask.length !== FIELD_GRID[0] * FIELD_GRID[1] * FIELD_GRID[2]) {
      throw new Error(`Cold native vector-only worker result lacks the declared partial-layer active mask.`);
    }
    const inactive = result.vectorCellIndices.filter((cellIndex) => result.activeMask[cellIndex] !== 1);
    if (inactive.length > 0) {
      throw new Error(`Cold native vector-only worker sampled inactive cell indices: ${inactive.join(",")}.`);
    }
  } else {
    if (result.carrierFingerprint !== `sha256:${FDM_MULTILAYER_AIRBOX_GRID_FINGERPRINT}`) {
      throw new Error(`Cold Airbox vector-only worker result used a different carrier fingerprint.`);
    }
    const outOfRange = result.vectorCellIndices.filter(
      (cellIndex) => cellIndex >= FDM_MULTILAYER_AIRBOX_CELL_COUNT,
    );
    if (outOfRange.length > 0) {
      throw new Error(`Cold Airbox vector-only worker emitted out-of-range sample indices: ${outOfRange.join(",")}.`);
    }
  }
}

async function readVectorGlyphBuildResults(page) {
  return page.evaluate(() => (
    window.__FM_VIEWPORT_BROWSER_AUDIT__?.vectorGlyphBuildResults ?? []
  ));
}

async function readColdGlyphInstancedDrawHistogram(page) {
  return page.evaluate(() => Array.from(
    window.__FM_VIEWPORT_BROWSER_AUDIT__?.glyphInstancedDrawCounts ?? [],
  ));
}

async function waitForColdVectorInstancedDraws(
  page,
  initialCounters,
  initialHistogram,
  expectedGlyphCount,
  targetKind,
) {
  let counters = null;
  let matchingDrawCount = 0;
  const initialMatchingDrawCount = initialHistogram.find(
    ([instanceCount]) => instanceCount === expectedGlyphCount,
  )?.[1] ?? 0;
  await waitForCondition(
    async () => {
      const [nextCounters, histogram] = await Promise.all([
        readBrowserAuditCounters(page),
        readColdGlyphInstancedDrawHistogram(page),
      ]);
      counters = nextCounters;
      matchingDrawCount = (histogram.find(
        ([instanceCount]) => instanceCount === expectedGlyphCount,
      )?.[1] ?? 0) - initialMatchingDrawCount;
      return (
        counters.viewportBufferBytesUploaded > initialCounters.viewportBufferBytesUploaded &&
        matchingDrawCount >= 2
      );
    },
    15_000,
    `Cold ${targetKind} glyphs did not upload and render through matching head/shaft instanced draws; count=${matchingDrawCount}, counters=${JSON.stringify(counters)}.`,
  );
  return { counters, matchingDrawCount };
}

async function readFdmBuildResults(page) {
  return page.evaluate(() => (
    window.__FM_VIEWPORT_BROWSER_AUDIT__?.fdmBuildResults ?? []
  ));
}

function sameNumberArray(left, right) {
  return left.length === right.length && left.every((value, index) => value === right[index]);
}

async function readViewportAuditRuntime(page) {
  return page.evaluate(() => {
    const hook = window.__FULLMAG_CONTROL_ROOM_AUDIT__;
    if (!hook) throw new Error("Fullmag browser audit hook is not installed.");
    return hook.readViewportAuditRuntime();
  });
}

async function clearViewportCanvas(page) {
  await page.evaluate(() => {
    const canvas = document.querySelector(".fm-viewport-3d canvas");
    if (!(canvas instanceof HTMLCanvasElement)) throw new Error("Viewport canvas is missing.");
    canvas.style.opacity = "0";
    const gl = canvas.getContext("webgl2") ?? canvas.getContext("webgl");
    if (!gl) throw new Error("Viewport WebGL context is missing.");
    gl.clearColor(0, 0, 0, 0);
    gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
    gl.finish();
  });
}

async function injectViewportIdleLoop(page) {
  await page.evaluate(() => {
    const canvas = document.querySelector(".fm-viewport-3d canvas");
    if (!(canvas instanceof HTMLCanvasElement)) throw new Error("Viewport canvas is missing.");
    const gl = canvas.getContext("webgl2") ?? canvas.getContext("webgl");
    if (!gl) throw new Error("Viewport WebGL context is missing.");
    const loop = () => {
      gl.drawArrays(gl.POINTS, 0, 0);
      requestAnimationFrame(loop);
    };
    requestAnimationFrame(loop);
  });
}

async function injectViewportGpuBufferLeak(page) {
  await page.evaluate(() => {
    const canvas = document.querySelector(".fm-viewport-3d canvas");
    if (!(canvas instanceof HTMLCanvasElement)) throw new Error("Viewport canvas is missing.");
    const gl = canvas.getContext("webgl2") ?? canvas.getContext("webgl");
    if (!gl) throw new Error("Viewport WebGL context is missing.");
    for (let index = 0; index < 8; index += 1) {
      gl.createBuffer();
    }
  });
}

async function collectStableShaderSignatures(page, fixture, viewport) {
  const modes = [
    { colorMode: "magnitude", component: "magnitude", id: "scalar" },
    { colorMode: "orientation", component: "magnitude", id: "orientation" },
    { colorMode: "magnitude", component: "x", id: "component" },
  ];
  const signatures = {};
  let lastRevision = null;
  for (const mode of modes) {
    fixture.visualizationState = applyPatch(fixture.visualizationState, {
      active_quantity_id: "m",
      field_component: mode.component,
      quantity: {
        active_quantity_id: "m",
        field_component: mode.component,
      },
      vector_style: { color_mode: mode.colorMode },
    });
    fixture.visualizationState.revision += 1;
    fixture.status.resources.visualization_state_revision = fixture.visualizationState.revision;

    const before = await readBrowserAuditCounters(page);
    const publication = await publishVisualizationStateAndWait(
      page,
      fixture,
      viewport,
      "m",
      before,
    );
    lastRevision = publication.revision;
    const first = await assertCanvasHasFidelity(page);
    const second = await assertCanvasHasFidelity(page);
    if (first.signature !== second.signature) {
      throw new Error(`Shader visual signature for ${mode.id} was not repeatable.`);
    }
    signatures[mode.id] = first.signature;
  }
  return { lastRevision, signatures };
}

function assertViewportRuntimeReleased(afterUnmountRuntime, baselineRuntime) {
  const { resources, workers } = afterUnmountRuntime;
  if (
    workers.activeLeases !== 0 ||
    workers.workers !== 0 ||
    workers.timers !== 0 ||
    workers.jobs !== 0
  ) {
    throw new Error(`Viewport worker runtime survived unmount: ${JSON.stringify(workers)}.`);
  }
  if (resources.listenerCount !== baselineRuntime.resources.listenerCount) {
    const changedListeners = Object.fromEntries(
      new Set([
        ...Object.keys(baselineRuntime.listenerCounts),
        ...Object.keys(afterUnmountRuntime.listenerCounts),
      ])
        .values()
        .map((resourceKey) => [
          resourceKey,
          {
            after: afterUnmountRuntime.listenerCounts[resourceKey] ?? 0,
            baseline: baselineRuntime.listenerCounts[resourceKey] ?? 0,
          },
        ])
        .filter(([, counts]) => counts.after !== counts.baseline),
    );
    throw new Error(
      `Viewport resource subscriptions did not return to the pre-3D baseline: baseline=${baselineRuntime.resources.listenerCount}, after=${resources.listenerCount}, changed=${JSON.stringify(changedListeners)}.`,
    );
  }
}

async function readBrowserAuditCounters(page) {
  return page.evaluate(() => ({ ...(window.__FM_VIEWPORT_BROWSER_AUDIT__ ?? {}) }));
}

async function verifyViewportIdle(page, observeMs) {
  await page.waitForTimeout(500);
  const before = await readBrowserAuditCounters(page);
  await page.waitForTimeout(observeMs);
  const after = await readBrowserAuditCounters(page);
  const deltas = Object.fromEntries(
    Object.keys(after).map((key) => [key, Number(after[key]) - Number(before[key])]),
  );
  for (const metric of ["frames", "drawCalls"]) {
    if (deltas[metric] !== 0) {
      throw new Error(`Viewport rendered during ${observeMs}ms idle window: ${metric} +${deltas[metric]}.`);
    }
  }
  return { after, before, deltas, observeMs };
}

async function writeAuditArtifact(payload) {
  await mkdir(auditArtifactsDirectory, { recursive: true });
  await writeFile(
    path.join(auditArtifactsDirectory, "metrics.json"),
    `${JSON.stringify(payload, null, 2)}\n`,
  );
}

async function startAuditRuntime() {
  await runPnpm(["run", "build:audit:webpack"], {
    NEXT_PUBLIC_AUDIT_BUILD: "1",
  });
  const port = await reserveAuditPort(requestedAuditPort);
  const child = spawn("pnpm", ["exec", "next", "start", "--port", String(port)], {
    cwd: process.cwd(),
    env: { ...process.env, NEXT_PUBLIC_AUDIT_BUILD: "1" },
    stdio: "pipe",
  });
  const output = [];
  child.stdout.on("data", (chunk) => output.push(String(chunk)));
  child.stderr.on("data", (chunk) => output.push(String(chunk)));
  const serverUrl = `http://localhost:${port}/workspace`;
  try {
    await waitForHttp(serverUrl, 30_000, child);
  } catch (error) {
    child.kill("SIGTERM");
    throw new Error(`Audit server did not become ready: ${error.message}\n${output.join("")}`);
  }
  return {
    url: serverUrl,
    async stop() {
      if (child.exitCode === null) {
        child.kill("SIGTERM");
        await new Promise((resolve) => child.once("exit", resolve));
      }
    },
  };
}

async function reserveAuditPort(requestedPort) {
  return new Promise((resolve, reject) => {
    const server = createServer();
    server.once("error", reject);
    server.listen(requestedPort, "127.0.0.1", () => {
      const address = server.address();
      const port = typeof address === "object" && address ? address.port : null;
      server.close((error) => (error ? reject(error) : resolve(port)));
    });
  });
}

async function runPnpm(args, extraEnvironment) {
  await new Promise((resolve, reject) => {
    const child = spawn("pnpm", args, {
      cwd: process.cwd(),
      env: { ...process.env, ...extraEnvironment },
      stdio: "inherit",
    });
    child.once("error", reject);
    child.once("exit", (code) => {
      if (code === 0) resolve(undefined);
      else reject(new Error(`pnpm ${args.join(" ")} exited with ${code ?? "signal"}.`));
    });
  });
}

async function waitForHttp(targetUrl, timeoutMs, child) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (child?.exitCode !== null && child?.exitCode !== undefined) {
      throw new Error(`Audit server exited before readiness with code ${child.exitCode}.`);
    }
    try {
      const response = await fetch(targetUrl, { redirect: "manual" });
      if (response.status < 500) return;
    } catch {
      // The process is still binding its port.
    }
    await sleep(200);
  }
  throw new Error(`Timed out waiting for ${targetUrl}.`);
}

async function installBrowserAuditInstrumentation(page) {
  await page.addInitScript(() => {
    let coldVectorProofEnabled = false;
    try {
      coldVectorProofEnabled =
        sessionStorage.getItem("__fullmag_viewport_cold_vector_proof__") === "1";
      if (coldVectorProofEnabled) {
        sessionStorage.removeItem("__fullmag_viewport_cold_vector_proof__");
      }
    } catch {
      coldVectorProofEnabled = false;
    }
    const counters = {
      bufferBytesUploaded: 0,
      buffersCreated: 0,
      buffersDeleted: 0,
      drawCalls: 0,
      frames: 0,
      instancedDrawCalls: 0,
      instancedDrawInstanceCountTotal: 0,
      glyphMatchingInstancedDrawCalls: 0,
      glyphMatchingInstancedInstanceCountTotal: 0,
      viewportBufferBytesUploaded: 0,
    };
    const fdmBuildRequests = new Map();
    const fdmBuildResults = [];
    const vectorGlyphBuildRequests = new WeakMap();
    const vectorGlyphBuildResults = [];
    const glyphInstancedDrawCounts = new Map();
    Object.defineProperty(counters, "fdmBuildResults", {
      enumerable: false,
      value: fdmBuildResults,
    });
    Object.defineProperty(counters, "vectorGlyphBuildResults", {
      enumerable: false,
      value: vectorGlyphBuildResults,
    });
    Object.defineProperty(counters, "glyphInstancedDrawCounts", {
      enumerable: false,
      value: glyphInstancedDrawCounts,
    });
    window.__FM_VIEWPORT_BROWSER_AUDIT__ = counters;

    const workerMessageListeners = new WeakMap();
    const originalWorkerAddEventListener = Worker.prototype.addEventListener;
    const originalWorkerRemoveEventListener = Worker.prototype.removeEventListener;
    const originalWorkerPostMessage = Worker.prototype.postMessage;
    Worker.prototype.postMessage = function (message, transfer) {
      if (
        (
          message?.nativeActiveMask instanceof Uint8Array ||
          (coldVectorProofEnabled && message?.vectorOnly)
        ) &&
        Number.isSafeInteger(message.id)
      ) {
        fdmBuildRequests.set(message.id, {
          activeMask: Array.from(
            message.nativeActiveMask ?? message.vectorOnly?.nativeActiveMask ?? [],
          ),
          carrierFingerprint: message.domain?.carrierFingerprint ?? null,
          layerId: message.domain?.layerId ?? null,
          membershipAdmission: message.vectorOnly?.membershipAdmission ?? null,
          requestedCellIndices: coldVectorProofEnabled
            ? Array.from(message.vectorOnly?.cellIndices ?? [])
            : null,
          shape: Array.from(message.domain?.shape ?? []),
          vectorOnly: coldVectorProofEnabled && Boolean(message.vectorOnly),
        });
      }
      if (
        coldVectorProofEnabled &&
        message?.segments instanceof Float32Array &&
        Number.isSafeInteger(message.id)
      ) {
        let requests = vectorGlyphBuildRequests.get(this);
        if (!requests) {
          requests = new Map();
          vectorGlyphBuildRequests.set(this, requests);
        }
        requests.set(message.id, {
          inputSegmentCount: Math.floor(message.segments.length / 7),
        });
      }
      return originalWorkerPostMessage.call(this, message, transfer);
    };
    Worker.prototype.addEventListener = function (type, listener, options) {
      if (type !== "message" || typeof listener !== "function") {
        return originalWorkerAddEventListener.call(this, type, listener, options);
      }
      let listeners = workerMessageListeners.get(this);
      if (!listeners) {
        listeners = new WeakMap();
        workerMessageListeners.set(this, listeners);
      }
      let wrapped = listeners.get(listener);
      if (!wrapped) {
        wrapped = function (event) {
          const request = fdmBuildRequests.get(event.data?.id);
          if (request && event.data?.ok) {
            const data = event.data.data;
            const model = data?.model;
            if (
              model?.cellIndices instanceof Uint32Array ||
              (coldVectorProofEnabled && request.vectorOnly)
            ) {
              const result = {
                activeMask: request.activeMask,
                cellIndices: model?.cellIndices instanceof Uint32Array
                  ? Array.from(model.cellIndices)
                  : [],
                count: model?.count ?? null,
                shape: request.shape,
              };
              if (coldVectorProofEnabled && request.vectorOnly) {
                Object.assign(result, {
                  carrierFingerprint: request.carrierFingerprint,
                  layerId: request.layerId,
                  membershipAdmission: request.membershipAdmission,
                  modelIsNull: model === null,
                  requestedCellIndices: request.requestedCellIndices,
                  vectorCellIndices: Array.from(data?.vectorCellIndices ?? []),
                  vectorOnly: true,
                  vectorSegmentCount: Math.floor((data?.vectorSegments?.length ?? 0) / 7),
                });
              }
              fdmBuildResults.push(result);
              if (fdmBuildResults.length > 128) fdmBuildResults.shift();
              fdmBuildRequests.delete(event.data.id);
            }
          }
          if (coldVectorProofEnabled) {
            const glyphRequests = vectorGlyphBuildRequests.get(this);
            const glyphRequest = glyphRequests?.get(event.data?.id);
            if (glyphRequest) {
              if (event.data?.ok) {
                vectorGlyphBuildResults.push({
                  inputSegmentCount: glyphRequest.inputSegmentCount,
                  transformsCount: event.data.data?.transforms?.count ?? 0,
                });
                if (vectorGlyphBuildResults.length > 16) vectorGlyphBuildResults.shift();
                const currentGlyphCounts = new Set(
                  vectorGlyphBuildResults.map((result) => result.transformsCount),
                );
                for (const instanceCount of glyphInstancedDrawCounts.keys()) {
                  if (!currentGlyphCounts.has(instanceCount)) {
                    glyphInstancedDrawCounts.delete(instanceCount);
                  }
                }
                for (const instanceCount of currentGlyphCounts) {
                  if (!glyphInstancedDrawCounts.has(instanceCount)) {
                    glyphInstancedDrawCounts.set(instanceCount, 0);
                  }
                }
              }
              glyphRequests.delete(event.data.id);
            }
          }
          return listener.call(this, event);
        };
        listeners.set(listener, wrapped);
      }
      return originalWorkerAddEventListener.call(this, type, wrapped, options);
    };
    Worker.prototype.removeEventListener = function (type, listener, options) {
      const wrapped = workerMessageListeners.get(this)?.get(listener) ?? listener;
      return originalWorkerRemoveEventListener.call(this, type, wrapped, options);
    };

    const originalRaf = window.requestAnimationFrame.bind(window);
    window.requestAnimationFrame = (callback) =>
      originalRaf((timestamp) => {
        counters.frames += 1;
        callback(timestamp);
      });

    const originalGetContext = HTMLCanvasElement.prototype.getContext;
    HTMLCanvasElement.prototype.getContext = function (...args) {
      const context = originalGetContext.apply(this, args);
      if (!context || !["webgl", "webgl2", "experimental-webgl"].includes(String(args[0]))) {
        return context;
      }
      const gl = context;
      if (gl.__fullmagAuditWrapped) return gl;
      gl.__fullmagAuditWrapped = true;
      for (const name of ["createBuffer", "deleteBuffer", "drawArrays", "drawElements", "drawArraysInstanced", "drawElementsInstanced"]) {
        const original = gl[name];
        if (typeof original !== "function") continue;
        gl[name] = function (...methodArgs) {
          if (name === "createBuffer") counters.buffersCreated += 1;
          if (name === "deleteBuffer") counters.buffersDeleted += 1;
          if (name.startsWith("draw")) counters.drawCalls += 1;
          if (
            coldVectorProofEnabled &&
            name.endsWith("Instanced") &&
            gl.canvas?.closest?.(".fm-viewport-3d")
          ) {
            const instanceCount = methodArgs[methodArgs.length - 1];
            if (Number.isSafeInteger(instanceCount) && instanceCount > 0) {
              counters.instancedDrawCalls += 1;
              counters.instancedDrawInstanceCountTotal += instanceCount;
              if (glyphInstancedDrawCounts.has(instanceCount)) {
                counters.glyphMatchingInstancedDrawCalls += 1;
                counters.glyphMatchingInstancedInstanceCountTotal += instanceCount;
                glyphInstancedDrawCounts.set(
                  instanceCount,
                  glyphInstancedDrawCounts.get(instanceCount) + 1,
                );
              }
            }
          }
          return original.apply(this, methodArgs);
        };
      }
      for (const name of ["bufferData", "bufferSubData"]) {
        const original = gl[name];
        if (typeof original !== "function") continue;
        gl[name] = function (...methodArgs) {
          const data = methodArgs[1];
          if (typeof data === "number") counters.bufferBytesUploaded += data;
          else if (data && typeof data.byteLength === "number") counters.bufferBytesUploaded += data.byteLength;
          if (coldVectorProofEnabled && gl.canvas?.closest?.(".fm-viewport-3d")) {
            if (typeof data === "number") counters.viewportBufferBytesUploaded += data;
            else if (data && typeof data.byteLength === "number") {
              counters.viewportBufferBytesUploaded += data.byteLength;
            }
          }
          return original.apply(this, methodArgs);
        };
      }
      return gl;
    };
  });
}

async function installFdmFixtureApi(page, fixture, requests) {
  await page.route("**/v2/**", async (route) => {
    const request = route.request();
    const requestUrl = new URL(request.url());
    const path = normalizeFdmFixtureSessionPath(requestUrl.pathname);
    requests.push(`${request.method()} ${path}`);
    if (request.method() === "OPTIONS") {
      await fulfillEmpty(route, 204);
      return;
    }

    if (path === "/v2/sessions") {
      await fulfillJson(route, {
        schema_version: "session-list.v1",
        sessions: [{
          current: true,
          name: "FDM memory churn fixture",
          session_id: FDM_FIXTURE_SESSION_ID,
          status: "running",
        }],
      });
      return;
    }
    if (path === "/v2/platform/instances") {
      await fulfillJson(route, {
        first_port: 3197,
        instances: [],
        last_port: 3260,
        schema_version: "1.0.0",
        self_api_instance_id: "fixture-instance",
      });
      return;
    }
    if (path === "/v2/platform/health") {
      await fulfillJson(route, {
        active_session: true,
        api_contract_version: "v2",
        status: "ok",
        uptime_seconds: 1,
      });
      return;
    }
    if (isMicroLabDeviceRead(path, request.method())) {
      return fulfillJson(route, NO_MICROLAB_ACCOUNT);
    }
    if (path === "/v2/platform/public-context") {
      await fulfillJson(route, {
        schema_version: "1.0.0",
        server_mode: "local",
        auth_required: false,
        static_ui_enabled: true,
      });
      return;
    }
    if (path === "/v2/platform/runtime-context") {
      await fulfillJson(route, {
        schema_version: "1.0.0",
        server_mode: "local",
        hostname: "fixture-host",
        platform_os: "linux",
        path_separator: "/",
        data_root: "/tmp/fullmag-fixture",
        extra_data_roots: [],
        browse_root_locked: false,
        max_upload_bytes: 536870912,
        max_text_read_bytes: 8388608,
        static_ui_enabled: true,
        auth_required: false,
        capabilities: {
          server_file_browser: true,
          server_project_io: true,
          session_files: true,
          multipart_upload: true,
          streaming_download: true,
        },
      });
      return;
    }
    if (path === "/v2/platform/capabilities") {
      await fulfillJson(route, { engines: [], profile_version: "fixture.v1" });
      return;
    }
    if (path === "/v2/sessions/current/status") {
      await fulfillJson(route, fdmStatusFixture(fixture));
      return;
    }
    if (request.method() === "GET") {
      const readFixture = fdmViewportReadFixture(path);
      if (readFixture !== undefined) {
        await fulfillJson(route, readFixture);
        return;
      }
    }
    if (
      path === "/v2/sessions/current/visualization/client-acks" &&
      request.method() === "POST"
    ) {
      const ack = parseJsonBody(request);
      fixture.visualizationAcks.push(ack);
      await fulfillJson(route, {
        client_id: ack.client_id ?? "fixture-client",
        received_at_unix_ms: Date.now(),
        revision: ack.revision ?? fixture.visualizationState.revision,
        status: ack.status ?? "rendered",
        viewport_id: ack.viewport_id,
      });
      return;
    }
    if (path === "/v2/sessions/current/visualization/state") {
      if (request.method() === "PATCH") {
        const patch = parsePatchBody(request);
        fixture.visualizationState = applyPatch(fixture.visualizationState, patch);
        fixture.visualizationState.revision += 1;
        fixture.patchCount += 1;
        fixture.status.resources.visualization_state_revision =
          fixture.visualizationState.revision;
      }
      await fulfillJson(route, fixture.visualizationState);
      return;
    }
    if (path === "/v2/sessions/current/data/domain/meta") {
      await fulfillJson(route, fdmDomainMetaFixture());
      return;
    }
    if (path === "/v2/sessions/current/data/domain/fdm-multilayer-layout") {
      if (fixture.multilayerEnabled) {
        const layoutGate = fixture.multilayerLayoutGate;
        if (layoutGate) await layoutGate.promise;
        await fulfillJson(route, fdmMultilayerLayoutFixture({
          airboxAvailable: fixture.multilayerAirboxEnabled,
        }));
      } else {
        await fulfillEmpty(route, 204);
      }
      return;
    }
    if (path === fdmMultilayerActiveMaskPath(FDM_PARTIAL_LAYER_ID)) {
      if (fixture.multilayerEnabled) {
        await fulfillBinary(route, makeFdmMultilayerActiveMaskBuffer());
      } else {
        await fulfillEmpty(route, 404);
      }
      return;
    }
    if (path === "/v2/sessions/current/data/quantities") {
      await fulfillJson(route, fdmQuantityCatalogFixture());
      return;
    }
    if (path === "/v2/sessions/current/data/fields") {
      await fulfillJson(route, fdmFieldCatalogFixture());
      return;
    }
    if (path === "/v2/sessions/current/data/artifacts") {
      await fulfillJson(route, []);
      return;
    }
    if (path === "/v2/sessions/current/data/domain/topology") {
      await fulfillEmpty(route, 204);
      return;
    }
    if (path === "/v2/sessions/current/data/fdm-region-memberships") {
      await fulfillJson(route, fixture.fdmMembership);
      return;
    }
    if (
      path === FDM_MEMBERSHIP_ENDPOINT ||
      path.startsWith(FDM_MEMBERSHIP_ENDPOINT + "/")
    ) {
      await fulfillBinary(route, fixture.fdmMembershipBinary, 200, {
        "x-fullmag-grid-fingerprint": fixture.fdmMembership.grid_fingerprint,
        "x-fullmag-domain-generation-id": fixture.fdmMembership.domain_generation_id,
        "x-fullmag-region-membership-revision": String(fixture.fdmMembership.region_membership_revision),
      });
      return;
    }
    if (path.startsWith("/v2/sessions/current/data/fields/")) {
      const quantityId = decodeURIComponent(path.split("/")[6] ?? "m");
      const scopeKind = requestUrl.searchParams.get("scope_kind") ?? "full";
      const scopeId = requestUrl.searchParams.get("scope_id");
      const layer = fixture.multilayerEnabled && scopeKind === "layer"
        ? fdmMultilayerLayoutFixture().layers.find((entry) => entry.layer_id === scopeId)
        : null;
      const airboxScoped = fixture.multilayerAirboxEnabled &&
        scopeKind === "airbox" &&
        scopeId === "airbox";
      const objectScoped =
        scopeKind === "object" && scopeId === FDM_MEMORY_OBJECT_ID;
      if (layer || airboxScoped || objectScoped) {
        const carrierFingerprint = layer
          ? FDM_MULTILAYER_GRID_FINGERPRINT
          : airboxScoped
            ? FDM_MULTILAYER_AIRBOX_GRID_FINGERPRINT
            : fixture.fdmMembership.grid_fingerprint;
        const carrierRevision = layer
          ? FDM_MULTILAYER_LAYOUT_REVISION
          : airboxScoped
            ? 1
            : fixture.fdmMembership.mesh_revision;
        const etag = `"fdm-memory-${quantityId}-${scopeKind}-${scopeId}"`;
        fixture.scopedFieldResponses.push({
          carrierFingerprint,
          formatVersion: 3,
          quantityId,
          resourceKey: `${requestUrl.pathname}${requestUrl.search}`,
          scopeId,
          scopeKind,
        });
        if (objectScoped && request.headers()["if-none-match"] === etag) {
          await fulfillEmpty(route, 304, { etag });
          return;
        }

        const objectNodeIndices = objectScoped
          ? fdmObjectFieldNodeIndices(fixture)
          : null;
        const fieldDomain = layer
          ? {
              carrierFingerprint,
              carrierRevision,
              grid: FIELD_GRID,
              indexing: "full_domain",
              scopeId,
              scopeKind,
            }
          : airboxScoped
            ? {
                carrierFingerprint,
                carrierRevision,
                grid: FDM_MULTILAYER_AIRBOX_SHAPE,
                indexing: "explicit_node_indices",
                scopeId,
                scopeKind,
              }
            : {
                carrierFingerprint,
                carrierRevision,
                grid: [objectNodeIndices.length, 1, 1],
                indexing: "explicit_node_indices",
                nodeIndices: objectNodeIndices,
                scopeId,
                scopeKind,
              };
        const { buffer, headers } = objectScoped
          ? makeFdmObjectFieldVectorBuffer({
              domain: fieldDomain,
              fixture,
              quantityId,
            })
          : makeFdmMultilayerFieldVectorBuffer({
          domainGenerationId: "1",
          domain: fieldDomain,
          quantityId,
        });
        await fulfillBinary(route, buffer, 200, {
          ...headers,
          etag,
          "x-fullmag-domain-generation-id": "1",
          "x-fullmag-field-revision": "1",
          "x-fullmag-payload-state": "current",
          ...(objectScoped
            ? {
                "x-fullmag-grid-fingerprint": fixture.fdmMembership.grid_fingerprint,
                "x-fullmag-region-membership-revision": String(
                  fixture.fdmMembership.region_membership_revision,
                ),
                "x-fullmag-scope-id": FDM_MEMORY_OBJECT_ID,
                "x-fullmag-scope-kind": "object",
              }
            : {}),
          "x-fullmag-quantity-id": quantityId,
        });
        return;
      }
      const etag = `"fdm-memory-${quantityId}"`;
      if (request.headers()["if-none-match"] === etag) {
        await fulfillEmpty(route, 304, { etag });
        return;
      }
      await fulfillBinary(route, makeFdmFieldVectorBuffer(quantityId), 200, {
        etag,
        "x-fullmag-domain-generation-id": "1",
        "x-fullmag-encoding": "FMVP;version=2",
        "x-fullmag-component": "full",
        "x-fullmag-payload-state": "legacy_unverified",
        "x-fullmag-field-revision": "1",
        "x-fullmag-n-comp": "3",
        "x-fullmag-point-count": String(FIELD_GRID[0] * FIELD_GRID[1] * FIELD_GRID[2]),
        "x-fullmag-quantity-id": quantityId,
        "x-fullmag-value-count": String(FIELD_GRID[0] * FIELD_GRID[1] * FIELD_GRID[2] * 3),
      });
      return;
    }
    if (path === "/v2/sessions/current/model/scene") {
      await fulfillJson(
        route,
        fixture.multilayerEnabled
          ? fdmMultilayerSceneFixture(fixture.scene)
          : fixture.scene,
      );
      return;
    }
    if (path === "/v2/sessions/current/model/regions") {
      await fulfillJson(route, fixture.regions);
      return;
    }
    if (path === "/v2/sessions/current/model/universe") {
      await fulfillJson(route, {
        mesh_dirty: false,
        object_bounds_max: FDM_DOMAIN_BOUNDS_MAX,
        object_bounds_min: FDM_DOMAIN_BOUNDS_MIN,
        scene_revision: 1,
        study_universe_mesh: null,
        universe: null,
      });
      return;
    }
    if (path === "/v2/sessions/current/meshing/meshes/shared-domain/manifest") {
      await fulfillEmpty(route, 204);
      return;
    }

    await fulfillEmpty(route, 204);
  });
}

function fdmViewportReadFixture(path) {
  // Resource schemas require numeric fields even when telemetry is unavailable.
  // Their panels key on status and reason, so these required-field sentinels are
  // never presented as measured CPU/GPU or solver values.
  switch (path) {
    case "/v2/sessions/current/model/readiness": {
      const reason = "Static viewport fixture has no executable simulation study.";
      return {
        blockers: [reason],
        capabilities: {
          move: { available: false, reason },
          rotate: { available: false, reason },
          scale: { available: false, reason },
        },
        checks: [{ id: "study", label: "Study", state: "blocked", reason, target_resource: "model/study" }],
        ready_to_export: false,
        ready_to_run: false,
        scene_revision: 1,
      };
    }
    case "/v2/sessions/current/visualization/mode-compositions/active":
      return {
        artifact_revision: "",
        composition_id: "active",
        layers: [],
        lifecycle: {
          artifact_revision: 0,
          mesh_revision: 0,
          run_id: null,
          session_id: "fdm-memory-churn-fixture",
        },
        phase_clock: { master_rate_hz: 1, synchronized: true },
        revision: 0,
        run_id: "",
        schema_version: "mode-composition.v1",
        stage_id: "",
      };
    case "/v2/sessions/current/diagnostics/performance":
      return {
        attempt_id: null,
        collection_overhead_ns: null,
        elapsed_monotonic_ns: 0,
        first_step_index: null,
        gpu_scope: "whole_device",
        gpu_unavailable_reason: "GPU sampling is not part of the static FDM viewport fixture.",
        latest_evaluate_host_wall_ns: null,
        latest_rejected_attempts: null,
        latest_step_wall_ns: null,
        ownership_epoch: null,
        points: [],
        reason: "No solver run is executed by the static FDM viewport fixture.",
        revision: "fdm-memory-churn-fixture:0",
        rows_dropped: 0,
        run_id: null,
        sample_sequence: 0,
        state: "unavailable",
        step_id: null,
        step_index: null,
        task_id: null,
        unique_step_callback_records: 0,
      };
    case "/v2/sessions/current/diagnostics/engine-log":
      return {
        entries: [{
          level: "info",
          message: "Static FDM viewport fixture loaded; no solver run or mesh build was performed.",
          source: "fixture",
          timestamp_unix_ms: Date.now(),
        }],
        revision: 1,
        total: 1,
      };
    case "/v2/sessions/current/diagnostics/cpu":
      return {
        load_average_1m: null,
        load_average_5m: null,
        load_average_15m: null,
        logical_cpus: 0,
        memory_total_mb: 0,
        memory_used_mb: 0,
        model_name: null,
        process_cpu_percent: 0,
        process_rss_mb: 0,
        process_threads: 0,
        reason: "Host CPU sampling is not part of the static FDM viewport fixture.",
        sample_time_unix_ms: 0,
        status: "unavailable",
        utilization_cpu_percent: 0,
      };
    case "/v2/sessions/current/diagnostics/gpu":
      return {
        devices: [],
        reason: "Host GPU sampling is not part of the static FDM viewport fixture.",
        sample_time_unix_ms: 0,
        status: "unavailable",
      };
    case "/v2/sessions/current/diagnostics/solver-profile":
      return {
        aggregates: {
          average_demag_ns: 0,
          average_exchange_ns: 0,
          average_total_ns: 0,
          max_total_ns: 0,
          sample_count: 0,
        },
        artifact_refs: [],
        config: { enabled: false },
        latest_samples: [],
        revision: 1,
        state: "idle",
      };
    case "/v2/sessions/current/simulation/solver/status":
      return {
        algorithm: null,
        can_accept_commands: true,
        converged: null,
        dt_seconds: null,
        dt_suggested_seconds: null,
        error_estimate: null,
        integrator: null,
        is_busy: false,
        last_error: null,
        last_step_updated_at_unix_ms: null,
        max_error: null,
        max_rhs_norm_per_s: null,
        max_torque_Apm: null,
        max_torque_T: null,
        pseudo_time_seconds: null,
        rejected_attempts: null,
        relaxation_algorithm: null,
        revision: 1,
        run_id: null,
        runtime_state: "idle",
        runtime_status_code: "idle",
        runtime_status_kind: "idle",
        session_status: "ready",
        sim_time_seconds: null,
        stage_kind: null,
        step_index: null,
        warnings: [],
      };
    case "/v2/sessions/current/simulation/commands":
      return {
        accepted_count: 0,
        can_accept_commands: true,
        commands: [],
        completed_count: 0,
        dispatched_count: 0,
        failed_count: 0,
        pending_count: 0,
        rejected_count: 0,
        revision: 1,
        running_count: 0,
        runtime_controls: [{ enabled: true, kind: "solve", reason: null }],
      };
    case "/v2/sessions/current/meshing/builds/current":
      return {
        active_build: null,
        effective_airbox_target: null,
        effective_per_object_targets: null,
        geometry_realization_revision: 0,
        last_build_error: null,
        last_build_summary: null,
        mesh_pipeline_status: [],
        policy_diff: [],
        provenance: null,
        published_resources: null,
        resolved_policy: null,
        revision: 1,
        shared_domain_build_report: null,
        source_scene_revision: 1,
      };
    case "/v2/sessions/current/meshing/builds/latest-successful":
      return {
        effective_airbox_target: null,
        effective_per_object_targets: null,
        geometry_realization_revision: 0,
        last_build_error: null,
        last_success: null,
        revision: 1,
        source_scene_revision: 1,
      };
    case "/v2/sessions/current/meshing/builds":
      return { history: [], revision: 1 };
    case "/v2/sessions/current/model/geometry/diagnostics":
      return {
        backend_target: "fdm",
        diagnostics: [{
          blocks: [],
          code: "FIXTURE_NO_GEOMETRY_ISSUES_ASSERTED",
          geometry_path: null,
          id: "fdm-memory-churn-fixture",
          message: "Fixture only: no geometry issues are asserted by this static viewport audit.",
          object_id: null,
          severity: "info",
        }],
        scene_revision: 1,
        status: "fixture",
      };
    default:
      return undefined;
  }
}

async function setGlobalQuantity(
  page,
  fixture,
  requests,
  quantityId,
  { allowExistingFieldRequest = false, requireFieldRequest = false } = {},
) {
  const previousFieldRequestCount = countFieldRequests(requests, quantityId);
  const usedExistingFieldRequest =
    allowExistingFieldRequest && previousFieldRequestCount > 0;
  if (currentFixtureQuantity(fixture) === quantityId) {
    if (requireFieldRequest) {
      await waitForFieldRequest(requests, quantityId, {
        afterCount: allowExistingFieldRequest
          ? undefined
          : previousFieldRequestCount,
      });
    }
    return {
      fieldRequestCount: countFieldRequests(requests, quantityId),
      usedExistingFieldRequest,
    };
  }

  await setAuditStep(page, `quantity:${quantityId}:audit-hook`);
  await page.evaluate(async (expected) => {
    const hook = window.__FULLMAG_CONTROL_ROOM_AUDIT__;
    if (!hook) {
      throw new Error("Fullmag browser audit hook is not installed.");
    }
    await hook.setGlobalQuantity(expected);
  }, quantityId);
  await setAuditStep(page, `quantity:${quantityId}:wait-patch`);
  await waitForCondition(
    () => currentFixtureQuantity(fixture) === quantityId,
    5_000,
    `Timed out waiting for visualization PATCH to persist quantity ${quantityId}.`,
  );
  if (requireFieldRequest) {
    await setAuditStep(page, `quantity:${quantityId}:wait-field-request`);
    await waitForFieldRequest(requests, quantityId, {
      afterCount: allowExistingFieldRequest
        ? undefined
        : previousFieldRequestCount,
    });
  }
  return {
    fieldRequestCount: countFieldRequests(requests, quantityId),
    usedExistingFieldRequest,
  };
}

async function waitForFieldRequest(
  requests,
  quantityId,
  { afterCount = undefined } = {},
) {
  await waitForCondition(
    () => {
      const count = countFieldRequests(requests, quantityId);
      return afterCount === undefined ? count > 0 : count > afterCount;
    },
    15_000,
    `Timed out waiting for field vector request ${quantityId}.`,
  );
}

function countFieldRequests(requests, quantityId) {
  const expected = fieldVectorRequest(quantityId);
  return requests.filter((request) => request === expected).length;
}

function countFixtureRequests(requests, path) {
  return requests.filter((request) => request.endsWith(` ${path}`)).length;
}

function fieldVectorRequest(quantityId) {
  return `GET /v2/sessions/current/data/fields/${encodeURIComponent(quantityId)}/samples/vector`;
}

function fdmMultilayerActiveMaskPath(layerId) {
  return `/v2/sessions/current/data/domain/fdm-multilayer-layers/${encodeURIComponent(layerId)}/active-mask`;
}

async function reportAuditFailure(
  page,
  fixture,
  {
    coldBaseline,
    coldWarmup,
    first2DLayout,
    final2DLayout,
    errors,
    fieldRequests,
    fixtureRequests,
    gpuCheckpoints,
    steadyWarmup,
    topologyRequests,
  },
) {
  const snapshot = await page
    .evaluate(() => {
      const hud = Array.from(
        document.querySelectorAll(".fm-viewport-3d__hud span"),
      ).map((node) => node.textContent?.trim() ?? "");
      const renderDiagnostics = document.querySelector(
        '[role="dialog"][aria-label="Render diagnostics"]',
      )?.textContent ?? null;
      const menuItems = Array.from(
        document.querySelectorAll('[role="menuitemradio"]'),
      ).map((node) => ({
        box: (() => {
          const rect = node.getBoundingClientRect();
          return {
            height: rect.height,
            width: rect.width,
            x: rect.x,
            y: rect.y,
          };
        })(),
        checked: node.getAttribute("aria-checked"),
        disabled: node.getAttribute("aria-disabled"),
        text: node.textContent?.trim() ?? "",
      }));
      const actionIds = Array.from(document.querySelectorAll("[data-action-id]"))
        .map((node) => ({
          box: (() => {
            const rect = node.getBoundingClientRect();
            return {
              height: rect.height,
              width: rect.width,
              x: rect.x,
              y: rect.y,
            };
          })(),
          id: node.getAttribute("data-action-id"),
          text: node.textContent?.trim() ?? "",
        }))
        .slice(0, 80);
      return {
        actionIds,
        auditEvents: window.__FM_VIEWPORT_AUDIT_EVENTS__ ?? [],
        auditStep: window.__FM_VIEWPORT_AUDIT_STEP__ ?? null,
        hud,
        renderDiagnostics,
        menuItems,
        url: window.location.href,
      };
    })
    .catch((innerError) => ({
      error: innerError instanceof Error ? innerError.message : String(innerError),
    }));
  console.error(
    "Viewport 3D memory-churn audit failure context:",
    JSON.stringify(
      {
        browser: snapshot,
        errors: errors.slice(-10),
        fieldRequests: fieldRequests.slice(-10),
        fixtureRequests: fixtureRequests.slice(-20),
        topologyRequests: topologyRequests.slice(-10),
        coldBaseline,
        coldWarmup,
        first2DLayout,
        final2DLayout,
        gpuCheckpoints,
        steadyWarmup,
        visualizationAckIdentity: fixture.visualizationIdentity,
        visualizationAckSummary: summarizeVisualizationAcks(
          fixture.visualizationAcks,
        ),
        visualizationState: fixture.visualizationState,
      },
      null,
      2,
    ),
  );
}

async function setAuditStep(page, step) {
  await page.evaluate((nextStep) => {
    window.__FM_VIEWPORT_AUDIT_STEP__ = nextStep;
  }, step);
}

async function waitForCondition(check, timeoutMs, message) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (await check()) return;
    await sleep(50);
  }
  throw new Error(message);
}

function createDeferred() {
  let resolve;
  const promise = new Promise((accept) => {
    resolve = accept;
  });
  return { promise, resolve };
}

async function waitForCanvasReady(canvas) {
  await canvas.evaluate((node) =>
    new Promise((resolve) => {
      const deadline = performance.now() + 5_000;
      const tick = () => {
        const rect = node.getBoundingClientRect();
        if ((rect.width > 0 && rect.height > 0) || performance.now() > deadline) {
          resolve(undefined);
          return;
        }
        requestAnimationFrame(tick);
      };
      tick();
    }),
  );
}

async function waitForComparable2DViewport(
  page,
  label,
  { expectedCompanionModuleId = null } = {},
) {
  const selector = 'section.fm-viewport-tabs[data-slot-id="viewport-main"]';
  let lastObservedState = null;
  try {
    await waitForCondition(
      async () => {
        lastObservedState = await page.evaluate((hostSelector) => {
          const hosts = document.querySelectorAll(hostSelector);
          const host = hosts[0];
          if (!host) return { hostCount: 0 };
          return {
            hostCount: hosts.length,
            activeModuleId: host.getAttribute("data-active-module-id"),
            companionModuleId: host.getAttribute("data-companion-module-id"),
            fieldMapCount: host.querySelectorAll(".fm-field-map").length,
            suspenseFallbackCount: host.querySelectorAll(".fm-slot__loading").length,
            errorText: [...host.querySelectorAll(".fm-slot__error")]
              .map((node) => node.textContent ?? "").join(" ").slice(0, 1000),
            statusText: host.querySelector('.fm-field-map[role="status"], .fm-field-map[role="alert"], .fm-field-map [role="status"], .fm-field-map [role="alert"]')
              ?.textContent?.slice(0, 500) ?? null,
          };
        }, selector);
        return (
          lastObservedState.hostCount === 1 &&
          lastObservedState.activeModuleId === "field-map" &&
          lastObservedState.companionModuleId === expectedCompanionModuleId &&
          lastObservedState.fieldMapCount === 1 &&
          lastObservedState.suspenseFallbackCount === 0 &&
          lastObservedState.errorText === ""
        );
      },
      VIEWPORT_2D_MOUNT_TIMEOUT_MS,
      `${label} did not reach the expected mounted field-map layout.`,
    );
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    throw new Error(
      `${message} Last 2D layout=${JSON.stringify(lastObservedState)}.`,
      { cause: error },
    );
  }
  return lastObservedState;
}

function assertComparable2DViewportLayout(first, final) {
  const comparableKeys = [
    "hostCount",
    "activeModuleId",
    "companionModuleId",
    "fieldMapCount",
    "suspenseFallbackCount",
  ];
  const changed = Object.fromEntries(
    comparableKeys
      .map((key) => [key, { first: first[key], final: final[key] }])
      .filter(([, values]) => values.first !== values.final),
  );
  if (Object.keys(changed).length > 0) {
    throw new Error(
      "2D viewport layout changed between unmount baselines: " +
        JSON.stringify(changed) +
        ".",
    );
  }
}

async function waitForDiagnostics(viewport) {
  const page = viewport.page();
  // Render diagnostics is portalled from the View layers popover.
  const details = page.getByRole("dialog", { name: "Render diagnostics", exact: true });
  if (!(await details.isVisible())) {
    const layers = page.getByRole("dialog", { name: "View layers", exact: true });
    if (!(await layers.isVisible())) {
      await viewport.getByRole("button", { name: "Layers", exact: true }).click();
      await layers.waitFor({ state: "visible", timeout: 15_000 });
    }
    const trigger = layers.getByRole("button", { name: "Render details", exact: true });
    if (await trigger.getAttribute("aria-expanded") !== "true") {
      await trigger.click();
    }
  }
  await details.waitFor({ state: "visible", timeout: 15_000 });
  await waitForCondition(
    async () => (await details.textContent())?.includes("geo:"),
    15_000,
    "Timed out waiting for viewport render diagnostics.",
  );
  return details;
}

async function readDiagnostics(viewport) {
  // Toolbar interactions and viewport remounts may dismiss the popover.
  const details = await waitForDiagnostics(viewport);
  const value = await details.textContent() ?? "";
  return {
    cacheBytes: parseCacheBytes(readDiagnosticToken(value, "cache")),
    frames: Number(readDiagnosticToken(value, "frames") ?? 0),
    geo: Number(readDiagnosticToken(value, "geo") ?? 0),
    raw: value,
  };
}

async function readJsHeapBytes(cdp) {
  await cdp.send("HeapProfiler.collectGarbage").catch(() => undefined);
  const result = await cdp.send("Performance.getMetrics");
  const metric = result.metrics.find((entry) => entry.name === "JSHeapUsedSize");
  if (!metric || !Number.isFinite(metric.value)) {
    throw new Error("Chromium did not expose JSHeapUsedSize.");
  }
  return Number(metric.value);
}

function readDiagnosticToken(value, key) {
  const match = value.match(new RegExp(`(?:^|\\s)${key}:([^\\s]+)`));
  return match?.[1] ?? null;
}

function parseCacheBytes(value) {
  if (!value) return 0;
  const match = value.match(/^([0-9]+)(B|KB|MB)$/);
  if (!match) return 0;
  const amount = Number(match[1]);
  if (!Number.isFinite(amount)) return 0;
  if (match[2] === "MB") return amount * 1024 * 1024;
  if (match[2] === "KB") return amount * 1024;
  return amount;
}

function formatBytes(value) {
  const amount = Math.max(0, Math.round(Number(value)));
  if (amount >= 1024 * 1024) return `${(amount / (1024 * 1024)).toFixed(1)}MB`;
  if (amount >= 1024) return `${(amount / 1024).toFixed(1)}KB`;
  return `${amount}B`;
}

function auditLog(...parts) {
  console.log("[viewport-memory-audit]", ...parts);
}

function withTimeout(promise, timeoutMs, message) {
  let timeoutId;
  const timeout = new Promise((_, reject) => {
    timeoutId = setTimeout(() => reject(new Error(message)), timeoutMs);
  });
  return Promise.race([promise, timeout]).finally(() => {
    clearTimeout(timeoutId);
  });
}

function sleep(timeoutMs) {
  return new Promise((resolve) => setTimeout(resolve, timeoutMs));
}

function applyPatch(state, patch) {
  return mergeRecords(state, patch ?? {});
}

function parseJsonBody(request) {
  try {
    const value = request.postDataJSON();
    return isPlainObject(value) ? value : {};
  } catch {
    return {};
  }
}

function parsePatchBody(request) {
  return parseJsonBody(request);
}

function mergeRecords(current, patch) {
  const output = { ...current };
  for (const [key, value] of Object.entries(patch)) {
    const previous = output[key];
    output[key] =
      isPlainObject(previous) && isPlainObject(value)
        ? mergeRecords(previous, value)
        : value;
  }
  return output;
}

function isPlainObject(value) {
  return (
    typeof value === "object" &&
    value !== null &&
    !Array.isArray(value)
  );
}

async function fulfillJson(route, body, status = 200) {
  await route.fulfill({
    body: JSON.stringify(body),
    headers: fixtureHeaders({ "content-type": "application/json" }),
    status,
  });
}

async function fulfillBinary(route, arrayBuffer, status = 200, extra = {}) {
  await route.fulfill({
    body: Buffer.from(arrayBuffer),
    headers: fixtureHeaders({
      "content-type": "application/octet-stream",
      ...extra,
    }),
    status,
  });
}

async function fulfillEmpty(route, status = 204, extra = {}) {
  await route.fulfill({
    body: "",
    headers: fixtureHeaders(extra),
    status,
  });
}

function fixtureHeaders(extra = {}) {
  return {
    "access-control-allow-headers": "*",
    "access-control-allow-methods": "GET,POST,PATCH,PUT,DELETE,OPTIONS",
    "access-control-allow-origin": "*",
    "access-control-expose-headers":
      "x-api-contract-version,etag,x-request-id,x-fullmag-grid-fingerprint,x-fullmag-region-membership-revision,x-fullmag-domain-generation-id,x-fullmag-encoding,x-fullmag-component,x-fullmag-payload-state,x-fullmag-field-revision,x-fullmag-n-comp,x-fullmag-point-count,x-fullmag-quantity-id,x-fullmag-value-count,x-fullmag-field-indexing,x-fullmag-mesh-topology-hash,x-fullmag-mesh-topology-revision,x-fullmag-node-index-count,x-fullmag-scope-kind,x-fullmag-scope-id",
    "x-api-contract-version": "1.0.0",
    ...extra,
  };
}

function createFdmFixture() {
  const visualizationState = fdmVisualizationStateFixture();
  const scene = fdmSceneFixture();
  const regions = fdmRegionsFixture();
  const fdmMembership = fdmMembershipFixture();
  const fixture = {
    fdmMembership,
    fdmMembershipBinary: fdmMembershipBuffer(),
    patchCount: 0,
    regions,
    scene,
    status: fdmStatusFixture({ visualizationState }),
    visualizationIdentity: { clientId: null, viewportId: null },
    visualizationAcks: [],
    visualizationState,
    multilayerEnabled: false,
    multilayerAirboxEnabled: false,
    multilayerLayoutGate: null,
    scopedFieldResponses: [],
  };
  validateFdmMemoryFixture(fixture);
  return fixture;
}

function fdmMemorySupportBounds() {
  const { xStart, xEnd, yStart, yEnd, zStart, zEnd } = FDM_MEMORY_SUPPORT_RANGE;
  const starts = [xStart, yStart, zStart];
  const ends = [xEnd, yEnd, zEnd];
  return {
    max: ends.map(
      (cell, axis) => FDM_DOMAIN_ORIGIN[axis] + cell * FDM_DOMAIN_SPACING[axis],
    ),
    min: starts.map(
      (cell, axis) => FDM_DOMAIN_ORIGIN[axis] + cell * FDM_DOMAIN_SPACING[axis],
    ),
  };
}

function fdmSceneFixture() {
  const support = fdmMemorySupportBounds();
  const size = support.max.map((value, axis) => value - support.min[axis]);
  const center = support.max.map(
    (value, axis) => (value + support.min[axis]) / 2,
  );
  return {
    objects: [
      {
        geometry: { geometry_params: { size }, kind: "box" },
        id: FDM_MEMORY_OBJECT_ID,
        magnetization_ref: "fixture-magnetization",
        regions: [
          {
            enabled: true,
            frame: "object",
            name: "Core",
            region_id: FDM_MEMORY_REGION_ID,
            shape: { center: [0, 0, 0], kind: "box", size },
          },
        ],
        transform: { translation: center },
        visible: true,
      },
    ],
    revision: 1,
    schema_version: 2,
  };
}

function fdmMultilayerSceneFixture(scene) {
  // A published native layer must have an authored magnetic owner.
  const owners = fdmMultilayerLayoutFixture().layers.map((layer) => {
    const size = layer.native_grid.map(
      (count, axis) => count * layer.native_cell_size[axis],
    );
    return {
      geometry: { geometry_params: { size }, kind: "box" },
      id: layer.object_id,
      magnetization_ref: "fixture-magnetization",
      name: layer.magnet_name,
      transform: {
        translation: layer.native_origin.map((origin, axis) => origin + size[axis] / 2),
      },
      visible: true,
    };
  });
  return {
    ...scene,
    magnetization_assets: [{
      id: "fixture-magnetization",
      kind: "preset_texture",
      preset_kind: "uniform",
      preset_params: { direction: [1, 0, 0] },
      preset_version: 1,
    }],
    objects: [...scene.objects, ...owners],
  };
}

function fdmRegionsFixture() {
  const support = fdmMemorySupportBounds();
  return {
    geometry_realization_revision: 1,
    region_membership_revision: 1,
    region_topology_revision: 1,
    regions: [
      {
        bounds_max: support.max,
        bounds_min: support.min,
        enabled: true,
        frame: "object",
        interaction_refs: [],
        material_ref: "fixture-material",
        mesh_part_ids: [],
        name: "Core",
        owner_object_id: FDM_MEMORY_OBJECT_ID,
        region_id: FDM_MEMORY_REGION_ID,
        source: "authored_object_region",
        source_body_ids: [],
        source_object_ids: [FDM_MEMORY_OBJECT_ID],
      },
    ],
    scene_revision: 1,
  };
}

function fdmMembershipFixture() {
  const support = fdmMemorySupportBounds();
  const regionLegend = [
    {
      numeric_id: 1,
      object_id: FDM_MEMORY_OBJECT_ID,
      priority: 0,
      region_id: FDM_MEMORY_REGION_ID,
    },
  ];
  return {
    binary_path: FDM_MEMBERSHIP_BINARY_PATH,
    cell_count: FIELD_GRID[0] * FIELD_GRID[1] * FIELD_GRID[2],
    cell_m: FDM_DOMAIN_SPACING,
    counts: FIELD_GRID,
    domain_generation_id: "1",
    encoding: "FMRM:u32_membership_le",
    freshness: "current",
    grid_fingerprint: FDM_GRID_FINGERPRINT,
    magnetic_support: {
      active_cell_count:
        (FDM_MEMORY_SUPPORT_RANGE.xEnd - FDM_MEMORY_SUPPORT_RANGE.xStart) *
        (FDM_MEMORY_SUPPORT_RANGE.yEnd - FDM_MEMORY_SUPPORT_RANGE.yStart) *
        (FDM_MEMORY_SUPPORT_RANGE.zEnd - FDM_MEMORY_SUPPORT_RANGE.zStart),
      active_unassigned_cell_count: 0,
      bounds_max_m: support.max,
      bounds_min_m: support.min,
      grid_fingerprint: FDM_GRID_FINGERPRINT,
      inactive_cell_count:
        FIELD_GRID[0] * FIELD_GRID[1] * FIELD_GRID[2] -
        (FDM_MEMORY_SUPPORT_RANGE.xEnd - FDM_MEMORY_SUPPORT_RANGE.xStart) *
          (FDM_MEMORY_SUPPORT_RANGE.yEnd - FDM_MEMORY_SUPPORT_RANGE.yStart) *
          (FDM_MEMORY_SUPPORT_RANGE.zEnd - FDM_MEMORY_SUPPORT_RANGE.zStart),
      semantic_role: "magnetic-support",
    },
    mesh_revision: 1,
    object_ids: [FDM_MEMORY_OBJECT_ID],
    origin_m: FDM_DOMAIN_ORIGIN,
    region_legend: regionLegend,
    region_legend_fingerprint: `sha256:${createHash("sha256")
      .update(
        JSON.stringify(
          regionLegend.map(({ numeric_id, object_id, region_id, priority }) => ({
            numeric_id,
            object_id,
            region_id,
            priority,
          })),
        ),
      )
      .digest("hex")}`,
    region_membership_revision: 1,
    schema_version: "fdm_region_membership.v2",
  };
}

function validateFdmMemoryFixture(fixture) {
  const object = fixture.scene.objects.find((entry) => entry.id === FDM_MEMORY_OBJECT_ID);
  if (!object?.magnetization_ref) {
    throw new Error("FDM memory fixture requires authored magnetization for its magnetic field requests.");
  }
  const descriptor = fixture.fdmMembership;
  const support = descriptor.magnetic_support;
  const expectedCellCount = FIELD_GRID.reduce(
    (product, count) => product * count,
    1,
  );
  const expectedActiveCellCount =
    (FDM_MEMORY_SUPPORT_RANGE.xEnd - FDM_MEMORY_SUPPORT_RANGE.xStart) *
    (FDM_MEMORY_SUPPORT_RANGE.yEnd - FDM_MEMORY_SUPPORT_RANGE.yStart) *
    (FDM_MEMORY_SUPPORT_RANGE.zEnd - FDM_MEMORY_SUPPORT_RANGE.zStart);
  const expectedInactiveCellCount = expectedCellCount - expectedActiveCellCount;
  const fingerprint = normalizeFixtureFingerprint(descriptor.grid_fingerprint);
  if (
    descriptor.binary_path !== FDM_MEMBERSHIP_BINARY_PATH ||
    !fingerprint ||
    !sameNumberArray(descriptor.counts, FIELD_GRID) ||
    descriptor.cell_count !== expectedCellCount ||
    descriptor.domain_generation_id !== "1" ||
    !sameNumberArray(descriptor.origin_m, FDM_DOMAIN_ORIGIN) ||
    !sameNumberArray(descriptor.cell_m, FDM_DOMAIN_SPACING) ||
    !support ||
    support.grid_fingerprint !== descriptor.grid_fingerprint ||
    support.active_cell_count !== expectedActiveCellCount ||
    support.inactive_cell_count !== expectedInactiveCellCount ||
    support.active_unassigned_cell_count !== 0
  ) {
    throw new Error("FDM memory fixture descriptor is not coherent with its grid.");
  }
  const expectedBinaryLength =
    FDM_FMRM_HEADER_BYTES + expectedCellCount * FDM_FMRM_WORD_BYTES;
  if (
    !(fixture.fdmMembershipBinary instanceof ArrayBuffer) ||
    fixture.fdmMembershipBinary.byteLength !== expectedBinaryLength
  ) {
    throw new Error("FDM memory fixture FMRM length is not coherent with its grid.");
  }
  const view = new DataView(fixture.fdmMembershipBinary);
  const magic = String.fromCharCode(
    view.getUint8(0),
    view.getUint8(1),
    view.getUint8(2),
    view.getUint8(3),
  );
  if (
    magic !== "FMRM" ||
    view.getUint8(4) !== 2 ||
    view.getUint8(5) !== 2 ||
    !sameNumberArray(
      [view.getUint32(8, true), view.getUint32(12, true), view.getUint32(16, true)],
      FIELD_GRID,
    ) ||
    view.getUint32(20, true) !== expectedCellCount ||
    view.getUint32(24, true) !== descriptor.region_legend.length ||
    readHexBytes(view, 28, 32) !== fingerprint
  ) {
    throw new Error("FDM memory fixture FMRM header is not coherent with its descriptor.");
  }
}

function fdmStatusFixture(fixture) {
  const revision = fixture.visualizationState?.revision ?? 1;
  const quantityId =
    fixture.visualizationState?.quantity?.active_quantity_id ??
    fixture.visualizationState?.active_quantity_id ??
    "m";
  return {
    api_contract_version: "1.0.0",
    capabilities: {
      algorithms_available: [],
      binary_fields: true,
      cell_fields: true,
      eigen_modes: false,
      explicit_topology: false,
      gpu_telemetry: false,
      node_fields: false,
      preview_2d: false,
      preview_3d: true,
      scalar_history: false,
      structured_grid: true,
    },
    display: {
      active_quantity_id: quantityId,
      auto_contrast: true,
      colormap: "viridis",
      contrast_max: null,
      contrast_min: null,
      field_component: "magnitude",
      max_points: 120000,
      slice_layer: 0,
      slice_mode: "xy",
      vector_density: 2,
      vector_glyphs: true,
      view_mode: "3d",
      x_chosen_size: 1,
      y_chosen_size: 1,
    },
    domain: {
      cell_count: FIELD_GRID[0] * FIELD_GRID[1] * FIELD_GRID[2],
      discretization: "fdm",
      generation_id: "1",
    },
    energies: {},
    lifecycle: {
      commandability: "allowed",
      connectivity: "connected",
      session_resource: "active",
      solver: "idle",
    },
    metrics: {
      steps_per_second: null,
      total_steps: 0,
      uptime_seconds: 0,
    },
    resources: {
      artifact_revision: 0,
      artifacts_revision: 0,
      command_completion_revision: 0,
      commands_revision: 0,
      display_revision: revision,
      domain_generation_id: "1",
      engine_log_revision: 0,
      field_catalog_revision: 1,
      field_revision: 1,
      fields_revision: 1,
      mesh_build_revision: 0,
      mesh_revision: 0,
      scalars_revision: 0,
      scene_revision: 1,
      simulation_preparation_revision: 0,
      slice_revision: 0,
      stages_revision: 0,
      topology_revision: 0,
      visualization_state_revision: revision,
      workspace_revision: 0,
    },
    run: null,
    runtime_bundle_version: "memory-churn-fixture",
    session: {
      created_at: "0",
      name: "fdm-memory-churn-fixture",
      request_scope_epoch: "fdm-memory-churn-fixture-scope@0",
      session_epoch: "fdm-memory-churn-fixture@0",
      session_id: "fdm-memory-churn-fixture",
      workspace_root: "/tmp/fullmag-fdm-memory-fixture",
    },
    solver: {
      state: "idle",
    },
  };
}

function fdmDomainMetaFixture() {
  return {
    bounds: {
      max: FDM_DOMAIN_BOUNDS_MAX,
      min: FDM_DOMAIN_BOUNDS_MIN,
    },
    coordinate_system: "cartesian",
    counts: { cells: FIELD_GRID[0] * FIELD_GRID[1] * FIELD_GRID[2] },
    dimension: 3,
    discretization: "fdm",
    domain_id: "fdm-memory-churn-domain",
    generation_id: "1",
    grid: {
      origin: FDM_DOMAIN_ORIGIN,
      shape: FIELD_GRID,
      spacing: FDM_DOMAIN_SPACING,
    },
    units: { length: "m" },
  };
}

function fdmMembershipBuffer() {
  const [nx, ny, nz] = FIELD_GRID;
  const cellCount = nx * ny * nz;
  const buffer = new ArrayBuffer(
    FDM_FMRM_HEADER_BYTES + cellCount * FDM_FMRM_WORD_BYTES,
  );
  const view = new DataView(buffer);
  for (const [index, code] of [..."FMRM"].entries()) {
    view.setUint8(index, code.charCodeAt(0));
  }
  view.setUint8(4, 2);
  view.setUint8(5, 2);
  view.setUint32(8, nx, true);
  view.setUint32(12, ny, true);
  view.setUint32(16, nz, true);
  view.setUint32(20, cellCount, true);
  view.setUint32(24, 1, true);
  writeHexBytes(view, 28, FDM_GRID_FINGERPRINT);
  const { xStart, xEnd, yStart, yEnd, zStart, zEnd } = FDM_MEMORY_SUPPORT_RANGE;
  for (let z = 0; z < nz; z += 1) {
    for (let y = 0; y < ny; y += 1) {
      for (let x = 0; x < nx; x += 1) {
        const index = x + nx * (y + ny * z);
        const insideSupport =
          x >= xStart &&
          x < xEnd &&
          y >= yStart &&
          y < yEnd &&
          z >= zStart &&
          z < zEnd;
        view.setUint32(
          FDM_FMRM_HEADER_BYTES + index * FDM_FMRM_WORD_BYTES,
          insideSupport ? 1 : FDM_FMRM_INACTIVE_REGION_ID,
          true,
        );
      }
    }
  }
  return buffer;
}

function fdmMultilayerLayoutFixture({ airboxAvailable = false } = {}) {
  const totalCells = FIELD_GRID[0] * FIELD_GRID[1] * FIELD_GRID[2];
  const nativeCellSize = [1.25e-8, 1.25e-8, 5e-8];
  const nativeGridFingerprint = `sha256:${FDM_MULTILAYER_GRID_FINGERPRINT}`;
  const airbox = airboxAvailable
    ? {
        carrier_available: true,
        carrier_fingerprint: `sha256:${FDM_MULTILAYER_AIRBOX_GRID_FINGERPRINT}`,
        carrier_revision: 1,
        cell_size_m: FDM_MULTILAYER_AIRBOX_CELL_SIZE,
        cells: FDM_MULTILAYER_AIRBOX_SHAPE,
        h_demag_available: true,
        h_eff_available: false,
        h_eff_unavailable_reason: "fixture_quantity_not_materialized",
        origin_m: FDM_MULTILAYER_AIRBOX_ORIGIN,
        sample_count: FDM_MULTILAYER_AIRBOX_CELL_COUNT,
        source_grid_fingerprints: [nativeGridFingerprint, nativeGridFingerprint],
        source_policy: "target_only",
        target_only: true,
        value_count: FDM_MULTILAYER_AIRBOX_CELL_COUNT * 3,
      }
    : {
        carrier_available: false,
        h_demag_available: false,
        h_eff_available: false,
      };
  return {
    airbox,
    available: true,
    backend: "fdm_multilayer",
    common_transform_layout: {
      cell_size: nativeCellSize,
      fft_shape: [48, 32, 4],
      is_physical_mesh: false,
      origin: [-6e-7, -4e-7, -1e-7],
      provenance: "audit-fixture;fft-scratch-only",
      shape: FIELD_GRID,
    },
    domain_generation_id: "1",
    execution_revision: 1,
    layers: [
      {
        active_cell_count: totalCells,
        active_mask_present: false,
        convolution_cell_size: nativeCellSize,
        convolution_grid: [48, 32, 4],
        inactive_cell_count: 0,
        layer_id: FDM_DENSE_LAYER_ID,
        magnet_name: "dense",
        native_cell_size: nativeCellSize,
        native_grid: FIELD_GRID,
        native_grid_fingerprint: nativeGridFingerprint,
        native_origin: [-6e-7, -4e-7, -1.5e-7],
        object_id: "object:dense",
        transfer_kind: "push_pull",
      },
      {
        active_cell_count: totalCells - FDM_PARTIAL_INACTIVE_CELL_INDICES.length,
        active_mask_hash: `sha256:${FDM_PARTIAL_MASK_HASH}`,
        active_mask_present: true,
        convolution_cell_size: nativeCellSize,
        convolution_grid: [48, 32, 4],
        inactive_cell_count: FDM_PARTIAL_INACTIVE_CELL_INDICES.length,
        layer_id: FDM_PARTIAL_LAYER_ID,
        magnet_name: "partial",
        mask_provenance: "execution_plan.layers.native_active_mask",
        mask_ref: fdmMultilayerActiveMaskPath(FDM_PARTIAL_LAYER_ID),
        native_cell_size: nativeCellSize,
        native_grid: FIELD_GRID,
        native_grid_fingerprint: nativeGridFingerprint,
        native_origin: [-6e-7, -4e-7, 5e-8],
        object_id: "object:partial",
        transfer_kind: "push_pull",
      },
    ],
    layout_fingerprint: "sha256:fdm-memory-churn-multilayer-layout",
    layout_revision: FDM_MULTILAYER_LAYOUT_REVISION,
    observation_revision: 1,
    requested_mode: "auto",
    resolved_mode: "three_d",
    schema_version: "fdm-multilayer-layout.v1",
    strategy: "multilayer_convolution",
  };
}

function makeFdmMultilayerActiveMaskBuffer() {
  const buffer = new ArrayBuffer(104 + FDM_PARTIAL_PACKED_MASK.byteLength);
  const view = new DataView(buffer);
  for (const [index, code] of [..."FMBM"].entries()) {
    view.setUint8(index, code.charCodeAt(0));
  }
  view.setUint8(4, 1);
  view.setUint8(5, 1);
  view.setUint32(8, FIELD_GRID[0], true);
  view.setUint32(12, FIELD_GRID[1], true);
  view.setUint32(16, FIELD_GRID[2], true);
  view.setUint32(20, FDM_PARTIAL_ACTIVE_MASK.length, true);
  view.setUint32(24, FDM_PARTIAL_PACKED_MASK.byteLength, true);
  view.setBigUint64(28, BigInt(FDM_MULTILAYER_LAYOUT_REVISION), true);
  writeHexBytes(view, 36, FDM_MULTILAYER_GRID_FINGERPRINT);
  writeHexBytes(view, 68, FDM_PARTIAL_MASK_HASH);
  new Uint8Array(buffer, 104).set(FDM_PARTIAL_PACKED_MASK);
  return buffer;
}

function createPartialActiveMask() {
  const activeMask = new Uint8Array(FIELD_GRID[0] * FIELD_GRID[1] * FIELD_GRID[2]);
  activeMask.fill(1);
  for (const cellIndex of FDM_PARTIAL_INACTIVE_CELL_INDICES) {
    activeMask[cellIndex] = 0;
  }
  return activeMask;
}

function packActiveMask(activeMask) {
  const packed = new Uint8Array(Math.ceil(activeMask.length / 8));
  for (let cellIndex = 0; cellIndex < activeMask.length; cellIndex += 1) {
    packed[cellIndex >> 3] |= (activeMask[cellIndex] ?? 0) << (cellIndex & 7);
  }
  return packed;
}

function writeHexBytes(view, offset, hex) {
  for (let index = 0; index < hex.length / 2; index += 1) {
    view.setUint8(
      offset + index,
      Number.parseInt(hex.slice(index * 2, index * 2 + 2), 16),
    );
  }
}

function readHexBytes(view, offset, byteLength) {
  let hex = "";
  for (let index = 0; index < byteLength; index += 1) {
    hex += view.getUint8(offset + index).toString(16).padStart(2, "0");
  }
  return hex;
}

function normalizeFixtureFingerprint(value) {
  const normalized = String(value ?? "").trim().replace(/^sha256:/i, "");
  return /^[0-9a-f]{64}$/i.test(normalized)
    ? normalized.toLowerCase()
    : null;
}

function fdmQuantityCatalogFixture() {
  return {
    schema_version: "1.0",
    quantities: WARM_QUANTITIES.map((id) => ({
      id,
      label: id,
      description: "FDM memory churn fixture field",
      domain: id === "m" || id === "H_ex" ? "magnetic_only" : "full_domain",
      shape: "vector_field",
      unit: id === "m" ? "1" : "A/m",
      n_comp: 3,
      location: "cell",
      normalization_hint: "none",
      interactive_preview: true,
      supports_preview_2d: true,
      supports_preview_3d: true,
      supports_history: false,
      supports_export: true,
      capability_state: "supported",
      solver_capability: "supported",
      requestable: true,
      renderable: true,
      materializable: true,
      materialization_state: "complete",
      publication_state: "interactive",
    })),
  };
}

function fdmFieldCatalogFixture() {
  return {
    domain_generation_id: "1",
    revision: 1,
    quantities: ["m", "H_eff", "H_demag", "H_ex"].map((quantityId) => ({
      available: true,
      components: 3,
      domain_generation_id: "1",
      field_revision: 1,
      kind: "vector",
      label: quantityId,
      location: "cell",
      materialization_wall_time_ns: 0,
      materialized_at_unix_ms: 0,
      quantity_id: quantityId,
      source_revision: 1,
      source_step: 0,
      stale_by_steps: 0,
      state: "complete",
      unit: "A/m",
    })),
  };
}

function fdmVisualizationStateFixture() {
  return {
    active_quantity_id: "m",
    auto_contrast: true,
    camera: {
      position: [1.4e-6, 1.0e-6, 8e-7],
      projection: "perspective",
      target: [0, 0, 0],
      up: [0, 0, 1],
    },
    clip: {
      enabled: false,
      normal_axis: "z",
      offset: 0,
    },
    colormap: "viridis",
    contrast_max: null,
    contrast_min: null,
    diagnostics: { warnings: [] },
    domains: {
      active_scope_id: null,
      active_scope_kind: "domain",
    },
    fdm: {
      x_chosen_size: 1,
      y_chosen_size: 1,
    },
    fem: {
      topology_mode: "surface",
      volume_edges_budget: 0,
    },
    field_component: "magnitude",
    layers: {
      bounds: { visible: true },
      points: { visible: false },
      quantity_overlay: { visible: true },
      surface: { opacity: 0.94, visible: true },
      vectors: { density: 2, domain: "full_domain", visible: true },
      wireframe: { visible: true },
    },
    max_points: 120000,
    overrides: [],
    quantity: {
      active_quantity_id: "m",
      auto_contrast: true,
      colormap: "viridis",
      contrast_max: null,
      contrast_min: null,
      field_component: "magnitude",
    },
    revision: 1,
    sampling: {
      max_glyphs: 192,
      max_points: 120000,
    },
    schema_version: 1,
    slice: {
      layer: 0,
      mode: "xy",
    },
    slice_layer: 0,
    slice_mode: "xy",
    trim: {
      enabled: false,
      max: [1, 1, 1],
      min: [0, 0, 0],
    },
    vector_density: 2,
    vector_glyphs: true,
    vector_style: {
      alpha: 1,
      color_mode: "orientation",
      ferromagnet_visibility: "ghost",
      length_scale: 1,
      mono_color: "#89b4fa",
      thickness: 1.4,
    },
    view_mode: "3d",
    x_chosen_size: 1,
    y_chosen_size: 1,
  };
}

function fdmColdVectorOnlyVisualizationStateFixture(targetKind) {
  const state = fdmVisualizationStateFixture();
  state.layers.surface.visible = false;
  state.layers.points.visible = false;
  state.layers.vectors.visible = false;
  state.layers.wireframe.visible = false;
  state.layers.airbox = {
    points: { visible: false },
    surface: { opacity: 0.28, visible: false },
    vectors: { density: 2, domain: "airbox_only", visible: targetKind === "airbox" },
    visible: targetKind === "airbox",
    wireframe: { visible: false },
  };
  state.sampling.max_glyphs = 128;
  state.overrides = [
    ...[FDM_DENSE_LAYER_ID, FDM_PARTIAL_LAYER_ID].map((layerId) => ({
      display: {
        geometry_scope: "full",
        points: { visible: false },
        surface: { visible: false },
        vectors: { density: 2, visible: targetKind === "native" && layerId === FDM_PARTIAL_LAYER_ID },
        visible: targetKind === "native" && layerId === FDM_PARTIAL_LAYER_ID,
        wireframe: { visible: false },
      },
      quantity: { active_quantity_id: "m" },
      scope: "fdm_native_layer",
      scope_id: `fdm-native-layer:${encodeURIComponent(layerId)}`,
      style: { vector_budget: 128 },
    })),
    {
      display: {
        geometry_scope: "full",
        points: { visible: false },
        surface: { visible: false },
        vectors: { density: 2, visible: targetKind === "airbox" },
        visible: targetKind === "airbox",
        wireframe: { visible: false },
      },
      quantity: { active_quantity_id: "H_demag" },
      scope: "airbox",
      scope_id: "airbox",
      style: { vector_budget: 128 },
    },
  ];
  state.quantity.active_quantity_id = targetKind === "airbox" ? "H_demag" : "m";
  state.active_quantity_id = state.quantity.active_quantity_id;
  state.revision = 1;
  return state;
}

function makeFdmFieldVectorBuffer(quantityId) {
  const pointCount = FIELD_GRID[0] * FIELD_GRID[1] * FIELD_GRID[2];
  const valueCount = pointCount * 3;
  const buffer = new ArrayBuffer(
    48 + valueCount * Float64Array.BYTES_PER_ELEMENT,
  );
  const view = new DataView(buffer);
  for (const [index, code] of [..."FMVP"].entries()) {
    view.setUint8(index, code.charCodeAt(0));
  }
  view.setUint8(4, 2);
  view.setUint8(5, 1);
  view.setUint8(6, 3);
  view.setUint32(12, valueCount, true);
  view.setUint32(16, FIELD_GRID[0], true);
  view.setUint32(20, FIELD_GRID[1], true);
  view.setUint32(24, FIELD_GRID[2], true);
  new TextEncoder().encodeInto(quantityId, new Uint8Array(buffer, 28, 16));

  const values = new Float64Array(buffer, 48);
  const phase = quantityPhase(quantityId);
  let offset = 0;
  for (let z = 0; z < FIELD_GRID[2]; z += 1) {
    for (let y = 0; y < FIELD_GRID[1]; y += 1) {
      for (let x = 0; x < FIELD_GRID[0]; x += 1) {
        const centeredX = (x - (FIELD_GRID[0] - 1) / 2) / ((FIELD_GRID[0] - 1) / 2);
        const centeredY = (y - (FIELD_GRID[1] - 1) / 2) / ((FIELD_GRID[1] - 1) / 2);
        const centeredZ = (z - (FIELD_GRID[2] - 1) / 2) / ((FIELD_GRID[2] - 1) / 2);
        const vx = Math.sin(centeredX * Math.PI + phase);
        const vy = Math.cos(centeredY * Math.PI - phase);
        const vz = Math.sin(centeredZ * Math.PI * 0.5 + phase * 0.5);
        const length = Math.hypot(vx, vy, vz) || 1;
        values[offset++] = vx / length;
        values[offset++] = vy / length;
        values[offset++] = vz / length;
      }
    }
  }

  return buffer;
}

function makeFdmMultilayerFieldVectorBuffer({
  domain,
  domainGenerationId,
  quantityId,
  values: providedValues,
}) {
  const [nx, ny, nz] = domain.grid;
  const nodeIndices = domain.indexing === "explicit_node_indices"
    ? domain.nodeIndices ?? Uint32Array.from({ length: nx * ny * nz }, (_, index) => index)
    : null;
  const pointCount = nodeIndices?.length ?? nx * ny * nz;
  const valueCount = pointCount * 3;
  const encoder = new TextEncoder();
  const scopeKindBytes = encoder.encode(domain.scopeKind);
  const scopeIdBytes = encoder.encode(domain.scopeId);
  const generationIdBytes = encoder.encode(domainGenerationId);
  const rawMetadataLength =
    68 +
    scopeKindBytes.length +
    scopeIdBytes.length +
    generationIdBytes.length +
    (nodeIndices?.byteLength ?? 0);
  const metadataLength = Math.ceil(rawMetadataLength / 8) * 8;
  const buffer = new ArrayBuffer(
    48 + metadataLength + valueCount * Float64Array.BYTES_PER_ELEMENT,
  );
  const view = new DataView(buffer);
  for (const [index, code] of [..."FMVP"].entries()) {
    view.setUint8(index, code.charCodeAt(0));
  }
  view.setUint8(4, 3);
  view.setUint8(5, 1);
  view.setUint8(6, 3);
  view.setUint32(8, metadataLength, true);
  view.setUint32(12, valueCount, true);
  view.setUint32(16, nx, true);
  view.setUint32(20, ny, true);
  view.setUint32(24, nz, true);
  encoder.encodeInto(quantityId, new Uint8Array(buffer, 28, 16));

  for (const [index, code] of [..."FMMI"].entries()) {
    view.setUint8(48 + index, code.charCodeAt(0));
  }
  view.setUint16(52, 2, true);
  view.setUint16(56, generationIdBytes.length, true);
  view.setBigUint64(64, BigInt(domain.carrierRevision), true);
  writeHexBytes(view, 72, domain.carrierFingerprint);
  view.setUint32(104, nodeIndices ? 1 : 0, true);
  view.setUint32(108, nodeIndices?.length ?? 0, true);
  view.setUint16(112, scopeKindBytes.length, true);
  view.setUint16(114, scopeIdBytes.length, true);
  new Uint8Array(buffer, 116, scopeKindBytes.length).set(scopeKindBytes);
  new Uint8Array(buffer, 116 + scopeKindBytes.length, scopeIdBytes.length).set(scopeIdBytes);
  const generationIdStart = 116 + scopeKindBytes.length + scopeIdBytes.length;
  new Uint8Array(buffer, generationIdStart, generationIdBytes.length).set(generationIdBytes);
  let metadataOffset = generationIdStart + generationIdBytes.length;
  for (const cellIndex of nodeIndices ?? []) {
    view.setUint32(metadataOffset, cellIndex, true);
    metadataOffset += Uint32Array.BYTES_PER_ELEMENT;
  }

  const values = new Float64Array(buffer, 48 + metadataLength, valueCount);
  if (providedValues) {
    if (providedValues.length !== valueCount) {
      throw new Error("FDM fixture FMVP values do not match the point count.");
    }
    values.set(providedValues);
  } else {
    const phase = quantityPhase(quantityId);
    for (let cellIndex = 0; cellIndex < pointCount; cellIndex += 1) {
      const x = (cellIndex % 3) * 0.25;
      values[cellIndex * 3] = Math.cos(phase) + x;
      values[cellIndex * 3 + 1] = Math.sin(phase) + 0.5;
      values[cellIndex * 3 + 2] = 1;
    }
  }

  return {
    buffer,
    headers: {
      "x-fullmag-component": "full",
      "x-fullmag-domain-generation-id": domainGenerationId,
      "x-fullmag-encoding": "FMVP;version=3",
      "x-fullmag-field-indexing": nodeIndices
        ? "explicit_node_indices"
        : "full_domain",
      "x-fullmag-mesh-topology-hash": `sha256:${domain.carrierFingerprint}`,
      "x-fullmag-mesh-topology-revision": String(domain.carrierRevision),
      "x-fullmag-n-comp": "3",
      "x-fullmag-node-index-count": String(nodeIndices?.length ?? 0),
      "x-fullmag-point-count": String(pointCount),
      "x-fullmag-value-count": String(valueCount),
    },
  };
}

function fdmObjectFieldNodeIndices(fixture) {
  const regionIds = new Set(
    fixture.fdmMembership.region_legend
      .filter((entry) => entry.object_id === FDM_MEMORY_OBJECT_ID)
      .map((entry) => entry.numeric_id),
  );
  if (regionIds.size === 0) {
    throw new Error("FDM object fixture has no membership regions.");
  }

  const view = new DataView(fixture.fdmMembershipBinary);
  const cellCount = fixture.fdmMembership.cell_count;
  const nodeIndices = [];
  for (let cellOrdinal = 0; cellOrdinal < cellCount; cellOrdinal += 1) {
    const regionId = view.getUint32(
      FDM_FMRM_HEADER_BYTES + cellOrdinal * FDM_FMRM_WORD_BYTES,
      true,
    );
    if (regionIds.has(regionId)) nodeIndices.push(cellOrdinal);
  }

  const expectedActiveCellCount =
    (FDM_MEMORY_SUPPORT_RANGE.xEnd - FDM_MEMORY_SUPPORT_RANGE.xStart) *
    (FDM_MEMORY_SUPPORT_RANGE.yEnd - FDM_MEMORY_SUPPORT_RANGE.yStart) *
    (FDM_MEMORY_SUPPORT_RANGE.zEnd - FDM_MEMORY_SUPPORT_RANGE.zStart);
  if (nodeIndices.length !== expectedActiveCellCount) {
    throw new Error(
      `FDM object fixture membership has ${nodeIndices.length} cells; expected ${expectedActiveCellCount}.`,
    );
  }
  return Uint32Array.from(nodeIndices);
}

function makeFdmObjectFieldVectorBuffer({ domain, fixture, quantityId }) {
  const nodeIndices = domain.nodeIndices;
  if (!(nodeIndices instanceof Uint32Array)) {
    throw new Error("FDM object fixture requires exact membership node indices.");
  }

  const fullValues = new Float64Array(makeFdmFieldVectorBuffer(quantityId), 48);
  const values = new Float64Array(nodeIndices.length * 3);
  for (let index = 0; index < nodeIndices.length; index += 1) {
    const sourceOffset = (nodeIndices[index] ?? -1) * 3;
    const targetOffset = index * 3;
    values[targetOffset] = fullValues[sourceOffset] ?? 0;
    values[targetOffset + 1] = fullValues[sourceOffset + 1] ?? 0;
    values[targetOffset + 2] = fullValues[sourceOffset + 2] ?? 0;
  }

  return makeFdmMultilayerFieldVectorBuffer({
    domain,
    domainGenerationId: fixture.fdmMembership.domain_generation_id,
    quantityId,
    values,
  });
}

function quantityPhase(quantityId) {
  if (quantityId === "H_eff") return 0.7;
  if (quantityId === "H_demag") return 1.4;
  if (quantityId === "H_ex") return 2.1;
  return 0.0;
}

function currentFixtureQuantity(fixture) {
  return (
    fixture.visualizationState?.quantity?.active_quantity_id ??
    fixture.visualizationState?.active_quantity_id ??
    "m"
  );
}

function lifecycleVisualizationState(state) {
  return {
    active_quantity_id: state?.active_quantity_id ?? null,
    field_component: state?.field_component ?? null,
    layers: {
      points: state?.layers?.points?.visible ?? null,
      vectors: state?.layers?.vectors?.visible ?? null,
      wireframe: state?.layers?.wireframe?.visible ?? null,
    },
    quantity: {
      active_quantity_id: state?.quantity?.active_quantity_id ?? null,
      field_component: state?.quantity?.field_component ?? null,
    },
    vector_style: {
      color_mode: state?.vector_style?.color_mode ?? null,
    },
  };
}
