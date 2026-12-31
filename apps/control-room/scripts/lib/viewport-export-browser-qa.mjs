import { visitSequentially } from "./visitSequentially.mjs";

const MAX_ACTION_TIMEOUT_MS = 30_000;
const MAX_EXPORT_DOWNLOAD_TIMEOUT_MS = 20_000;
const MAX_RESTORE_ACTION_TIMEOUT_MS = 3_000;
const MAX_BUFFER_RESTORE_TIMEOUT_MS = 8_000;
const CAPTURE_DIMENSION_TOLERANCE_PX = 1;
const INTERACTIVE_DPR = 1.25;
export const VIEWPORT_SETTINGS_REGION_NAME = "3D View Settings";
export const VIEWPORT_EXPORT_REGION_NAME = "3D Export";
export const VIEWPORT_CAMERA_REGION_NAME = "3D camera parameters";

const RIGHT_RAIL_SELECTOR = '.fm-side-rail[data-side="right"]';
const INSPECTOR_CONTEXT_ITEMS = Object.freeze({
  selection: "selection",
  view: "view",
  export: "export",
});
const SETTINGS_SECTIONS = new Set(["View", "Appearance", "Quality"]);
const EXPORT_MODES = new Set(["PNG", "3D model"]);
const ORIENTATION_SWITCH = "Include HSL sphere and view cube";
const ALIGN_SWITCH = "Center and align to axis";

const BACKGROUND_OPTIONS = Object.freeze({
  matchViewport: "Match viewport",
  transparent: "Transparent",
});
const FRAME_OPTIONS = Object.freeze({
  floor: "Floor",
  off: "Off",
});
const SETTING_SECTIONS_BY_LABEL = Object.freeze({
  "Grid and axes": "View",
  "Scale coordinates": "View",
  "HSL reference": "View",
  "Quality profile": "Quality",
  "PNG background": "Export",
  "PNG resolution": "Export",
});

export async function readViewportInspectorState(page, timeout = MAX_ACTION_TIMEOUT_MS) {
  const rightRail = page.locator(RIGHT_RAIL_SELECTOR);
  await rightRail.waitFor({ state: "attached", timeout });
  const activeContext = await page.evaluate((railSelector) => {
    const rail = document.querySelector(railSelector);
    if (!rail) return null;
    for (const id of ["selection", "view", "export"]) {
      const button = rail.querySelector(`[data-rail-item="${id}"]`);
      if (button?.getAttribute("data-active") === "true") {
        return {
          context: id,
          open: button.getAttribute("aria-pressed") === "true",
        };
      }
    }
    return null;
  }, RIGHT_RAIL_SELECTOR);

  if (!activeContext) {
    throw new Error("Viewport Inspector right rail must expose an active context item");
  }
  const { context, open } = activeContext;
  if (context === "selection") return { context, open, section: null };
  if (context === "export") {
    const exportRegion = page.locator(`[aria-label="${VIEWPORT_EXPORT_REGION_NAME}"]`);
    await exportRegion.waitFor({ state: "attached", timeout });
    const selectedModeTabs = exportRegion.locator('[role="tab"][aria-selected="true"]');
    if (await selectedModeTabs.count() !== 1) {
      throw new Error("3D Export must expose exactly one selected mode tab");
    }
    const mode = normalizeText(await selectedModeTabs.first().innerText());
    if (!EXPORT_MODES.has(mode)) {
      throw new Error(`Unexpected 3D Export mode: ${mode}`);
    }
    return { context, open, section: mode };
  }

  const settings = page.locator(`[aria-label="${VIEWPORT_SETTINGS_REGION_NAME}"]`);
  await settings.waitFor({ state: "attached", timeout });
  const selectedSectionTabs = settings.locator('[role="tab"][aria-selected="true"]');
  if (await selectedSectionTabs.count() !== 1) {
    throw new Error("3D View Settings must expose exactly one selected section tab");
  }
  const section = normalizeText(await selectedSectionTabs.first().innerText());
  if (!SETTINGS_SECTIONS.has(section)) {
    throw new Error(`Unexpected 3D View Settings section: ${section}`);
  }
  return { context, open, section };
}

export function getViewportSettingsRegion(page) {
  return page.getByRole("region", {
    name: VIEWPORT_SETTINGS_REGION_NAME,
    exact: true,
  });
}

export function getViewportExportRegion(page) {
  return page.getByRole("region", {
    name: VIEWPORT_EXPORT_REGION_NAME,
    exact: true,
  });
}

export function getViewportCameraRegion(page) {
  return page.getByRole("region", {
    name: VIEWPORT_CAMERA_REGION_NAME,
    exact: true,
  });
}

export async function selectViewportInspectorContext(page, context, timeout) {
  const railItem = INSPECTOR_CONTEXT_ITEMS[context];
  if (!railItem) throw new Error(`Unknown Inspector context ${context}`);
  const item = page.locator(`${RIGHT_RAIL_SELECTOR} [data-rail-item="${railItem}"]`);
  await item.waitFor({ state: "visible", timeout });
  if (await item.getAttribute("aria-pressed") !== "true") {
    await item.click({ timeout });
  }
  await page.waitForFunction(({ railSelector, expected }) => {
    const button = document.querySelector(`${railSelector} [data-rail-item="${expected}"]`);
    return button?.getAttribute("aria-pressed") === "true";
  }, { railSelector: RIGHT_RAIL_SELECTOR, expected: railItem }, { timeout });

  if (context === "view") {
    await getViewportSettingsRegion(page).waitFor({ state: "visible", timeout });
  } else if (context === "export") {
    await getViewportExportRegion(page).waitFor({ state: "visible", timeout });
  }
}

