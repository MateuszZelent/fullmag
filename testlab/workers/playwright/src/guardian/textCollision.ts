import type {
  GuardianBoundingBox,
  GuardianFinding,
  GuardianTheme,
  VisualHygieneStatus,
} from "@testlab/contracts";

export interface OverflowElementEvaluationInput {
  readonly isOverflowTextSlot: boolean;
  readonly hasFullAccessibleTitle: boolean;
  readonly clientWidth: number;
  readonly scrollWidth: number;
  readonly clientHeight?: number;
  readonly scrollHeight?: number;
}

export interface CorruptedTextCandidate {
  readonly selector: string;
  readonly text: string;
  readonly rect?: GuardianBoundingBox | null;
}

export interface OverflowElementCandidate extends OverflowElementEvaluationInput {
  readonly selector: string;
  readonly rect?: GuardianBoundingBox | null;
}

export interface SiblingControlBox {
  readonly selector: string;
  readonly rect: GuardianBoundingBox;
}

export interface SiblingAabbCollision {
  readonly selectorA: string;
  readonly selectorB: string;
  readonly intersection: GuardianBoundingBox;
  readonly overlapArea: number;
}

export interface TextCollisionAuditSnapshot {
  readonly corruptedTexts: readonly CorruptedTextCandidate[];
  readonly overflowCandidates: readonly OverflowElementCandidate[];
  readonly siblingGroups: ReadonlyArray<readonly SiblingControlBox[]>;
}

export interface TextCollisionEngineContext {
  readonly stageId: string;
  readonly viewport: string;
  readonly theme: GuardianTheme;
  readonly reducedTransparency?: boolean;
  readonly iframeOffsetRect?: GuardianBoundingBox | null;
}

const CORRUPTED_VALUE_REGEX = /\bNaN\b|\bundefined\b|\[object Object\]|\bInfinity\b|-Infinity/;
const UNINTERPOLATED_TEMPLATE_REGEX = /\{\{[^}]+\}\}/;
const RAW_I18N_KEY_REGEX = /^[a-z]{2,16}(\.[a-z0-9_]+){2,}$/i;

/**
 * Evaluates text clipping against Fullmag's `[data-slot="overflow-text"]` contract (`RF-4`):
 * - If `scrollWidth <= clientWidth + 1` (and no vertical overflow), returns `"clean"`.
 * - If `isOverflowTextSlot && hasFullAccessibleTitle`:
 *   - `clientWidth / scrollWidth >= 0.55` -> `"clean"`
 *   - `clientWidth / scrollWidth < 0.55`  -> `"warning"` (`INTENTIONAL_ELLIPSIS_SEVERE_SQUEEZE`)
 * - Otherwise -> `"failed"` (`UNINTENDED_TEXT_CLIPPING`).
 */
export function evaluateOverflowElement(
  input: OverflowElementEvaluationInput,
): VisualHygieneStatus {
  const horizontalClipped = input.scrollWidth > input.clientWidth + 1;
  const verticalClipped =
    typeof input.scrollHeight === "number" &&
    typeof input.clientHeight === "number" &&
    input.scrollHeight > input.clientHeight + 1;

  if (!horizontalClipped && !verticalClipped) {
    return "clean";
  }

  if (input.isOverflowTextSlot && input.hasFullAccessibleTitle && !verticalClipped) {
    const visibleRatio = input.scrollWidth > 0 ? input.clientWidth / input.scrollWidth : 1;
    return visibleRatio >= 0.55 ? "clean" : "warning";
  }

  return "failed";
}

export function detectCorruptedTextValue(
  text: string,
): { readonly pattern: string; readonly match: string } | null {
  const corruptedMatch = CORRUPTED_VALUE_REGEX.exec(text);
  if (corruptedMatch) {
    return { pattern: "CORRUPTED_NUMBER_OR_OBJECT", match: corruptedMatch[0] };
  }
  const templateMatch = UNINTERPOLATED_TEMPLATE_REGEX.exec(text);
  if (templateMatch) {
    return { pattern: "UNINTERPOLATED_TEMPLATE", match: templateMatch[0] };
  }
  const trimmed = text.trim();
  if (
    trimmed.length >= 6 &&
    !trimmed.includes(" ") &&
    !/\.(py|ts|tsx|js|mjs|json|yaml|yml|fms|ovf|zarr|mx3|png)$/i.test(trimmed) &&
    RAW_I18N_KEY_REGEX.test(trimmed)
  ) {
    return { pattern: "RAW_I18N_KEY", match: trimmed };
  }
  return null;
}

