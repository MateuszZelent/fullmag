import { existsSync, realpathSync } from "node:fs";
import path from "node:path";

import type { Frame, Locator, Page } from "@playwright/test";
import type {
  GuardianBoundingBox,
  SemanticTargetLocator,
  UiActionSpec,
  UiStageAssertionSpec,
  UiStageSpec,
  Viewport3DCameraSnapshot,
} from "@testlab/contracts";

import { isFrameTarget, resolveTargetScreenshotClip } from "../guardian/GuardianSuite.js";
import { cropPngRgba, decodePngRgba, type DecodedPngImage } from "../guardian/pngCodec.js";
import { computeCanvasLuminanceEntropyFromImage } from "../guardian/viewportHealth.js";
import {
  attachStageMutationTracker,
  captureStageBaseline,
  fetchStageApiV2Json,
  resolveOwnerPage,
  resolveStageApiBaseUrl,
  waitForAnimationFrames,
  waitForApiV2Barrier,
  type StageExecutionContext,
} from "./barriers.js";
import {
  normalizeScopeSelector,
  quoteCssAttributeValue,
  resolveSemanticLocator,
} from "./locators.js";

export interface CommitInspectorStagedEditOptions {
  readonly via?: "click" | "Ctrl+Enter";
  readonly assertDomRootPreserved?: boolean;
  readonly inspectorSelector?: string;
  readonly timeoutMs?: number;
  readonly runtimeCollector?: {
    recordInspectorRootRemount?(selector?: string): void;
  };
}

export interface PickViewport3DInput {
  readonly uv: readonly [number, number];
  readonly cameraPose?: Viewport3DCameraSnapshot;
  readonly expectedSelectedNames?: readonly string[];
  readonly target?: SemanticTargetLocator;
}

export function verifyInspectorDomRootIdentity(
  beforeToken: string | null | undefined,
  afterToken: string | null | undefined,
): void {
  if (!beforeToken || !afterToken || beforeToken !== afterToken) {
    throw new Error(
      `INSPECTOR_ROOT_REMOUNTED: expected live .fm-inspector DOM node identity '${String(beforeToken)}' ` +
        `to survive staged Apply, but observed '${String(afterToken)}'.`,
    );
  }
}

async function pollCondition(options: {
  readonly timeoutMs: number;
  readonly pollIntervalMs?: number;
  readonly onTimeoutMessage: () => string;
  readonly check: () => Promise<boolean>;
}): Promise<void> {
  const deadline = Date.now() + Math.max(25, options.timeoutMs);
  const interval = Math.max(5, options.pollIntervalMs ?? 40);
  while (true) {
    if (await options.check()) {
      return;
    }
    const remaining = deadline - Date.now();
    if (remaining <= 0) {
      throw new Error(options.onTimeoutMessage());
    }
    await new Promise<void>((resolve) => {
      setTimeout(resolve, Math.max(1, Math.min(interval, remaining)));
    });
  }
}

function resolveSafeFixtureFilePath(packageDir: string | undefined, fixturePath: string): string {
  const normalized = path.posix.normalize(fixturePath.replace(/\\/g, "/"));
  if (
    !normalized ||
    normalized === "." ||
    normalized.startsWith("..") ||
    normalized.startsWith("/") ||
    path.isAbsolute(fixturePath)
  ) {
    throw new Error(
      `Invalid UI fixture_path '${fixturePath}': path traversal outside scenario package is forbidden.`,
    );
  }
  if (!packageDir) {
    return normalized;
  }
  const rootResolved = path.resolve(packageDir);
  const candidate = path.resolve(rootResolved, normalized);
  if (!candidate.startsWith(`${rootResolved}${path.sep}`)) {
    throw new Error(`UI fixture_path '${fixturePath}' escapes packageDir.`);
  }
  if (existsSync(rootResolved) && existsSync(candidate)) {
    const realRoot = realpathSync(rootResolved);
    const realCandidate = realpathSync(candidate);
    if (!realCandidate.startsWith(`${realRoot}${path.sep}`)) {
      throw new Error(`UI fixture_path symlink '${fixturePath}' escapes packageDir.`);
    }
  }
  return candidate;
}

export async function commitNumericDraftInput(
  root: Page | Frame,
  locator: SemanticTargetLocator,
  value: string,
  via: "Enter" | "blur" = "Enter",
): Promise<void> {
  const input = resolveSemanticLocator(root, locator);
  await input.focus();
  await input.fill("");
  await input.fill(value);
  if (via === "blur") {
    await input.blur();
  } else {
    await input.press("Enter");
  }
}