export async function ensureViewportExportMode(page, mode = "PNG", timeout = MAX_ACTION_TIMEOUT_MS) {
  if (!EXPORT_MODES.has(mode)) {
    throw new Error(`Unknown 3D Export mode ${mode}`);
  }
  await selectViewportInspectorContext(page, "export", timeout);
  const exportRegion = getViewportExportRegion(page);
  const modeTab = exportRegion.getByRole("tab", { name: mode, exact: true });
  await modeTab.waitFor({ state: "visible", timeout });
  if (await modeTab.getAttribute("aria-selected") !== "true") {
    await modeTab.click({ timeout });
  }
  await page.waitForFunction(({ expected }) => {
    const region = document.querySelector('[aria-label="3D Export"]');
    const selected = region?.querySelector('[role="tab"][aria-selected="true"]');
    return (selected?.textContent ?? "").replace(/\s+/g, " ").trim() === expected;
  }, { expected: mode }, { timeout });
  return exportRegion;
}

export async function ensureViewportSettingsSection(page, section, timeout, {
  commandTitle = "Open 3D Viewport Settings",
  forceCommand = false,
} = {}) {
  if (section === "Export") {
    return ensureViewportExportMode(page, "PNG", timeout);
  }
  if (!SETTINGS_SECTIONS.has(section)) {
    throw new Error(`Unknown 3D View Settings section ${section}`);
  }
  let inspectorState = await readViewportInspectorState(page, timeout);
  if (forceCommand && inspectorState.context === "view" && inspectorState.open) {
    await selectViewportInspectorContext(page, "selection", timeout);
    inspectorState = await readViewportInspectorState(page, timeout);
  }
  if (inspectorState.context !== "view" || !inspectorState.open) {
    if (forceCommand) {
      await executeSettingsCommand(page, commandTitle, timeout);
    } else {
      await selectViewportInspectorContext(page, "view", timeout);
    }
    await getViewportSettingsRegion(page).waitFor({ state: "visible", timeout });
  }

  const settings = getViewportSettingsRegion(page);
  const sectionTab = settings.getByRole("tab", { name: section, exact: true });
  await sectionTab.waitFor({ state: "visible", timeout });
  if (await sectionTab.getAttribute("aria-selected") !== "true") {
    await sectionTab.click({ timeout });
  }
  await page.waitForFunction(({ expected }) => {
    const region = document.querySelector('[aria-label="3D View Settings"]');
    const selected = region?.querySelector('[role="tab"][aria-selected="true"]');
    return (selected?.textContent ?? "").replace(/\s+/g, " ").trim() === expected;
  }, { expected: section }, { timeout });
  return settings;
}

export async function restoreViewportInspectorState(page, state, timeout) {
  if (state?.context === "selection") {
    await selectViewportInspectorContext(page, "selection", timeout);
  } else if (state?.context === "export") {
    await ensureViewportExportMode(page, state.section ?? "PNG", timeout);
  } else if (state?.context === "view") {
    await ensureViewportSettingsSection(page, state.section ?? "View", timeout);
  } else {
    throw new Error(`Cannot restore unknown Inspector context: ${state?.context ?? "missing"}`);
  }
  if (state.open === false) {
    const activeItem = page.locator(`${RIGHT_RAIL_SELECTOR} [data-rail-item="${state.context}"]`);
    if (await activeItem.getAttribute("aria-pressed") === "true") {
      await activeItem.click({ timeout });
    }
  }
}

async function executeSettingsCommand(page, title, timeout) {
  const palette = page.getByRole("dialog", { name: "Command palette", exact: true });
  if (!await palette.isVisible().catch(() => false)) {
    const searchButton = page.getByRole("button", { name: /Command search/i });
    await searchButton.waitFor({ state: "visible", timeout });
    await searchButton.click({ timeout });
    await palette.waitFor({ state: "visible", timeout });
  }
  const input = palette.getByPlaceholder("Search commands", { exact: true });
  await input.fill(title, { timeout });
  const result = palette.getByText(title, { exact: true });
  await result.waitFor({ state: "visible", timeout });
  if (await result.count() !== 1) {
    throw new Error(`Expected one visible command result for ${title}`);
  }
  await result.click({ timeout });
  await palette.waitFor({ state: "hidden", timeout });
}

