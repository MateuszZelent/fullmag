import type {
  GuardianBoundingBox,
  GuardianFinding,
  GuardianTheme,
} from "@testlab/contracts";

export interface LandmarkGeometryEntry {
  readonly selector: string;
  readonly rect: GuardianBoundingBox;
  readonly collapsed?: boolean;
}

export interface InteractiveControlLayoutEntry {
  readonly selector: string;
  readonly rect: GuardianBoundingBox;
  readonly isPrimary?: boolean;
  readonly inNonScrollableOverflowHidden?: boolean;
  readonly occludedBySelector?: string | null;
}

export interface LayoutOcclusionAuditSnapshot {
  readonly innerWidth: number;
  readonly innerHeight: number;
  readonly scrollWidth: number;
  readonly isCoarsePointer: boolean;
  readonly landmarks: readonly LandmarkGeometryEntry[];
  readonly controls: readonly InteractiveControlLayoutEntry[];
}

export interface LayoutOcclusionEngineContext {
  readonly stageId: string;
  readonly viewport: string;
  readonly theme: GuardianTheme;
  readonly reducedTransparency?: boolean;
  readonly iframeOffsetRect?: GuardianBoundingBox | null;
}

function offsetBox(
  box: GuardianBoundingBox | null | undefined,
  offset: GuardianBoundingBox | null | undefined,
): GuardianBoundingBox | null {
  if (!box) return null;
  if (!offset) return box;
  return {
    x: box.x + offset.x,
    y: box.y + offset.y,
    width: box.width,
    height: box.height,
  };
}

/**
 * Evaluates Engine 3 (`ResponsivenessAndOcclusionEngine`):
 * - Horizontal document overflow (`scrollWidth > innerWidth + 1` -> `DOCUMENT_HORIZONTAL_OVERFLOW`)
 * - Starved primary landmarks (`< 180 px` wide or `< 240 px` tall -> `PRIMARY_WORKSPACE_STARVED`, `0` -> `ZERO_SIZED_PANEL`)
 * - Off-viewport primary controls (`OFF_VIEWPORT_PRIMARY_CONTROL`)
 * - Hit-test `elementsFromPoint(cx, cy)` occlusion (`Z_INDEX_HIT_OCCLUSION`)
 * - Tap target violations (`< 24×24 px` -> `"failed"`, `< 44×44 px` on `pointer: coarse` -> `"warning"`)
 */