export function detectSiblingAabbCollisions(
  siblings: readonly SiblingControlBox[],
  maxAllowedOverlapAreaPx2 = 4,
): SiblingAabbCollision[] {
  const collisions: SiblingAabbCollision[] = [];
  for (let i = 0; i < siblings.length; i += 1) {
    const a = siblings[i]!;
    if (a.rect.width <= 0 || a.rect.height <= 0) continue;
    for (let j = i + 1; j < siblings.length; j += 1) {
      const b = siblings[j]!;
      if (b.rect.width <= 0 || b.rect.height <= 0) continue;

      const x0 = Math.max(a.rect.x, b.rect.x);
      const y0 = Math.max(a.rect.y, b.rect.y);
      const x1 = Math.min(a.rect.x + a.rect.width, b.rect.x + b.rect.width);
      const y1 = Math.min(a.rect.y + a.rect.height, b.rect.y + b.rect.height);
      const overlapW = x1 - x0;
      const overlapH = y1 - y0;
      if (overlapW <= 0 || overlapH <= 0) continue;

      const overlapArea = overlapW * overlapH;
      if (overlapArea > maxAllowedOverlapAreaPx2) {
        collisions.push({
          selectorA: a.selector,
          selectorB: b.selector,
          intersection: {
            x: x0,
            y: y0,
            width: overlapW,
            height: overlapH,
          },
          overlapArea,
        });
      }
    }
  }
  return collisions;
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
 * Evaluates Engine 2 (`TextIntegrityAndCollisionEngine`) snapshot findings.
 */
export function evaluateTextCollisionSnapshot(
  snapshot: TextCollisionAuditSnapshot,
  ctx: TextCollisionEngineContext,
): GuardianFinding[] {
  const findings: GuardianFinding[] = [];

  for (const item of snapshot.corruptedTexts) {
    const hit = detectCorruptedTextValue(item.text);
    if (!hit) continue;
    findings.push({
      engine: "text_collision",
      code: "TEXT_VALUE_CORRUPTION",
      severity: "failed",
      viewport: ctx.viewport,
      theme: ctx.theme,
      ...(ctx.reducedTransparency !== undefined
        ? { reduced_transparency: ctx.reducedTransparency }
        : {}),
      stage_id: ctx.stageId,
      selector: item.selector,
      bounding_box: offsetBox(item.rect, ctx.iframeOffsetRect),
      measured_value: hit.match,
      threshold_value: "valid formatted UI text",
      message: `Corrupted text token '${hit.match}' (${hit.pattern}) visible in ${item.selector}`,
    });
  }

  for (const cand of snapshot.overflowCandidates) {
    const status = evaluateOverflowElement(cand);
    if (status === "warning") {
      const ratio = cand.scrollWidth > 0 ? Number((cand.clientWidth / cand.scrollWidth).toFixed(2)) : 0;
      findings.push({
        engine: "text_collision",
        code: "INTENTIONAL_ELLIPSIS_SEVERE_SQUEEZE",
        severity: "warning",
        viewport: ctx.viewport,
        theme: ctx.theme,
        ...(ctx.reducedTransparency !== undefined
          ? { reduced_transparency: ctx.reducedTransparency }
          : {}),
        stage_id: ctx.stageId,
        selector: cand.selector,
        bounding_box: offsetBox(cand.rect, ctx.iframeOffsetRect),
        measured_value: ratio,
        threshold_value: 0.55,
        message: `OverflowText severely squeezed (${cand.clientWidth}px / ${cand.scrollWidth}px = ${ratio} < 0.55) on ${cand.selector}`,
      });
    } else if (status === "failed") {
      findings.push({
        engine: "text_collision",
        code: "UNINTENDED_TEXT_CLIPPING",
        severity: "failed",
        viewport: ctx.viewport,
        theme: ctx.theme,
        ...(ctx.reducedTransparency !== undefined
          ? { reduced_transparency: ctx.reducedTransparency }
          : {}),
        stage_id: ctx.stageId,
        selector: cand.selector,
        bounding_box: offsetBox(cand.rect, ctx.iframeOffsetRect),
        measured_value: `${cand.clientWidth}/${cand.scrollWidth}`,
        threshold_value: "overflow-text + accessible title",
        message: `Unintended text clipping (${cand.scrollWidth}px > ${cand.clientWidth}px) without [data-slot='overflow-text'] title on ${cand.selector}`,
      });
    }
  }

  for (const group of snapshot.siblingGroups) {
    const collisions = detectSiblingAabbCollisions(group, 4);
    for (const col of collisions) {
      const roundedArea = Number(col.overlapArea.toFixed(1));
      findings.push({
        engine: "text_collision",
        code: "CONTROL_BOUNDING_BOX_COLLISION",
        severity: "failed",
        viewport: ctx.viewport,
        theme: ctx.theme,
        ...(ctx.reducedTransparency !== undefined
          ? { reduced_transparency: ctx.reducedTransparency }
          : {}),
        stage_id: ctx.stageId,
        selector: `${col.selectorA} <-> ${col.selectorB}`,
        bounding_box: offsetBox(col.intersection, ctx.iframeOffsetRect),
        measured_value: roundedArea,
        threshold_value: 4,
        message: `Sibling bounding-box collision (${roundedArea} px² > 4 px²) between ${col.selectorA} and ${col.selectorB}`,
      });
    }
  }

  return findings;
}