async function stampInspectorDomRootToken(
  root: Page | Frame,
  inspectorSelector: string,
): Promise<string | null> {
  return await root.evaluate((selector: string) => {
    const win = globalThis as unknown as {
      document?: { querySelector?: (sel: string) => object | null };
      __FMV_INSPECTOR_WEAK_TOKENS__?: WeakMap<object, string>;
      __FMV_INSPECTOR_TOKEN_SEQ__?: number;
    };
    const el = win.document?.querySelector?.(selector) ?? null;
    if (!el || typeof el !== "object") {
      return null;
    }
    if (!win.__FMV_INSPECTOR_WEAK_TOKENS__) {
      win.__FMV_INSPECTOR_WEAK_TOKENS__ = new WeakMap<object, string>();
    }
    let token = win.__FMV_INSPECTOR_WEAK_TOKENS__.get(el);
    if (!token) {
      const nextSeq = (win.__FMV_INSPECTOR_TOKEN_SEQ__ ?? 0) + 1;
      win.__FMV_INSPECTOR_TOKEN_SEQ__ = nextSeq;
      token = `insp_root_ref_${nextSeq}`;
      win.__FMV_INSPECTOR_WEAK_TOKENS__.set(el, token);
    }
    const sym = Symbol.for("__fmv_inspector_dom_root_token__");
    (el as Record<symbol, unknown>)[sym] = token;
    return token;
  }, inspectorSelector);
}

async function readInspectorDomRootToken(
  root: Page | Frame,
  inspectorSelector: string,
): Promise<string | null> {
  return await root.evaluate((selector: string) => {
    const win = globalThis as unknown as {
      document?: { querySelector?: (sel: string) => object | null };
      __FMV_INSPECTOR_WEAK_TOKENS__?: WeakMap<object, string>;
    };
    const el = win.document?.querySelector?.(selector) ?? null;
    if (!el || typeof el !== "object") {
      return null;
    }
    const sym = Symbol.for("__fmv_inspector_dom_root_token__");
    const symToken = (el as Record<symbol, unknown>)[sym];
    const weakToken = win.__FMV_INSPECTOR_WEAK_TOKENS__?.get(el) ?? null;
    if (typeof symToken === "string" && weakToken === symToken) {
      return weakToken;
    }
    return "insp_root_ref_remounted";
  }, inspectorSelector);
}

export async function commitInspectorStagedEdit(
  root: Page | Frame,
  applyLocator: SemanticTargetLocator,
  options?: CommitInspectorStagedEditOptions,
): Promise<void> {
  const shouldAssertDomRoot = options?.assertDomRootPreserved !== false;
  const inspectorSelector = normalizeScopeSelector(options?.inspectorSelector ?? "#fm-inspector")!;

  const beforeToken = shouldAssertDomRoot
    ? await stampInspectorDomRootToken(root, inspectorSelector)
    : null;

  const target = resolveSemanticLocator(root, applyLocator);
  if (options?.via === "Ctrl+Enter") {
    await target.focus();
    await target.press("Control+Enter");
  } else {
    await target.click();
  }

  // Wait for any in-progress staged Apply transition to settle on both legacy InspectorFooter
  // and unified InspectorTemplate CommitBar + 2 animation frames.
  await pollCondition({
    timeoutMs: options?.timeoutMs ?? 5_000,
    pollIntervalMs: 25,
    onTimeoutMessage: () => "Timed out waiting for Inspector staged Apply state to finish.",
    check: async () => {
      return await root.evaluate((selector: string) => {
        const doc = (globalThis as any).document;
        const insp = doc?.querySelector?.(selector);
        if (!insp || typeof insp.querySelector !== "function") {
          return true;
        }
        if (insp.querySelector(".fm-inspector-spinner")) {
          return false;
        }
        const legacyBtn = insp.querySelector(".fm-inspector__action-btn--apply");
        if (((legacyBtn?.textContent ?? "") as string).trim().startsWith("Applying")) {
          return false;
        }
        const commitBtns = Array.from(
          insp.querySelectorAll?.(
            '.fm-inspector__commit-bar .fm-inspector__commit-btn, [data-slot="inspector-commit-bar"] button',
          ) ?? [],
        ) as Array<{ textContent?: string | null }>;
        if (commitBtns.some((b) => (b.textContent ?? "").trim().startsWith("Applying"))) {
          return false;
        }
        return true;
      }, inspectorSelector);
    },
  });
  await waitForAnimationFrames(root, 2);

  if (shouldAssertDomRoot) {
    const afterToken = await readInspectorDomRootToken(root, inspectorSelector);
    if (!beforeToken || !afterToken || beforeToken !== afterToken) {
      options?.runtimeCollector?.recordInspectorRootRemount?.(".fm-inspector");
    }
    verifyInspectorDomRootIdentity(beforeToken, afterToken);
  }
}