export function evaluateLayoutOcclusionSnapshot(
  snapshot: LayoutOcclusionAuditSnapshot,
  ctx: LayoutOcclusionEngineContext,
): GuardianFinding[] {
  const findings: GuardianFinding[] = [];

  if (snapshot.scrollWidth > snapshot.innerWidth + 1) {
    findings.push({
      engine: "layout_occlusion",
      code: "DOCUMENT_HORIZONTAL_OVERFLOW",
      severity: "failed",
      viewport: ctx.viewport,
      theme: ctx.theme,
      ...(ctx.reducedTransparency !== undefined
        ? { reduced_transparency: ctx.reducedTransparency }
        : {}),
      stage_id: ctx.stageId,
      selector: "document.documentElement",
      bounding_box: offsetBox(
        { x: 0, y: 0, width: snapshot.innerWidth, height: Math.min(32, snapshot.innerHeight) },
        ctx.iframeOffsetRect,
      ),
      measured_value: snapshot.scrollWidth,
      threshold_value: snapshot.innerWidth + 1,
      message: `Horizontal page overflow: scrollWidth (${snapshot.scrollWidth}px) exceeds innerWidth (${snapshot.innerWidth}px)`,
    });
  }

  for (const landmark of snapshot.landmarks) {
    if (landmark.collapsed) continue;
    const w = Math.round(landmark.rect.width);
    const h = Math.round(landmark.rect.height);
    if (w <= 0 || h <= 0) {
      findings.push({
        engine: "layout_occlusion",
        code: "ZERO_SIZED_PANEL",
        severity: "failed",
        viewport: ctx.viewport,
        theme: ctx.theme,
        ...(ctx.reducedTransparency !== undefined
          ? { reduced_transparency: ctx.reducedTransparency }
          : {}),
        stage_id: ctx.stageId,
        selector: landmark.selector,
        bounding_box: offsetBox(landmark.rect, ctx.iframeOffsetRect),
        measured_value: `${w}x${h}`,
        threshold_value: ">=180x240",
        message: `Uncollapsed panel ${landmark.selector} has zero size (${w}×${h}px)`,
      });
      continue;
    }

    const isStarvedHeight = snapshot.innerHeight >= 768 && h < 240;
    if (w < 180 || isStarvedHeight) {
      findings.push({
        engine: "layout_occlusion",
        code: "PRIMARY_WORKSPACE_STARVED",
        severity: "failed",
        viewport: ctx.viewport,
        theme: ctx.theme,
        ...(ctx.reducedTransparency !== undefined
          ? { reduced_transparency: ctx.reducedTransparency }
          : {}),
        stage_id: ctx.stageId,
        selector: landmark.selector,
        bounding_box: offsetBox(landmark.rect, ctx.iframeOffsetRect),
        measured_value: `${w}x${h}`,
        threshold_value: snapshot.innerHeight >= 768 ? "180x240" : "180px width",
        message: `Primary landmark ${landmark.selector} is starved (${w}×${h}px)`,
      });
    }
  }

  for (const ctrl of snapshot.controls) {
    const right = ctrl.rect.x + ctrl.rect.width;
    const bottom = ctrl.rect.y + ctrl.rect.height;
    const isOutOfBounds =
      ctrl.rect.x < -1 ||
      ctrl.rect.y < -1 ||
      right > snapshot.innerWidth + 1 ||
      bottom > snapshot.innerHeight + 1;

    if (isOutOfBounds && (ctrl.isPrimary || ctrl.inNonScrollableOverflowHidden)) {
      findings.push({
        engine: "layout_occlusion",
        code: "OFF_VIEWPORT_PRIMARY_CONTROL",
        severity: "failed",
        viewport: ctx.viewport,
        theme: ctx.theme,
        ...(ctx.reducedTransparency !== undefined
          ? { reduced_transparency: ctx.reducedTransparency }
          : {}),
        stage_id: ctx.stageId,
        selector: ctrl.selector,
        bounding_box: offsetBox(ctrl.rect, ctx.iframeOffsetRect),
        measured_value: `(${Math.round(ctrl.rect.x)},${Math.round(ctrl.rect.y)})..(${Math.round(right)},${Math.round(bottom)})`,
        threshold_value: `0..${snapshot.innerWidth}x0..${snapshot.innerHeight}`,
        message: `Interactive control ${ctrl.selector} overflows non-scrollable viewport bounds`,
      });
    }

    if (ctrl.occludedBySelector) {
      findings.push({
        engine: "layout_occlusion",
        code: "Z_INDEX_HIT_OCCLUSION",
        severity: "failed",
        viewport: ctx.viewport,
        theme: ctx.theme,
        ...(ctx.reducedTransparency !== undefined
          ? { reduced_transparency: ctx.reducedTransparency }
          : {}),
        stage_id: ctx.stageId,
        selector: ctrl.selector,
        bounding_box: offsetBox(ctrl.rect, ctx.iframeOffsetRect),
        measured_value: ctrl.occludedBySelector,
        threshold_value: ctrl.selector,
        message: `Interactive control ${ctrl.selector} center hit-test is occluded by ${ctrl.occludedBySelector}`,
      });
    }

    const w = ctrl.rect.width;
    const h = ctrl.rect.height;
    if (w > 0 && h > 0) {
      if (w < 24 || h < 24) {
        findings.push({
          engine: "layout_occlusion",
          code: "TARGET_SIZE_BELOW_WCAG_AA_24PX",
          severity: "failed",
          viewport: ctx.viewport,
          theme: ctx.theme,
          ...(ctx.reducedTransparency !== undefined
            ? { reduced_transparency: ctx.reducedTransparency }
            : {}),
          stage_id: ctx.stageId,
          selector: ctrl.selector,
          bounding_box: offsetBox(ctrl.rect, ctx.iframeOffsetRect),
          measured_value: `${Math.round(w)}x${Math.round(h)}`,
          threshold_value: "24x24",
          message: `Interactive target ${ctrl.selector} (${Math.round(w)}×${Math.round(h)}px) violates WCAG 2.2 AA 24×24px minimum`,
        });
      } else if (snapshot.isCoarsePointer && (w < 44 || h < 44)) {
        findings.push({
          engine: "layout_occlusion",
          code: "TARGET_SIZE_COARSE_BELOW_44PX",
          severity: "warning",
          viewport: ctx.viewport,
          theme: ctx.theme,
          ...(ctx.reducedTransparency !== undefined
            ? { reduced_transparency: ctx.reducedTransparency }
            : {}),
          stage_id: ctx.stageId,
          selector: ctrl.selector,
          bounding_box: offsetBox(ctrl.rect, ctx.iframeOffsetRect),
          measured_value: `${Math.round(w)}x${Math.round(h)}`,
          threshold_value: "44x44",
          message: `Coarse-pointer target ${ctrl.selector} (${Math.round(w)}×${Math.round(h)}px) is smaller than recommended 44×44px`,
        });
      }
    }
  }

  return findings;
}