// The quality probe explicitly opens View > Quality. Only its right rail
// and visibility may change until we restore the original Inspector.
export function matchesExportQualityRoute(routeBefore, routeAtQuality) {
  const before = new URL(routeBefore);
  if (!/^\/session\/[^/]+~[^/]+\//.test(before.pathname)) return routeBefore === routeAtQuality;
  const quality = new URL(routeAtQuality);
  const right = quality.searchParams.getAll("right");
  if (right.length !== 1 || right[0] !== "view:quality") return false;
  before.searchParams.delete("right");
  before.searchParams.delete("hide", "right");
  quality.searchParams.delete("right");
  return before.href === quality.href;
}

export async function runViewportExportBrowserQa(page, {
  assertCanvas,
  pngDecoder,
  timeout = 15_000,
  expectedCaptureDpr,
}) {
  if (typeof assertCanvas !== "function") {
    throw new Error("Viewport export QA requires the managed canvas assertion");
  }
  if (typeof pngDecoder?.sync?.read !== "function") {
    throw new Error("Pinned Playwright utilsBundle does not expose PNG.sync.read");
  }
  if (expectedCaptureDpr !== undefined &&
      (!Number.isFinite(expectedCaptureDpr) || expectedCaptureDpr <= 0)) {
    throw new Error("expectedCaptureDpr must be a finite positive number when supplied");
  }

  const timeoutMs = Number.isFinite(timeout) && timeout > 0
    ? Math.min(timeout, MAX_ACTION_TIMEOUT_MS)
    : 15_000;
  const routeBefore = page.url();
  const viewport = page.locator(".fm-viewport-3d");
  const settings = getViewportSettingsRegion(page);
  let originalInspectorState = null;
  let originalSettings = null;
  let canvasHandle = null;
  let operationError = null;
  let failureDiagnostics = null;
  const restorationErrors = [];
  let result = null;

  try {
    await viewport.waitFor({ state: "visible", timeout: timeoutMs });
    await withTimeout(assertCanvas("before viewport PNG export QA"), timeoutMs, "initial canvas assertion");
    originalInspectorState = await readViewportInspectorState(page);
    await ensureSettingsOpen(page, "Export", timeoutMs);
    originalSettings = await readSettings(page, timeoutMs);
    if (expectedCaptureDpr === 2 && originalSettings.quality !== "Standard") {
      throw new Error(
        "A 2x capture-resolution check requires the Standard quality profile as its 1.25x baseline; found " +
        originalSettings.quality,
      );
    }
    if (expectedCaptureDpr !== undefined) {
      canvasHandle = await viewport.locator("canvas").first().elementHandle();
      if (!canvasHandle) throw new Error("Could not retain the viewport canvas for capture-resolution QA");
    }

    if (expectedCaptureDpr !== undefined) {
      await choose(page, "PNG resolution", `${expectedCaptureDpr}× viewport`, "fm-view-export-scale", timeoutMs);
    }
    await setExportSwitch(page, ORIENTATION_SWITCH, false, timeoutMs);
    await setExportSwitch(page, ALIGN_SWITCH, false, timeoutMs);
    await choose(page, "HSL reference", "On", "fm-view-hsl-reference", timeoutMs);
    await setViewportSwitch(page, "View", "View cube", true, timeoutMs);
    if (originalSettings.frame !== FRAME_OPTIONS.floor) {
      await choose(page, "Grid and axes", FRAME_OPTIONS.floor, "fm-view-frame", timeoutMs);
    }
    await choose(
      page,
      "PNG background",
      BACKGROUND_OPTIONS.matchViewport,
      "fm-view-export-background",
      timeoutMs,
    );
    await setAnnotations(page, settings, true, timeoutMs);
    await waitForRenderedFrame(page);
    const opaqueWithAnnotations = await exportPng(page, settings, {
      assertCanvas,
      expectedQuality: originalSettings.quality,
      label: "opaque with annotations",
      pngDecoder,
      canvasHandle,
      expectedCaptureDpr,
      timeout: timeoutMs,
    });
    const opaqueWithAnnotationsStats = assertOpaquePng(
      opaqueWithAnnotations.decoded,
      "opaque export with annotations",
    );

    await setAnnotations(page, settings, false, timeoutMs);
    await waitForRenderedFrame(page);
    const opaqueWithoutAnnotations = await exportPng(page, settings, {
      assertCanvas,
      expectedQuality: originalSettings.quality,
      label: "opaque without annotations",
      pngDecoder,
      canvasHandle,
      expectedCaptureDpr,
      timeout: timeoutMs,
    });
    const opaqueWithoutAnnotationsStats = assertOpaquePng(
      opaqueWithoutAnnotations.decoded,
      "opaque export without annotations",
    );
    const annotationDifference = compareRasters(
      opaqueWithAnnotations.decoded,
      opaqueWithoutAnnotations.decoded,
    );
    if (annotationDifference.changedPixels === 0) {
      throw new Error("Toggling Include annotations did not change the downloaded opaque PNG");
    }

    await choose(
      page,
      "PNG background",
      BACKGROUND_OPTIONS.transparent,
      "fm-view-export-background",
      timeoutMs,
    );
    await choose(page, "Grid and axes", FRAME_OPTIONS.off, "fm-view-frame", timeoutMs);
    await setAnnotations(page, settings, false, timeoutMs);
    const captureVariant = async (label) => {
      await waitForRenderedFrame(page);
      return exportPng(page, settings, {
        assertCanvas, expectedQuality: originalSettings.quality, label, pngDecoder,
        canvasHandle, expectedCaptureDpr, timeout: timeoutMs,
      });
    };
    // Ready controls do not guarantee a settled raster: the first export
    // can differ from its repeat even without changing any settings. Verify
    // a stable reference before exercising axis framing.
    const { reference: transparentWithoutAnnotations, attempts: transparentReferenceAttempts } =
      await readStableViewportPngReference(captureVariant);
    const transparentStats = assertTransparentGeometryPng(
      transparentWithoutAnnotations.decoded,
    );

    const readCamera = () => viewport.evaluate((element) =>
      ["position", "target", "up", "projection"].map((key) => element.getAttribute(`data-camera-${key}`)),
    );
    const cameraBefore = await readCamera();
    await setExportSwitch(page, ORIENTATION_SWITCH, true, timeoutMs);
    const oriented = await captureVariant("transparent geometry with orientation widgets");
    const orientationDelta = compareOrientationWidgets(transparentWithoutAnnotations.decoded, oriented.decoded);
    await setExportSwitch(page, ORIENTATION_SWITCH, false, timeoutMs);
    await setExportSwitch(page, ALIGN_SWITCH, true, timeoutMs);
    const aligned = await captureVariant("centered axis-aligned geometry");
    const alignmentDelta = compareRasters(transparentWithoutAnnotations.decoded, aligned.decoded);
    assertTransparentGeometryPng(aligned.decoded);
    if (alignmentDelta.changedPixels === 0) throw new Error("Axis framing did not change the PNG");
    await setExportSwitch(page, ORIENTATION_SWITCH, true, timeoutMs);
    const alignedWithWidgets = await captureVariant("centered axis-aligned geometry with orientation widgets");
    const alignedOrientationDelta = compareOrientationWidgets(aligned.decoded, alignedWithWidgets.decoded);
    await setExportSwitch(page, ORIENTATION_SWITCH, false, timeoutMs);
    await setExportSwitch(page, ALIGN_SWITCH, false, timeoutMs);
    const restored = await captureVariant("transparent geometry after axis framing");
    const restorationDelta = compareRasters(transparentWithoutAnnotations.decoded, restored.decoded);
    if (restorationDelta.changedPixels !== 0) {
      throw new Error(`Unaligned PNG changed after the aligned capture: ${JSON.stringify(restorationDelta)}`);
    }
    if (cameraBefore.some((value) => value === null) || JSON.stringify(await readCamera()) !== JSON.stringify(cameraBefore)) {
      throw new Error("Axis framing did not preserve the live viewport camera");
    }

    const qualityAfter = await readChoice(page, "Quality profile", timeoutMs);
    if (qualityAfter !== originalSettings.quality) {
      throw new Error(
        "Export changed the selected render quality from " +
        originalSettings.quality +
        " to " +
        qualityAfter,
      );
    }
    await page.waitForURL((url) => matchesExportQualityRoute(routeBefore, url.href), { timeout: timeoutMs });

    result = {
      downloads: {
        opaque_with_annotations: {
          filename: opaqueWithAnnotations.filename,
          ...opaqueWithAnnotationsStats,
          ...(opaqueWithAnnotations.captureResolution
            ? { capture_resolution: opaqueWithAnnotations.captureResolution }
            : {}),
        },
        opaque_without_annotations: {
          filename: opaqueWithoutAnnotations.filename,
          ...opaqueWithoutAnnotationsStats,
          ...(opaqueWithoutAnnotations.captureResolution
            ? { capture_resolution: opaqueWithoutAnnotations.captureResolution }
            : {}),
        },
        transparent_without_annotations: {
          filename: transparentWithoutAnnotations.filename,
          ...transparentStats,
          ...(transparentWithoutAnnotations.captureResolution
            ? { capture_resolution: transparentWithoutAnnotations.captureResolution }
            : {}),
        },
      },
      annotations: {
        toggled_through_settings_switch: true,
        changed_pixels: annotationDifference.changedPixels,
        total_pixels: annotationDifference.totalPixels,
      },
      orientation_widgets: {
        changed_pixels_with_annotations_off: orientationDelta.changedPixels,
        hsl_sphere_changed_pixels: orientationDelta.bottomLeftChanged,
        view_cube_changed_pixels: orientationDelta.topRightChanged,
        transparency_preserved: true,
      },
      axis_framing: {
        changed_pixels: alignmentDelta.changedPixels,
        changed_pixels_with_orientation: alignedOrientationDelta.changedPixels,
        unchanged_reference_capture_attempts: transparentReferenceAttempts,
        changed_pixels_after_restoring: restorationDelta.changedPixels,
        live_camera_preserved: true,
      },
      render_quality: {
        before: originalSettings.quality,
        after: qualityAfter,
        preserved: true,
      },
      session: {
        mutations_requested: false,
        reload_or_navigation_performed: false,
        direct_identity_sampled: false,
        note: "This helper uses only viewport settings and export UI; the managed outer QA owns session identity checks.",
      },
      png_decode: {
        method: "download.createReadStream() decoded in memory by pinned PNG.sync.read",
        screenshot_written_to_disk: false,
      },
      original_settings_restored: false,
      original_inspector_state_restored: false,
    };
  } catch (error) {
    operationError = error;
    failureDiagnostics = await collectFailureDiagnostics({
      assertCanvas,
      settings,
      page,
      routeBefore,
      timeout: timeoutMs,
    });
  } finally {
    const restoreTimeoutMs = Math.min(timeoutMs, MAX_RESTORE_ACTION_TIMEOUT_MS);
    if (originalSettings) {
      await restoreSetting(restorationErrors, "open settings", async () => {
        await ensureSettingsOpen(page, "Export", restoreTimeoutMs);
      });
      await restoreSetting(restorationErrors, "reference frame", async () => {
        await choose(page, "Grid and axes", originalSettings.frame, "fm-view-frame", restoreTimeoutMs);
      });
      await restoreSetting(restorationErrors, "PNG background", async () => {
        await choose(
          page,
          "PNG background",
          originalSettings.background,
          "fm-view-export-background",
          restoreTimeoutMs,
        );
      });
      await restoreSetting(restorationErrors, "PNG resolution", async () => {
        await choose(page, "PNG resolution", originalSettings.scale, "fm-view-export-scale", restoreTimeoutMs);
      });
      await restoreSetting(restorationErrors, "Include annotations", async () => {
        await setAnnotations(page, settings, originalSettings.annotations, restoreTimeoutMs);
      });
      await restoreSetting(restorationErrors, ORIENTATION_SWITCH, async () => {
        await setExportSwitch(page, ORIENTATION_SWITCH, originalSettings.orientation, restoreTimeoutMs);
      });
      await restoreSetting(restorationErrors, ALIGN_SWITCH, async () => {
        await setExportSwitch(page, ALIGN_SWITCH, originalSettings.align, restoreTimeoutMs);
      });
      await restoreSetting(restorationErrors, "HSL reference", async () => {
        await choose(page, "HSL reference", originalSettings.hslReference, "fm-view-hsl-reference", restoreTimeoutMs);
      });
      await restoreSetting(restorationErrors, "View cube", async () => {
        await setViewportSwitch(page, "View", "View cube", originalSettings.viewCube, restoreTimeoutMs);
      });
      await restoreSetting(restorationErrors, "render quality", async () => {
        const quality = await readChoice(page, "Quality profile", restoreTimeoutMs);
        if (quality !== originalSettings.quality) {
          throw new Error("expected " + originalSettings.quality + ", found " + quality);
        }
      });
      await restoreSetting(restorationErrors, "settings verification", async () => {
        const restored = await readSettings(page, restoreTimeoutMs);
        if (!sameSettings(originalSettings, restored)) {
          throw new Error(
            "expected " +
            JSON.stringify(originalSettings) +
            ", found " +
            JSON.stringify(restored),
          );
        }
      });
    }

    if (originalInspectorState) {
      await restoreSetting(restorationErrors, "original Inspector context and section", async () => {
        await restoreViewportInspectorState(page, originalInspectorState, restoreTimeoutMs);
        await page.waitForURL((url) => url.href === routeBefore, { timeout: restoreTimeoutMs });
      });
    }

    if (page.url() !== routeBefore) {
      restorationErrors.push("workspace route changed from " + routeBefore + " to " + page.url());
    }
    if (canvasHandle) {
      await restoreSetting(restorationErrors, "capture canvas handle", async () => {
        await canvasHandle.dispose();
      });
    }
  }

  if (operationError || restorationErrors.length) {
    const details = failureDiagnostics
      ? " Observed failure state: " + JSON.stringify(failureDiagnostics) + "."
      : "";
    const restoration = restorationErrors.length
      ? " Settings restoration issues: " + restorationErrors.join("; ") + "."
      : "";
    throw new Error(
      "Viewport export browser QA " +
      (operationError ? "failed" : "restoration failed") +
      ": " +
      (operationError?.message ?? "no export error") +
      details +
      restoration,
    );
  }

  const routeAfter = page.url();
  if (routeAfter !== routeBefore) {
    throw new Error("Export changed the workspace route from " + routeBefore + " to " + routeAfter);
  }
  result.route = { before: routeBefore, after: routeAfter, unchanged: true };
  result.original_settings_restored = true;
  result.original_inspector_state_restored = true;
  return result;
}

async function ensureSettingsOpen(page, section, timeout) {
  return ensureViewportSettingsSection(page, section, timeout);
}

async function readSettings(page, timeout) {
  const values = {};
  await visitSequentially(["Export", "Quality", "View"], async (section) => {
    const sectionSettings = await ensureSettingsOpen(page, section, timeout);
    if (section === "Export") {
      const [background, annotations, scale, orientation, align] = await Promise.all([
        readChoiceInRegion(sectionSettings, "PNG background", timeout),
        sectionSettings.getByRole("switch", {
          name: "Include annotations",
          exact: true,
        }).isChecked({ timeout }),
        readChoiceInRegion(sectionSettings, "PNG resolution", timeout),
        sectionSettings.getByRole("switch", { name: ORIENTATION_SWITCH, exact: true }).isChecked({ timeout }),
        sectionSettings.getByRole("switch", { name: ALIGN_SWITCH, exact: true }).isChecked({ timeout }),
      ]);
      Object.assign(values, { background, annotations, scale, orientation, align });
    } else if (section === "Quality") {
      values.quality = await readChoiceInRegion(sectionSettings, "Quality profile", timeout);
    } else {
      values.frame = await readChoiceInRegion(sectionSettings, "Grid and axes", timeout);
      values.hslReference = await readChoiceInRegion(sectionSettings, "HSL reference", timeout);
      values.viewCube = await sectionSettings.getByRole("switch", { name: "View cube", exact: true }).isChecked({ timeout });
    }
  });
  const { background, frame } = values;
  if (!Object.values(BACKGROUND_OPTIONS).includes(background)) {
    throw new Error("PNG background control exposed an unknown option: " + background);
  }
  if (!Object.values(FRAME_OPTIONS).includes(frame) && frame !== "Floor and vertical planes") {
    throw new Error("Reference frame control exposed an unknown option: " + frame);
  }
  return values;
}

async function readChoice(page, label, timeout = MAX_ACTION_TIMEOUT_MS) {
  const section = SETTING_SECTIONS_BY_LABEL[label];
  if (!section) throw new Error(`No 3D View Settings section is registered for ${label}`);
  const settings = await ensureViewportSettingsSection(page, section, timeout);
  return readChoiceInRegion(settings, label, timeout);
}

async function readChoiceInRegion(region, label, timeout = MAX_ACTION_TIMEOUT_MS) {
  return normalizeText(
    await region.getByRole("combobox", { name: label, exact: true }).innerText({ timeout }),
  );
}

async function choose(page, label, option, controlId, timeout) {
  const section = SETTING_SECTIONS_BY_LABEL[label];
  if (!section) throw new Error(`No 3D View Settings section is registered for ${label}`);
  const settings = await ensureViewportSettingsSection(page, section, timeout);
  const trigger = settings.getByRole("combobox", { name: label, exact: true });
  if (await readChoice(page, label, timeout) === option) return;
  await trigger.scrollIntoViewIfNeeded({ timeout });
  await trigger.click({ timeout });
  await page.getByRole("option", { name: option, exact: true }).click({ timeout });
  await page.waitForFunction(({ id, expected }) => {
    const control = document.getElementById(id);
    return normalize(control?.textContent ?? "") === expected;
    function normalize(value) {
      return value.replace(/\s+/g, " ").trim();
    }
  }, { id: controlId, expected: option }, { timeout });
}

async function setAnnotations(page, _settings, enabled, timeout) {
  await setExportSwitch(page, "Include annotations", enabled, timeout);
}

async function setExportSwitch(page, name, enabled, timeout) {
  await setViewportSwitch(page, "Export", name, enabled, timeout);
}

async function setViewportSwitch(page, section, name, enabled, timeout) {
  const region = await ensureSettingsOpen(page, section, timeout);
  const control = region.getByRole("switch", { name, exact: true });
  if (await control.isChecked({ timeout }) !== enabled) await control.click({ timeout });
  await control.and(region.locator(`[aria-checked="${enabled}"]`)).waitFor({ state: "visible", timeout });
}

async function exportPng(page, _settings, {
  assertCanvas,
  canvasHandle,
  expectedQuality,
  expectedCaptureDpr,
  label,
  pngDecoder,
  timeout,
}) {
  const exportRegion = await ensureSettingsOpen(page, "Export", timeout);
  const button = exportRegion.getByRole("button", { name: "Export PNG", exact: true });
  await button.scrollIntoViewIfNeeded({ timeout });
  const canvasBaseline = expectedCaptureDpr === undefined
    ? null
    : await readCanvasCaptureBaseline(canvasHandle);
  const downloadTimeout = Math.min(timeout, MAX_EXPORT_DOWNLOAD_TIMEOUT_MS);
  const downloadPromise = page.waitForEvent("download", { timeout: downloadTimeout });
  const [download] = await Promise.all([
    downloadPromise,
    button.click({ timeout }),
  ]);
  await withTimeout(assertCanvas("viewport PNG export " + label), timeout, "canvas assertion after " + label);
  const failure = await withTimeout(download.failure(), downloadTimeout, "download completion for " + label);
  if (failure) throw new Error("PNG download failed: " + failure);

  const stream = await withTimeout(download.createReadStream(), downloadTimeout, "download stream for " + label);
  if (!stream) throw new Error("Playwright did not expose an in-memory stream for the PNG download");
  let bytes;
  try {
    bytes = await withTimeout(readStreamToBuffer(stream), downloadTimeout, "download read for " + label);
  } catch (error) {
    stream.destroy();
    throw error;
  }
  if (bytes.length === 0) throw new Error("PNG download was empty");
  const decoded = pngDecoder.sync.read(bytes);
  validateDecodedPng(decoded, label);
  const captureResolution = expectedCaptureDpr === undefined
    ? null
    : await verifyCaptureResolution(page, {
        baseline: canvasBaseline,
        canvasHandle,
        decoded,
        expectedDpr: expectedCaptureDpr,
        label,
        timeout,
      });
  const filename = download.suggestedFilename();
  if (filename !== "fullmag-viewport-3d.png") {
    throw new Error("Unexpected PNG download filename: " + filename);
  }

  await ensureSettingsOpen(page, "Export", timeout);
  const quality = await readChoice(page, "Quality profile", timeout);
  if (quality !== expectedQuality) {
    throw new Error(
      "Quality profile was not restored after " +
      label +
      ": expected " +
      expectedQuality +
      ", found " +
      quality,
    );
  }
  return { captureResolution, decoded, filename };
}

async function readCanvasCaptureBaseline(canvasHandle) {
  if (!canvasHandle) throw new Error("Capture-resolution QA requires the retained viewport canvas");
  const snapshot = await canvasHandle.evaluate((canvas) => {
    const context = canvas.getContext("webgl2") ?? canvas.getContext("webgl");
    const rect = canvas.getBoundingClientRect();
    return {
      connected: canvas.isConnected,
      cssRect: { height: rect.height, width: rect.width },
      canvasSize: { height: canvas.height, width: canvas.width },
      drawingBuffer: {
        height: context?.drawingBufferHeight ?? 0,
        width: context?.drawingBufferWidth ?? 0,
      },
      contextAvailable: Boolean(context),
      contextLost: context?.isContextLost() ?? true,
    };
  });
  if (!snapshot.connected || !snapshot.contextAvailable || snapshot.contextLost ||
      snapshot.cssRect.width <= 0 || snapshot.cssRect.height <= 0 ||
      snapshot.drawingBuffer.width <= 0 || snapshot.drawingBuffer.height <= 0) {
    throw new Error("Viewport canvas did not have a healthy non-empty drawing buffer before export");
  }
  if (snapshot.canvasSize.width !== snapshot.drawingBuffer.width ||
      snapshot.canvasSize.height !== snapshot.drawingBuffer.height) {
    throw new Error("Viewport canvas dimensions did not match its WebGL drawing buffer before export");
  }
  return snapshot;
}

async function verifyCaptureResolution(page, {
  baseline,
  canvasHandle,
  decoded,
  expectedDpr,
  label,
  timeout,
}) {
  if (!baseline) throw new Error("Missing pre-export canvas baseline for " + label);
  if (expectedDpr === 2) {
    assertBufferDimensions(
      baseline.drawingBuffer,
      baseline.cssRect,
      INTERACTIVE_DPR,
      "Standard baseline",
      label,
    );
  }
  assertPngDimensions(decoded, baseline.cssRect, expectedDpr, "capture", label);

  const waitTimeout = Math.min(timeout, MAX_BUFFER_RESTORE_TIMEOUT_MS);
  const restoredHandle = await page.waitForFunction(({ width, height }) => {
    const canvas = document.querySelector(".fm-viewport-3d canvas");
    const context = canvas?.getContext("webgl2") ?? canvas?.getContext("webgl");
    return Boolean(
      canvas?.isConnected &&
      canvas.width === width &&
      canvas.height === height &&
      context &&
      !context.isContextLost() &&
      context.drawingBufferWidth === width &&
      context.drawingBufferHeight === height,
    );
  }, baseline.drawingBuffer, { timeout: waitTimeout, polling: 50 }).catch((error) => {
    throw new Error(
      "Viewport drawing buffer did not return to its pre-export Standard dimensions after " +
      label +
      ": " +
      (error?.message ?? String(error)),
    );
  });
  await restoredHandle.dispose();

  const sameCanvasAndHealthy = await canvasHandle.evaluate((canvas) => {
    const context = canvas.getContext("webgl2") ?? canvas.getContext("webgl");
    return canvas === document.querySelector(".fm-viewport-3d canvas") &&
      canvas.isConnected &&
      Boolean(context) &&
      !context.isContextLost();
  });
  if (!sameCanvasAndHealthy) {
    throw new Error("Viewport canvas was replaced or its WebGL context was lost after " + label);
  }
  const restored = await readCanvasCaptureBaseline(canvasHandle);
  if (restored.drawingBuffer.width !== baseline.drawingBuffer.width ||
      restored.drawingBuffer.height !== baseline.drawingBuffer.height) {
    throw new Error(
      "Viewport drawing buffer changed after " +
      label +
      ": expected " +
      baseline.drawingBuffer.width +
      "x" +
      baseline.drawingBuffer.height +
      ", found " +
      restored.drawingBuffer.width +
      "x" +
      restored.drawingBuffer.height,
    );
  }
  return {
    expected_capture_dpr: expectedDpr,
    css_rect: baseline.cssRect,
    baseline_drawing_buffer: baseline.drawingBuffer,
    png: { height: decoded.height, width: decoded.width },
    restored_drawing_buffer: restored.drawingBuffer,
    canvas_node_preserved: true,
    context_healthy: true,
  };
}

function assertPngDimensions(decoded, cssRect, dpr, phase, label) {
  assertBufferDimensions({ width: decoded.width, height: decoded.height }, cssRect, dpr, phase, label);
}

function assertBufferDimensions(dimensions, cssRect, dpr, phase, label) {
  const expected = {
    width: Math.floor(cssRect.width * dpr),
    height: Math.floor(cssRect.height * dpr),
  };
  const widthDelta = Math.abs(dimensions.width - expected.width);
  const heightDelta = Math.abs(dimensions.height - expected.height);
  if (widthDelta > CAPTURE_DIMENSION_TOLERANCE_PX ||
      heightDelta > CAPTURE_DIMENSION_TOLERANCE_PX) {
    throw new Error(
      "Viewport " + label + " dimensions did not match the " + phase + " DPR " + dpr +
      " dimensions: expected " + expected.width + "x" + expected.height +
      " ±" + CAPTURE_DIMENSION_TOLERANCE_PX + "px, found " + dimensions.width + "x" + dimensions.height,
    );
  }
}

function validateDecodedPng(decoded, label) {
  const { data, height, width } = decoded ?? {};
  if (!ArrayBuffer.isView(data) || !Number.isInteger(width) || width <= 0 ||
      !Number.isInteger(height) || height <= 0 || data.byteLength !== width * height * 4) {
    throw new Error("Downloaded " + label + " PNG did not decode to non-empty RGBA pixels");
  }
}

function assertOpaquePng(decoded, label) {
  validateDecodedPng(decoded, label);
  const { data, height, width } = decoded;
  let opaquePixels = 0;
  for (let offset = 3; offset < data.length; offset += 4) {
    if (data[offset] === 255) opaquePixels += 1;
  }
  const totalPixels = width * height;
  if (opaquePixels !== totalPixels) {
    throw new Error(
      label +
      " should have an opaque PNG background; " +
      (totalPixels - opaquePixels) +
      " pixels were not alpha 255",
    );
  }
  return { width, height, alpha_255_pixels: opaquePixels, nonempty: data.length > 0 };
}

function assertTransparentGeometryPng(decoded) {
  validateDecodedPng(decoded, "transparent export");
  const { data, height, width } = decoded;
  let transparentPixels = 0;
  let visiblePixels = 0;
  for (let offset = 3; offset < data.length; offset += 4) {
    if (data[offset] === 0) transparentPixels += 1;
    if (data[offset] > 0) visiblePixels += 1;
  }
  if (transparentPixels === 0 || visiblePixels === 0) {
    throw new Error(
      "Transparent PNG must contain transparent background and visible scene geometry; " +
      "alpha=0 pixels: " +
      transparentPixels +
      ", visible pixels: " +
      visiblePixels,
    );
  }
  return {
    width,
    height,
    transparent_pixels: transparentPixels,
    visible_scene_pixels_without_annotations: visiblePixels,
    geometry_visible: true,
  };
}

export async function readStableViewportPngReference(capture) {
  const maxAttempts = 6;
  let previous = await capture("transparent geometry reference 1");
  let difference;
  for (let attempt = 2; attempt <= maxAttempts; attempt += 1) {
    const current = await capture(`transparent geometry reference ${attempt}`);
    difference = compareRasters(previous.decoded, current.decoded);
    if (difference.changedPixels === 0) return { reference: current, attempts: attempt };
    previous = current;
  }
  throw new Error(
    `Transparent PNG did not stabilize before axis framing after ${maxAttempts} captures: ${JSON.stringify(difference)}`,
  );
}

function compareRasters(left, right) {
  validateDecodedPng(left, "annotation-on export");
  validateDecodedPng(right, "annotation-off export");
  if (left.width !== right.width || left.height !== right.height) {
    throw new Error("Annotation export images have different dimensions");
  }
  let changedPixels = 0;
  let bottomLeftChanged = 0;
  let topRightChanged = 0;
  for (let offset = 0; offset < left.data.length; offset += 4) {
    if (
      Math.abs(left.data[offset] - right.data[offset]) > 2 ||
      Math.abs(left.data[offset + 1] - right.data[offset + 1]) > 2 ||
      Math.abs(left.data[offset + 2] - right.data[offset + 2]) > 2 ||
      Math.abs(left.data[offset + 3] - right.data[offset + 3]) > 2
    ) {
      changedPixels += 1;
      const x = (offset / 4) % left.width;
      const y = Math.floor(offset / 4 / left.width);
      if (x < left.width / 2 && y >= left.height / 2) bottomLeftChanged += 1;
      if (x >= left.width / 2 && y < left.height / 2) topRightChanged += 1;
    }
  }
  return { changedPixels, bottomLeftChanged, topRightChanged, totalPixels: left.width * left.height };
}

function compareOrientationWidgets(base, withWidgets) {
  assertTransparentGeometryPng(withWidgets);
  const difference = compareRasters(base, withWidgets);
  if (!difference.bottomLeftChanged || !difference.topRightChanged) {
    throw new Error("The orientation switch must draw both the HSL sphere and view cube in the PNG");
  }
  return difference;
}

async function waitForRenderedFrame(page) {
  await withTimeout(page.evaluate(() => new Promise((resolve) => {
    requestAnimationFrame(() => requestAnimationFrame(resolve));
  })), 5_000, "rendered-frame wait");
  await page.waitForTimeout(40);
}

async function collectFailureDiagnostics({ assertCanvas, settings, page, routeBefore, timeout }) {
  let canvas = null;
  let canvasError = null;
  let settingsVisible = false;
  let settingsSnapshot = null;
  let settingsError = null;
  let alerts = [];
  try {
    canvas = await withTimeout(assertCanvas("viewport PNG export failure diagnostics"), Math.min(timeout, 5_000), "failure canvas diagnostics");
  } catch (error) {
    canvasError = error?.message ?? String(error);
  }
  try {
    settingsVisible = await settings.isVisible();
    if (settingsVisible) settingsSnapshot = await readSettings(page, Math.min(timeout, 5_000));
  } catch (error) {
    settingsError = error?.message ?? String(error);
  }
  try {
    alerts = await page.getByRole("alert").allInnerTexts();
  } catch (error) {
    alerts = ["Unable to read UI alerts: " + (error?.message ?? String(error))];
  }
  return {
    route_before: routeBefore,
    route_at_failure: page.url(),
    canvas,
    canvas_error: canvasError,
    settings_panel_visible: settingsVisible,
    settings: settingsSnapshot,
    settings_error: settingsError,
    ui_alerts: alerts,
    checked_at: "natural operation failure; no failure was injected",
    timeout_ms: timeout,
  };
}

async function readStreamToBuffer(stream) {
  const chunks = [];
  for await (const chunk of stream) chunks.push(Buffer.from(chunk));
  return Buffer.concat(chunks);
}

function withTimeout(promise, timeout, label) {
  let timer;
  const timeoutPromise = new Promise((_, reject) => {
    timer = setTimeout(() => reject(new Error(label + " timed out after " + timeout + "ms")), timeout);
  });
  return Promise.race([promise, timeoutPromise]).finally(() => clearTimeout(timer));
}

async function restoreSetting(errors, label, operation) {
  try {
    await operation();
  } catch (error) {
    errors.push(label + ": " + (error?.message ?? String(error)));
  }
}

function sameSettings(left, right) {
  return left.align === right.align &&
    left.annotations === right.annotations &&
    left.background === right.background &&
    left.frame === right.frame &&
    left.hslReference === right.hslReference &&
    left.orientation === right.orientation &&
    left.quality === right.quality &&
    left.scale === right.scale &&
    left.viewCube === right.viewCube;
}

function normalizeText(value) {
  return value.replace(/\s+/g, " ").trim();
}