export async function setCodeMirrorContent(
  root: Page | Frame,
  slotId: string,
  text: string,
  options?: { readonly target?: SemanticTargetLocator },
): Promise<void> {
  const normalizedSlot = slotId.trim() || "script-editor";
  const appliedViaHook = await root.evaluate(
    (args: { slotId: string; text: string }) => {
      const hooks = (
        globalThis as unknown as {
          __FULLMAG_TEST_HOOKS__?: {
            getCodeMirrorView?: (slotId?: string) => {
              state?: { doc?: { length?: number } };
              dispatch?: (tr: {
                changes: { from: number; to: number; insert: string };
              }) => void;
            } | null;
          };
        }
      ).__FULLMAG_TEST_HOOKS__;
      const view =
        hooks?.getCodeMirrorView?.(args.slotId) ?? hooks?.getCodeMirrorView?.() ?? null;
      if (
        view &&
        typeof view.dispatch === "function" &&
        typeof view.state?.doc?.length === "number"
      ) {
        view.dispatch({
          changes: {
            from: 0,
            to: view.state.doc.length,
            insert: args.text,
          },
        });
        return true;
      }
      return false;
    },
    { slotId: normalizedSlot, text },
  );

  if (appliedViaHook) {
    return;
  }

  // Accessible DOM fallback on `.cm-content` when test hooks are disabled.
  const cmContent: Locator = options?.target
    ? resolveSemanticLocator(root, options.target)
    : root
        .locator(
          `[data-slot=${quoteCssAttributeValue(normalizedSlot)}] .cm-content, .cm-editor .cm-content, .cm-content`,
        )
        .first();

  await cmContent.click();
  try {
    await cmContent.fill(text);
  } catch {
    const ownerPage = resolveOwnerPage(root);
    await cmContent.press("ControlOrMeta+A");
    await cmContent.press("Backspace");
    await ownerPage.keyboard.insertText(text);
  }
}

export async function replaceCodeMirrorRange(
  root: Page | Frame,
  slotId: string,
  change: { readonly from: number; readonly to: number; readonly insert: string },
  options?: { readonly target?: SemanticTargetLocator },
): Promise<void> {
  const normalizedSlot = slotId.trim() || "script-editor";
  const appliedViaHook = await root.evaluate(
    (args: {
      slotId: string;
      from: number;
      to: number;
      insert: string;
    }) => {
      const hooks = (
        globalThis as unknown as {
          __FULLMAG_TEST_HOOKS__?: {
            getCodeMirrorView?: (slotId?: string) => {
              state?: { doc?: { length?: number } };
              dispatch?: (tr: {
                changes: { from: number; to: number; insert: string };
              }) => void;
            } | null;
          };
        }
      ).__FULLMAG_TEST_HOOKS__;
      const view =
        hooks?.getCodeMirrorView?.(args.slotId) ?? hooks?.getCodeMirrorView?.() ?? null;
      if (
        view &&
        typeof view.dispatch === "function" &&
        typeof view.state?.doc?.length === "number"
      ) {
        const docLen = view.state.doc.length;
        const safeFrom = Math.max(0, Math.min(docLen, args.from));
        const safeTo = Math.max(safeFrom, Math.min(docLen, args.to));
        view.dispatch({
          changes: {
            from: safeFrom,
            to: safeTo,
            insert: args.insert,
          },
        });
        return true;
      }
      return false;
    },
    {
      slotId: normalizedSlot,
      from: change.from,
      to: change.to,
      insert: change.insert,
    },
  );

  if (appliedViaHook) {
    return;
  }

  // Fallback: read existing text from `.cm-content`, apply slice replacement, and set content.
  const cmContent: Locator = options?.target
    ? resolveSemanticLocator(root, options.target)
    : root
        .locator(
          `[data-slot=${quoteCssAttributeValue(normalizedSlot)}] .cm-content, .cm-editor .cm-content, .cm-content`,
        )
        .first();
  const currentText = (await cmContent.textContent()) ?? "";
  const safeFrom = Math.max(0, Math.min(currentText.length, change.from));
  const safeTo = Math.max(safeFrom, Math.min(currentText.length, change.to));
  const nextText =
    currentText.slice(0, safeFrom) + change.insert + currentText.slice(safeTo);
  await setCodeMirrorContent(root, normalizedSlot, nextText, options);
}

async function applyViewport3DCameraViaHooks(
  root: Page | Frame,
  pose: Viewport3DCameraSnapshot,
): Promise<boolean> {
  const applied = await root.evaluate(async (rawPose: Viewport3DCameraSnapshot) => {
    const hooks = (
      globalThis as unknown as {
        __FULLMAG_TEST_HOOKS__?: {
          setViewport3DCamera?: (pose: {
            position: [number, number, number];
            target: [number, number, number];
            up?: [number, number, number];
            zoom?: number;
            projection?: "perspective" | "orthographic";
          }) => Promise<void>;
        };
      }
    ).__FULLMAG_TEST_HOOKS__;
    if (!hooks || typeof hooks.setViewport3DCamera !== "function") {
      return false;
    }
    const projection =
      rawPose.projection === "orthographic"
        ? "orthographic"
        : rawPose.projection === "perspective"
          ? "perspective"
          : undefined;
    await hooks.setViewport3DCamera({
      position: [rawPose.position[0], rawPose.position[1], rawPose.position[2]],
      target: [rawPose.target[0], rawPose.target[1], rawPose.target[2]],
      up: [rawPose.up[0], rawPose.up[1], rawPose.up[2]],
      ...(typeof rawPose.zoom === "number" ? { zoom: rawPose.zoom } : {}),
      ...(projection ? { projection } : {}),
    });
    return true;
  }, pose);

  if (applied) {
    await waitForAnimationFrames(root, 2);
  }
  return applied;
}

export async function pickViewport3D(
  root: Page | Frame,
  input: PickViewport3DInput,
  ctx?: StageExecutionContext,
): Promise<void> {
  const [u, v] = input.uv;
  if (
    typeof u !== "number" ||
    !Number.isFinite(u) ||
    u < 0 ||
    u > 1 ||
    typeof v !== "number" ||
    !Number.isFinite(v) ||
    v < 0 ||
    v > 1
  ) {
    throw new Error(
      `INVALID_VIEWPORT_UV: expected normalized uv in [0, 1], received [${String(u)}, ${String(v)}].`,
    );
  }

  if (input.cameraPose) {
    await applyViewport3DCameraViaHooks(root, input.cameraPose);
  }

  let canvasLocator: Locator;
  if (input.target) {
    const targetLoc = resolveSemanticLocator(root, input.target);
    const tag = await targetLoc
      .evaluate((el: { tagName?: string }) => (el.tagName ?? "").toLowerCase())
      .catch(() => "canvas");
    canvasLocator = tag === "canvas" ? targetLoc : targetLoc.locator("canvas").first();
  } else {
    canvasLocator = root.locator('[data-testid="viewport-3d"] canvas').first();
  }

  const box = await canvasLocator.boundingBox();
  if (!box || box.width <= 0 || box.height <= 0) {
    throw new Error(
      "VIEWPORT_3D_CANVAS_NOT_VISIBLE: [data-testid='viewport-3d'] canvas has no non-empty bounding box.",
    );
  }

  const localX = Math.min(Math.max(0.5, u * box.width), Math.max(0.5, box.width - 0.5));
  const localY = Math.min(Math.max(0.5, v * box.height), Math.max(0.5, box.height - 0.5));

  await canvasLocator.click({
    position: {
      x: localX,
      y: localY,
    },
  });

  if (input.expectedSelectedNames) {
    const expected = [...input.expectedSelectedNames];
    const baseUrl = resolveStageApiBaseUrl(root, ctx);
    const timeoutMs = ctx?.defaultBarrierTimeoutMs ?? 10_000;
    let lastObservedNames: string[] = [];

    await pollCondition({
      timeoutMs,
      pollIntervalMs: ctx?.pollIntervalMs ?? 40,
      onTimeoutMessage: () =>
        `VIEWPORT_3D_PICK_SELECTION_MISMATCH: expected selected object names ${JSON.stringify(expected)}, ` +
        `observed ${JSON.stringify(lastObservedNames)}.`,
      check: async () => {
        const observed = new Set<string>();

        if (baseUrl) {
          const selRes = await fetchStageApiV2Json<Record<string, unknown>>(
            baseUrl,
            "/v2/sessions/current/workspace/selection",
            ctx,
          );
          if (selRes.data) {
            if (Array.isArray(selRes.data.selected_object_names)) {
              for (const n of selRes.data.selected_object_names) {
                if (typeof n === "string" && n.trim()) observed.add(n.trim());
              }
            }
            const selectedObjectId =
              typeof selRes.data.selected_object_id === "string" &&
              selRes.data.selected_object_id.trim().length > 0
                ? selRes.data.selected_object_id.trim()
                : null;
            if (selectedObjectId) {
              const sceneRes = await fetchStageApiV2Json<Record<string, unknown>>(
                baseUrl,
                "/v2/sessions/current/model/scene",
                ctx,
              );
              const objects = Array.isArray(sceneRes.data?.objects)
                ? sceneRes.data.objects
                : [];
              let matchedName: string | null = null;
              for (const rawObj of objects) {
                if (rawObj && typeof rawObj === "object") {
                  const rec = rawObj as Record<string, unknown>;
                  if (rec.id === selectedObjectId || rec.object_id === selectedObjectId) {
                    matchedName =
                      typeof rec.name === "string" && rec.name.trim().length > 0
                        ? rec.name.trim()
                        : selectedObjectId;
                    break;
                  }
                }
              }
              observed.add(matchedName ?? selectedObjectId);
            }
          }
        }

        const domNames = await root
          .evaluate(() => {
            const doc = (globalThis as any).document;
            if (!doc || typeof doc.querySelectorAll !== "function") return [] as string[];
            const names: string[] = [];
            const rows = Array.from(
              doc.querySelectorAll(
                '[data-node-id][aria-selected="true"], [data-node-id][data-active="true"]',
              ) ?? [],
            ) as any[];
            for (const row of rows) {
              const label =
                row.getAttribute?.("aria-label")?.trim() ||
                (row.textContent ?? "").trim();
              if (label) names.push(label);
            }
            const inspTitle = (
              doc.querySelector?.(".fm-inspector__title")?.textContent ?? ""
            ).trim();
            if (inspTitle) names.push(inspTitle);
            return names;
          })
          .catch(() => [] as string[]);

        for (const n of domNames) {
          observed.add(n);
        }

        lastObservedNames = [...observed];
        if (expected.length === 0) {
          return lastObservedNames.length === 0;
        }
        return expected.every((want) => observed.has(want));
      },
    });
  }
}

export async function executeUiAction(
  root: Page | Frame,
  action: UiActionSpec,
  ctx?: StageExecutionContext,
): Promise<void> {
  switch (action.kind) {
    case "click": {
      const loc = resolveSemanticLocator(root, action.target);
      await loc.click({
        ...(action.button ? { button: action.button } : {}),
        ...(action.modifiers && action.modifiers.length > 0
          ? { modifiers: [...action.modifiers] }
          : {}),
        ...(action.position ? { position: action.position } : {}),
      });
      return;
    }

    case "double_click": {
      const loc = resolveSemanticLocator(root, action.target);
      await loc.dblclick({
        ...(action.modifiers && action.modifiers.length > 0
          ? { modifiers: [...action.modifiers] }
          : {}),
      });
      return;
    }

    case "hover": {
      const loc = resolveSemanticLocator(root, action.target);
      await loc.hover();
      return;
    }

    case "press_key": {
      const chord =
        action.modifiers && action.modifiers.length > 0 && !action.key.includes("+")
          ? `${action.modifiers.join("+")}+${action.key}`
          : action.key;
      if (action.target) {
        await resolveSemanticLocator(root, action.target).press(chord);
      } else {
        await resolveOwnerPage(root).keyboard.press(chord);
      }
      return;
    }

    case "fill_text": {
      const loc = resolveSemanticLocator(root, action.target);
      await loc.fill(action.value);
      if (action.submit_key) {
        await loc.press(action.submit_key);
      }
      return;
    }

    case "numeric_commit": {
      await commitNumericDraftInput(
        root,
        action.target,
        action.value,
        action.commit_via ?? "Enter",
      );
      return;
    }

    case "numeric_draft_typing": {
      const loc = resolveSemanticLocator(root, action.target);
      await loc.focus();
      await loc.fill(action.partial);
      return;
    }

    case "inspector_apply": {
      await commitInspectorStagedEdit(root, action.target, {
        via: action.via,
        assertDomRootPreserved: action.assert_dom_root_preserved,
        runtimeCollector: ctx?.runtimeCollector,
      });
      return;
    }

    case "codemirror_set":
    case "codemirror_set_doc": {
      await setCodeMirrorContent(root, action.slot ?? "script-editor", action.text, {
        target: action.target,
      });
      return;
    }

    case "codemirror_replace_range": {
      await replaceCodeMirrorRange(
        root,
        action.slot ?? "script-editor",
        {
          from: action.from,
          to: action.to,
          insert: action.insert,
        },
        { target: action.target },
      );
      return;
    }

    case "select_option": {
      const loc = resolveSemanticLocator(root, action.target);
      const tagName = await loc
        .evaluate((el: { tagName?: string }) => (el.tagName ?? "").toLowerCase())
        .catch(() => "");

      if (tagName === "select") {
        if (action.option_value !== undefined) {
          await loc.selectOption({ value: action.option_value });
        } else if (action.option_label !== undefined) {
          await loc.selectOption({ label: action.option_label });
        }
        return;
      }

      // Radix UI <SelectTrigger> portal workflow
      await loc.click();
      if (action.option_label !== undefined) {
        await root.getByRole("option", { name: action.option_label, exact: true }).click();
      } else if (action.option_value !== undefined) {
        const quoted = quoteCssAttributeValue(action.option_value);
        await root
          .locator(`[role="option"][data-value=${quoted}], [role="option"][value=${quoted}]`)
          .first()
          .click();
      }
      return;
    }

    case "toggle_switch": {
      const loc = resolveSemanticLocator(root, action.target);
      const readChecked = async (): Promise<boolean> => {
        const ariaChecked = await loc.getAttribute("aria-checked");
        if (ariaChecked === "true") return true;
        if (ariaChecked === "false") return false;
        const dataState = await loc.getAttribute("data-state");
        if (dataState === "checked") return true;
        if (dataState === "unchecked") return false;
        return await loc
          .evaluate((el: { checked?: boolean }) => Boolean(el.checked))
          .catch(() => false);
      };

      const current = await readChecked();
      if (action.expected_checked === undefined || current !== action.expected_checked) {
        await loc.click();
      }
      if (action.expected_checked !== undefined) {
        await pollCondition({
          timeoutMs: ctx?.defaultAssertionTimeoutMs ?? 3_000,
          pollIntervalMs: ctx?.pollIntervalMs ?? 25,
          onTimeoutMessage: () =>
            `TOGGLE_SWITCH_MISMATCH: expected switch checked=${String(action.expected_checked)}.`,
          check: async () => (await readChecked()) === action.expected_checked,
        });
      }
      return;
    }

    case "file_upload": {
      const resolvedPath = resolveSafeFixtureFilePath(ctx?.packageDir, action.fixture_path);
      const loc = resolveSemanticLocator(root, action.target);
      const isDirectFileInput = await loc
        .evaluate(
          (el: { tagName?: string; getAttribute?: (n: string) => string | null }) =>
            (el.tagName ?? "").toLowerCase() === "input" &&
            (el.getAttribute?.("type") ?? "").toLowerCase() === "file",
        )
        .catch(() => false);

      if (isDirectFileInput) {
        await loc.setInputFiles(resolvedPath);
        return;
      }

      const ownerPage = resolveOwnerPage(root);
      const chooserPromise = ownerPage.waitForEvent("filechooser", { timeout: 10_000 });
      await loc.click();
      const chooser = await chooserPromise;
      await chooser.setFiles(resolvedPath);
      return;
    }

    case "viewport3d_pick": {
      await pickViewport3D(
        root,
        {
          uv: action.uv,
          cameraPose: action.camera_pose,
          expectedSelectedNames: action.expected_selected_names,
          target: action.target,
        },
        ctx,
      );
      return;
    }

    case "viewport3d_orbit": {
      const applied = await applyViewport3DCameraViaHooks(root, action.camera_pose);
      if (!applied && action.delta_px) {
        const canvasLoc = action.target
          ? resolveSemanticLocator(root, action.target)
          : root.locator('[data-testid="viewport-3d"] canvas').first();
        const box = await canvasLoc.boundingBox();
        if (box && box.width > 0 && box.height > 0) {
          const ownerPage = resolveOwnerPage(root);
          let offsetX = 0;
          let offsetY = 0;
          if (isFrameTarget(root)) {
            const frameHandle = await root.frameElement().catch(() => null);
            const frameBox = await frameHandle?.boundingBox().catch(() => null);
            if (frameBox) {
              offsetX = frameBox.x;
              offsetY = frameBox.y;
            }
          }
          const startX = offsetX + box.x + box.width / 2;
          const startY = offsetY + box.y + box.height / 2;
          await ownerPage.mouse.move(startX, startY);
          await ownerPage.mouse.down();
          await ownerPage.mouse.move(
            startX + action.delta_px[0],
            startY + action.delta_px[1],
          );
          await ownerPage.mouse.up();
          await waitForAnimationFrames(root, 2);
        }
      }
      return;
    }

    case "noop_seal": {
      return;
    }
  }
}

async function captureViewport3dCanvasDecodedImage(
  root: Page | Frame,
  canvasLoc: Locator,
  canvasBox: GuardianBoundingBox,
): Promise<DecodedPngImage> {
  const locWithScreenshot = canvasLoc as unknown as {
    screenshot?: () => Promise<Buffer>;
  };
  if (typeof locWithScreenshot.screenshot === "function") {
    const png = await locWithScreenshot.screenshot();
    return decodePngRgba(png);
  }

  const ownerPage = resolveOwnerPage(root);
  let iframeOffset: GuardianBoundingBox | null = null;
  if (isFrameTarget(root)) {
    const handle = await root.frameElement().catch(() => null);
    const fBox = await handle?.boundingBox().catch(() => null);
    if (fBox) {
      iframeOffset = { x: fBox.x, y: fBox.y, width: fBox.width, height: fBox.height };
    }
  }
  const clip = resolveTargetScreenshotClip(canvasBox, iframeOffset);
  const pagePng = await ownerPage.screenshot();
  const decoded = decodePngRgba(pagePng);
  return cropPngRgba(decoded, clip);
}

export async function evaluateUiStageAssertion(
  root: Page | Frame,
  assertion: UiStageAssertionSpec,
  ctx?: StageExecutionContext,
): Promise<void> {
  const timeoutMs = ctx?.defaultAssertionTimeoutMs ?? 10_000;
  const pollIntervalMs = ctx?.pollIntervalMs ?? 40;

  switch (assertion.kind) {
    case "dom_text_contains": {
      const loc = resolveSemanticLocator(root, assertion.target);
      let lastText = "";
      await pollCondition({
        timeoutMs,
        pollIntervalMs,
        onTimeoutMessage: () =>
          assertion.absent
            ? `STAGE_ASSERTION_FAILED(dom_text_contains absent): element remained present with text '${lastText}'.`
            : `STAGE_ASSERTION_FAILED(dom_text_contains): expected '${String(assertion.text)}', observed '${lastText}'.`,
        check: async () => {
          const count = await loc.count();
          if (assertion.absent === true) {
            if (count === 0) return true;
            const visible = await loc.first().isVisible().catch(() => false);
            if (!visible) return true;
            lastText = ((await loc.first().textContent()) ?? "").trim();
            if (!assertion.text) {
              return lastText.length === 0;
            }
            return !lastText.includes(assertion.text);
          }

          if (count === 0) return false;
          lastText = (await loc.first().textContent()) ?? "";
          return assertion.text ? lastText.includes(assertion.text) : lastText.length > 0;
        },
      });
      return;
    }

    case "dom_visible": {
      const loc = resolveSemanticLocator(root, assertion.target);
      const wantVisible = assertion.expected ?? true;
      let observed = !wantVisible;
      await pollCondition({
        timeoutMs,
        pollIntervalMs,
        onTimeoutMessage: () =>
          `STAGE_ASSERTION_FAILED(dom_visible): expected visible=${String(wantVisible)}, observed=${String(observed)}.`,
        check: async () => {
          const count = await loc.count();
          observed = count > 0 ? await loc.first().isVisible().catch(() => false) : false;
          return observed === wantVisible;
        },
      });
      return;
    }

    case "dom_value_equals": {
      const loc = resolveSemanticLocator(root, assertion.target);
      const expectedStr = String(assertion.expected);
      let observed = "";
      await pollCondition({
        timeoutMs,
        pollIntervalMs,
        onTimeoutMessage: () =>
          `STAGE_ASSERTION_FAILED(dom_value_equals): expected '${expectedStr}', observed '${observed}'.`,
        check: async () => {
          const count = await loc.count();
          if (count === 0) return false;
          observed = await loc.first().inputValue().catch(() => "");
          if (observed === expectedStr) return true;
          if (typeof assertion.expected === "number" && observed.trim().length > 0) {
            const parsed = Number(observed.trim());
            return Number.isFinite(parsed) && parsed === assertion.expected;
          }
          return false;
        },
      });
      return;
    }

    case "dom_attribute_equals": {
      const loc = resolveSemanticLocator(root, assertion.target);
      let observed: string | null = null;
      await pollCondition({
        timeoutMs,
        pollIntervalMs,
        onTimeoutMessage: () =>
          `STAGE_ASSERTION_FAILED(dom_attribute_equals): attribute '${assertion.attribute}' expected ${JSON.stringify(assertion.expected)}, observed ${JSON.stringify(observed)}.`,
        check: async () => {
          const count = await loc.count();
          if (count === 0) return assertion.expected === null;
          observed = await loc.first().getAttribute(assertion.attribute);
          return observed === assertion.expected;
        },
      });
      return;
    }

    case "viewport_3d_healthy": {
      const minEntropy = assertion.min_pixel_entropy_bits ?? 0.15;
      let failureDetail = "3D canvas not ready";

      await pollCondition({
        timeoutMs,
        pollIntervalMs,
        onTimeoutMessage: () =>
          `VIEWPORT_3D_UNHEALTHY: ${failureDetail} (required entropy >= ${minEntropy} bits).`,
        check: async () => {
          const canvasLoc = root.locator('[data-testid="viewport-3d"] canvas').first();
          const box = await canvasLoc.boundingBox().catch(() => null);
          if (!box || box.width <= 0 || box.height <= 0) {
            failureDetail = "[data-testid='viewport-3d'] canvas is missing or zero-sized";
            return false;
          }

          const webglProbe = await root.evaluate(() => {
            const win = globalThis as unknown as {
              __fmvWebglContextLostCount?: number;
              __FULLMAG_TEST_HOOKS__?: {
                getWebGLHealth?: () => {
                  hasContext: boolean;
                  isContextLost: boolean;
                  drawingBuffer: [number, number];
                } | null;
              };
              document?: { querySelector?: (sel: string) => any };
            };
            if ((win.__fmvWebglContextLostCount ?? 0) > 0) {
              return { ok: false, reason: "webglcontextlost event recorded" };
            }
            const hookHealth = win.__FULLMAG_TEST_HOOKS__?.getWebGLHealth?.() ?? null;
            if (hookHealth) {
              if (!hookHealth.hasContext || hookHealth.isContextLost) {
                return { ok: false, reason: "WebGL context missing or lost" };
              }
              if (hookHealth.drawingBuffer[0] <= 0 || hookHealth.drawingBuffer[1] <= 0) {
                return { ok: false, reason: "WebGL drawingBuffer is 0x0" };
              }
              return { ok: true, reason: "" };
            }
            const canvas = win.document?.querySelector?.('[data-testid="viewport-3d"] canvas');
            if (canvas && typeof canvas.getContext === "function") {
              const gl = canvas.getContext("webgl2") ?? canvas.getContext("webgl");
              if (!gl || gl.isContextLost?.()) {
                return { ok: false, reason: "WebGL2 context unavailable or lost" };
              }
              if ((gl.drawingBufferWidth ?? 0) <= 0 || (gl.drawingBufferHeight ?? 0) <= 0) {
                return { ok: false, reason: "WebGL2 drawingBuffer is 0x0" };
              }
            }
            return { ok: true, reason: "" };
          });

          if (!webglProbe.ok) {
            failureDetail = webglProbe.reason;
            return false;
          }

          const decoded = await captureViewport3dCanvasDecodedImage(root, canvasLoc, box);
          const entropyBits = computeCanvasLuminanceEntropyFromImage(decoded);
          if (entropyBits <= 0) {
            failureDetail = "WebGL canvas rendered 100% uniform/transparent pixels";
            return false;
          }
          if (entropyBits < minEntropy) {
            failureDetail = `WebGL pixel luminance entropy ${entropyBits.toFixed(3)} bits < ${minEntropy} bits`;
            return false;
          }
          return true;
        },
      });
      return;
    }

    case "echarts_non_empty": {
      const loc = resolveSemanticLocator(root, assertion.target);
      let detail = "chart container not visible";
      await pollCondition({
        timeoutMs,
        pollIntervalMs,
        onTimeoutMessage: () => `STAGE_ASSERTION_FAILED(echarts_non_empty): ${detail}.`,
        check: async () => {
          const count = await loc.count();
          if (count === 0) {
            detail = "chart container absent";
            return false;
          }
          const visible = await loc.first().isVisible().catch(() => false);
          if (!visible) {
            detail = "chart container hidden";
            return false;
          }
          const probe = await loc.first().evaluate((el: any) => {
            if (el.getAttribute?.("data-has-series") === "false") {
              return { ok: false, reason: "data-has-series is false" };
            }
            const surface =
              (el.tagName ?? "").toLowerCase() === "canvas" ||
              (el.tagName ?? "").toLowerCase() === "svg"
                ? el
                : el.querySelector?.("canvas, svg");
            if (!surface) {
              return { ok: false, reason: "no rendered <canvas> or <svg> surface inside chart" };
            }
            const rect = surface.getBoundingClientRect?.();
            if (!rect || rect.width <= 8 || rect.height <= 8) {
              return { ok: false, reason: "chart surface dimensions <= 8x8 px" };
            }
            return { ok: true, reason: "" };
          });
          detail = probe.reason;
          return probe.ok;
        },
      });
      return;
    }

    case "inspector_clean": {
      const selector = normalizeScopeSelector(assertion.scope ?? "#fm-inspector")!;
      let detail = "inspector still dirty";
      await pollCondition({
        timeoutMs,
        pollIntervalMs,
        onTimeoutMessage: () => `STAGE_ASSERTION_FAILED(inspector_clean): ${detail}.`,
        check: async () => {
          const probe = await root.evaluate((sel: string) => {
            const doc = (globalThis as any).document;
            const insp = doc?.querySelector?.(sel);
            if (!insp) {
              return { ok: false, reason: `Inspector root '${sel}' is not mounted` };
            }
            if (insp.getAttribute?.("data-inspector-dirty") === "true") {
              return { ok: false, reason: "data-inspector-dirty is true" };
            }
            const bars = Array.from(
              insp.querySelectorAll?.(
                '.fm-inspector__action-bar, .fm-inspector__commit-bar, [data-slot="inspector-commit-bar"]',
              ) ?? [],
            ) as Array<{ getAttribute?: (name: string) => string | null }>;
            for (const bar of bars) {
              const tone = bar.getAttribute?.("data-tone") ?? "";
              if (tone === "draft" || tone === "error" || tone === "warn") {
                return { ok: false, reason: `Inspector commit/action bar data-tone is '${tone}'` };
              }
            }
            const statusIssue = insp.querySelector?.(
              ".fm-inspector__action-error, .fm-inspector__commit-status--error, .fm-inspector__commit-status--conflict, .fm-inspector__commit-status--dirty",
            );
            if (statusIssue && (statusIssue.textContent ?? "").trim().length > 0) {
              return {
                ok: false,
                reason: `Inspector status issue: ${(statusIssue.textContent ?? "").trim()}`,
              };
            }
            const invalidField = insp.querySelector?.('[aria-invalid="true"]');
            if (invalidField) {
              return { ok: false, reason: "Inspector contains [aria-invalid='true'] field" };
            }
            return { ok: true, reason: "" };
          }, selector);
          detail = probe.reason;
          return probe.ok;
        },
      });
      return;
    }
  }
}

export async function executeUiStage(
  root: Page | Frame,
  stage: UiStageSpec,
  ctx: StageExecutionContext = {},
): Promise<void> {
  const ownerPage = resolveOwnerPage(root);
  const tracker = attachStageMutationTracker(ownerPage);

  try {
    const baseline = await captureStageBaseline(root, ctx);
    const stageCtx: StageExecutionContext = {
      ...ctx,
      baseline,
      mutationTracker: tracker,
    };

    for (const setupAction of stage.setup_actions) {
      await executeUiAction(root, setupAction, stageCtx);
    }

    const shouldVerifyPostBarrierInspectorRoot =
      stage.seal_action.kind === "inspector_apply" &&
      stage.seal_action.assert_dom_root_preserved !== false;
    const inspectorSelector = normalizeScopeSelector("#fm-inspector")!;
    const preSealInspectorToken = shouldVerifyPostBarrierInspectorRoot
      ? await stampInspectorDomRootToken(root, inspectorSelector)
      : undefined;

    await executeUiAction(root, stage.seal_action, stageCtx);

    if (tracker.getLastSubmittedCommandId() && !stageCtx.lastSubmittedCommandId) {
      stageCtx.lastSubmittedCommandId = tracker.getLastSubmittedCommandId();
    }
    if (tracker.getLastSubmittedRunId() && !stageCtx.lastSubmittedRunId) {
      stageCtx.lastSubmittedRunId = tracker.getLastSubmittedRunId();
    }

    for (const barrier of stage.barriers) {
      await waitForApiV2Barrier(root, barrier, stageCtx);
    }

    if (shouldVerifyPostBarrierInspectorRoot) {
      await waitForAnimationFrames(root, 1);
      const postBarriersInspectorToken = await readInspectorDomRootToken(root, inspectorSelector);
      if (
        !preSealInspectorToken ||
        !postBarriersInspectorToken ||
        preSealInspectorToken !== postBarriersInspectorToken
      ) {
        stageCtx.runtimeCollector?.recordInspectorRootRemount?.(".fm-inspector");
      }
      verifyInspectorDomRootIdentity(preSealInspectorToken, postBarriersInspectorToken);
    }

    for (const assertion of stage.assertions) {
      await evaluateUiStageAssertion(root, assertion, stageCtx);
    }
  } finally {
    tracker.detach();
  }
}
