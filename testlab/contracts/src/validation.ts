import { validateAssertionLimitOverrides, validateManifestSweep } from "./assertion-limits.js";
import YAML from "yaml";

import {
  VALID_FMS_RESTORE_MODES,
  VALID_FUNCTIONAL_VERDICTS,
  VALID_GUARDIAN_CHECKPOINTS,
  VALID_GUARDIAN_THEMES,
  VALID_SEMANTIC_TARGET_STRATEGIES,
  VALID_STAGE_BARRIER_KINDS,
  VALID_UI_ACTION_KINDS,
  VALID_UI_STAGE_ASSERTION_KINDS,
  VALID_VISUAL_HYGIENE_STATUSES,
  VALID_WEBGL_PROFILES,
  type EvidenceTier,
  type ExecutionAdapter,
  type ExecutionLane,
  type Field3dInvarianceKind,
  type FmsRestoreMode,
  type FunctionalVerdict,
  type GuardianCheckpointKind,
  type GuardianExpectedHttpError,
  type GuardianTheme,
  type NumericCloseAssertion,
  type ParityCloseAssertion,
  type PhysicsBaselineSource,
  type ProductArea,
  type ResourceKind,
  type ScenarioAssertion,
  type ScenarioDraftInput,
  type ScenarioEntrypoint,
  type ScenarioInputRef,
  type ScenarioManifestV1,
  type ScenarioMode,
  type ScenarioSchemaVersion,
  type ScenarioStep,
  type ScenarioTestLayout,
  type SemanticTargetLocator,
  type StageBarrierKind,
  type StageBarrierSpec,
  type SweepApplicationScope,
  type TargetRefKind,
  type TestLevel,
  type ToleranceProfileId,
  type UiActionKind,
  type UiActionSpec,
  type UiGuardianPolicy,
  type UiKeyModifier,
  type UiLocator,
  type UiScope,
  type UiSeedSpec,
  type UiStageAssertionKind,
  type UiStageAssertionSpec,
  type UiStageSpec,
  type ValidationIssue,
  type Viewport3DCameraSnapshot,
  type VisualHygieneVerdict,
  type WebGlProfile,
  type WorkerType,
} from "./types.js";
import { canonicalizeScenarioYaml } from "./yaml.js";

const SCENARIO_ID_RE = /^[a-z0-9][a-z0-9_-]{1,63}$/;
const IDENTIFIER_RE = /^[a-zA-Z0-9][a-zA-Z0-9_-]{0,63}$/;
const SHA256_RE = /^[a-f0-9]{64}$/;
const VALID_INPUT_SOURCES = new Set(["fixture", "artifact_store"]);

function isPlainObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

export function isSafeRelativePath(rawPath: string): boolean {
  const normalized = rawPath.replace(/\\/g, "/").trim();
  if (!normalized || normalized.includes("\0") || normalized.startsWith("/")) {
    return false;
  }
  if (/^[a-zA-Z]:/.test(normalized)) {
    return false;
  }
  const segments = normalized.split("/");
  return segments.every((seg) => seg !== "" && seg !== "." && seg !== "..");
}

export function isSafePackageRelativePath(rawPath: unknown): rawPath is string {
  if (typeof rawPath !== "string") {
    return false;
  }
  const trimmed = rawPath.trim();
  if (
    !trimmed ||
    trimmed.includes("\0") ||
    trimmed.includes("\\") ||
    trimmed.startsWith("/") ||
    /^[a-zA-Z]:/.test(trimmed) ||
    trimmed.includes("://")
  ) {
    return false;
  }
  const segments = trimmed.split("/");
  return segments.every((seg) => seg !== "" && seg !== "." && seg !== "..");
}

const VIEWPORT_SPEC_RE = /^([1-9]\d*)x([1-9]\d*)$/;
const VALID_UI_KEY_MODIFIERS = new Set<UiKeyModifier>([
  "Alt",
  "Control",
  "ControlOrMeta",
  "Meta",
  "Shift",
]);
const VALID_WORKSPACE_BARRIER_RESOURCES = new Set([
  "selection",
  "layout",
  "ribbon",
  "visualization",
]);

function isNonEmptyTrimmedString(value: unknown): value is string {
  return typeof value === "string" && value.trim().length > 0;
}

function isFiniteTriple(value: unknown): value is readonly [number, number, number] {
  return (
    Array.isArray(value) &&
    value.length === 3 &&
    value.every((n) => typeof n === "number" && Number.isFinite(n))
  );
}

function validateCameraSnapshot(
  raw: unknown,
  fieldPrefix: string,
  errors: ValidationIssue[],
): Viewport3DCameraSnapshot | null {
  if (!isPlainObject(raw)) {
    errors.push({
      field: fieldPrefix,
      code: "INVALID_CAMERA_POSE",
      message: "camera_pose musi być obiektem z polami position, target oraz up.",
    });
    return null;
  }
  let ok = true;
  if (!isFiniteTriple(raw.position)) {
    ok = false;
    errors.push({
      field: `${fieldPrefix}.position`,
      code: "INVALID_CAMERA_POSE",
      message: "camera_pose.position musi być trójką skończonych liczb [x, y, z].",
    });
  }
  if (!isFiniteTriple(raw.target)) {
    ok = false;
    errors.push({
      field: `${fieldPrefix}.target`,
      code: "INVALID_CAMERA_POSE",
      message: "camera_pose.target musi być trójką skończonych liczb [x, y, z].",
    });
  }
  if (!isFiniteTriple(raw.up)) {
    ok = false;
    errors.push({
      field: `${fieldPrefix}.up`,
      code: "INVALID_CAMERA_POSE",
      message: "camera_pose.up musi być trójką skończonych liczb [x, y, z].",
    });
  }
  if (raw.zoom !== undefined && !(typeof raw.zoom === "number" && Number.isFinite(raw.zoom) && raw.zoom > 0)) {
    ok = false;
    errors.push({
      field: `${fieldPrefix}.zoom`,
      code: "INVALID_CAMERA_POSE",
      message: "camera_pose.zoom musi być dodatnią liczbą skończoną.",
    });
  }
  if (raw.projection !== undefined && !isNonEmptyTrimmedString(raw.projection)) {
    ok = false;
    errors.push({
      field: `${fieldPrefix}.projection`,
      code: "INVALID_CAMERA_POSE",
      message: "camera_pose.projection musi być niepustym tekstem.",
    });
  }
  if (!ok) {
    return null;
  }
  const position = raw.position as readonly [number, number, number];
  const target = raw.target as readonly [number, number, number];
  const up = raw.up as readonly [number, number, number];
  return {
    position: [position[0], position[1], position[2]],
    target: [target[0], target[1], target[2]],
    up: [up[0], up[1], up[2]],
    ...(typeof raw.zoom === "number" ? { zoom: raw.zoom } : {}),
    ...(isNonEmptyTrimmedString(raw.projection) ? { projection: raw.projection.trim() } : {}),
  };
}

function validateSemanticTargetLocator(
  raw: unknown,
  fieldPrefix: string,
  errors: ValidationIssue[],
): SemanticTargetLocator | null {
  if (!isPlainObject(raw)) {
    errors.push({
      field: fieldPrefix,
      code: "INVALID_SEMANTIC_LOCATOR",
      message: "Lokator semantyczny UI wymaga obiektu ze strategią z §3.3.",
    });
    return null;
  }
  const strategy = raw.strategy;
  if (
    typeof strategy !== "string" ||
    !(VALID_SEMANTIC_TARGET_STRATEGIES as readonly string[]).includes(strategy)
  ) {
    errors.push({
      field: `${fieldPrefix}.strategy`,
      code: "INVALID_LOCATOR_STRATEGY",
      message: `Nieznana strategia lokatora '${String(strategy)}'. Dozwolone: ${VALID_SEMANTIC_TARGET_STRATEGIES.join(", ")}.`,
    });
    return null;
  }

  let scope: string | undefined;
  if (raw.scope !== undefined) {
    if (!isNonEmptyTrimmedString(raw.scope)) {
      errors.push({
        field: `${fieldPrefix}.scope`,
        code: "INVALID_LOCATOR_SCOPE",
        message: "Opcjonalne pole scope w lokatorze musi być niepustym tekstem.",
      });
      return null;
    }
    scope = raw.scope.trim();
  }

  switch (strategy as SemanticTargetLocator["strategy"]) {
    case "action_id": {
      if (!isNonEmptyTrimmedString(raw.action_id)) {
        errors.push({
          field: `${fieldPrefix}.action_id`,
          code: "INVALID_LOCATOR_ACTION_ID",
          message: "Strategia 'action_id' wymaga niepustego pola action_id.",
        });
        return null;
      }
      return {
        strategy: "action_id",
        action_id: raw.action_id.trim(),
        ...(scope ? { scope } : {}),
      };
    }
    case "command_id": {
      if (!isNonEmptyTrimmedString(raw.command_id)) {
        errors.push({
          field: `${fieldPrefix}.command_id`,
          code: "INVALID_LOCATOR_COMMAND_ID",
          message: "Strategia 'command_id' wymaga niepustego pola command_id.",
        });
        return null;
      }
      return {
        strategy: "command_id",
        command_id: raw.command_id.trim(),
        ...(scope ? { scope } : {}),
      };
    }
    case "scene_node": {
      const hasLabel = raw.label !== undefined;
      const hasNodeId = raw.node_id !== undefined;
      const label = isNonEmptyTrimmedString(raw.label) ? raw.label.trim() : undefined;
      const nodeId = isNonEmptyTrimmedString(raw.node_id) ? raw.node_id.trim() : undefined;
      if ((hasLabel && !label) || (hasNodeId && !nodeId) || (!label && !nodeId)) {
        errors.push({
          field: fieldPrefix,
          code: "INVALID_LOCATOR_SCENE_NODE",
          message: "Strategia 'scene_node' wymaga niepustego pola label lub node_id.",
        });
        return null;
      }
      let nodeKind: string | undefined;
      if (raw.node_kind !== undefined) {
        if (!isNonEmptyTrimmedString(raw.node_kind)) {
          errors.push({
            field: `${fieldPrefix}.node_kind`,
            code: "INVALID_LOCATOR_SCENE_NODE",
            message: "Pole node_kind w strategii 'scene_node' musi być niepustym tekstem.",
          });
          return null;
        }
        nodeKind = raw.node_kind.trim();
      }
      let nodePath: readonly string[] | undefined;
      if (raw.path !== undefined) {
        if (!Array.isArray(raw.path) || !raw.path.every(isNonEmptyTrimmedString)) {
          errors.push({
            field: `${fieldPrefix}.path`,
            code: "INVALID_LOCATOR_SCENE_NODE",
            message: "Pole path w strategii 'scene_node' musi być tablicą niepustych nazw.",
          });
          return null;
        }
        nodePath = raw.path.map((p) => p.trim());
      }
      return {
        strategy: "scene_node",
        ...(label ? { label } : {}),
        ...(nodeId ? { node_id: nodeId } : {}),
        ...(nodeKind ? { node_kind: nodeKind } : {}),
        ...(nodePath ? { path: nodePath } : {}),
        ...(scope ? { scope } : {}),
      };
    }
    case "scoped_testid": {
      if (!isNonEmptyTrimmedString(raw.testid)) {
        errors.push({
          field: `${fieldPrefix}.testid`,
          code: "INVALID_LOCATOR_TESTID",
          message: "Strategia 'scoped_testid' wymaga niepustego pola testid.",
        });
        return null;
      }
      let slot: string | undefined;
      if (raw.slot !== undefined) {
        if (!isNonEmptyTrimmedString(raw.slot)) {
          errors.push({
            field: `${fieldPrefix}.slot`,
            code: "INVALID_LOCATOR_SLOT",
            message: "Pole slot w strategii 'scoped_testid' musi być niepustym tekstem.",
          });
          return null;
        }
        slot = raw.slot.trim();
      }
      return {
        strategy: "scoped_testid",
        ...(scope ? { scope } : {}),
        testid: raw.testid.trim(),
        ...(slot ? { slot } : {}),
      };
    }
    case "aria_role": {
      if (!isNonEmptyTrimmedString(raw.role)) {
        errors.push({
          field: `${fieldPrefix}.role`,
          code: "INVALID_LOCATOR_ROLE",
          message: "Strategia 'aria_role' wymaga niepustego pola role.",
        });
        return null;
      }
      let name: string | undefined;
      if (raw.name !== undefined) {
        if (!isNonEmptyTrimmedString(raw.name)) {
          errors.push({
            field: `${fieldPrefix}.name`,
            code: "INVALID_LOCATOR_NAME",
            message: "Opcjonalne pole name w strategii 'aria_role' musi być niepustym tekstem.",
          });
          return null;
        }
        name = raw.name.trim();
      }
      if (raw.exact !== undefined && typeof raw.exact !== "boolean") {
        errors.push({
          field: `${fieldPrefix}.exact`,
          code: "INVALID_LOCATOR_EXACT",
          message: "Opcjonalne pole exact w strategii 'aria_role' musi być wartością logiczną.",
        });
        return null;
      }
      return {
        strategy: "aria_role",
        ...(scope ? { scope } : {}),
        role: raw.role.trim(),
        ...(name ? { name } : {}),
        ...(typeof raw.exact === "boolean" ? { exact: raw.exact } : {}),
      };
    }
    case "form_label": {
      if (!isNonEmptyTrimmedString(raw.label)) {
        errors.push({
          field: `${fieldPrefix}.label`,
          code: "INVALID_LOCATOR_LABEL",
          message: "Strategia 'form_label' wymaga niepustego pola label.",
        });
        return null;
      }
      if (raw.exact !== undefined && typeof raw.exact !== "boolean") {
        errors.push({
          field: `${fieldPrefix}.exact`,
          code: "INVALID_LOCATOR_EXACT",
          message: "Opcjonalne pole exact w strategii 'form_label' musi być wartością logiczną.",
        });
        return null;
      }
      return {
        strategy: "form_label",
        ...(scope ? { scope } : {}),
        label: raw.label.trim(),
        ...(typeof raw.exact === "boolean" ? { exact: raw.exact } : {}),
      };
    }
    case "css_fallback": {
      if (!isNonEmptyTrimmedString(raw.selector)) {
        errors.push({
          field: `${fieldPrefix}.selector`,
          code: "INVALID_LOCATOR_SELECTOR",
          message: "Strategia 'css_fallback' wymaga niepustego pola selector.",
        });
        return null;
      }
      let warningReason: string | undefined;
      if (raw.warning_reason !== undefined) {
        if (!isNonEmptyTrimmedString(raw.warning_reason)) {
          errors.push({
            field: `${fieldPrefix}.warning_reason`,
            code: "INVALID_LOCATOR_WARNING_REASON",
            message: "Opcjonalne pole warning_reason musi być niepustym tekstem.",
          });
          return null;
        }
        warningReason = raw.warning_reason.trim();
      }
      return {
        strategy: "css_fallback",
        ...(scope ? { scope } : {}),
        selector: raw.selector.trim(),
        ...(warningReason ? { warning_reason: warningReason } : {}),
      };
    }
  }
}

function validateOptionalModifiers(
  raw: unknown,
  fieldPrefix: string,
  errors: ValidationIssue[],
): readonly UiKeyModifier[] | undefined {
  if (raw === undefined) {
    return undefined;
  }
  if (
    !Array.isArray(raw) ||
    !raw.every((m) => typeof m === "string" && VALID_UI_KEY_MODIFIERS.has(m as UiKeyModifier))
  ) {
    errors.push({
      field: `${fieldPrefix}.modifiers`,
      code: "INVALID_ACTION_MODIFIERS",
      message: "Pole modifiers musi być tablicą dozwolonych modyfikatorów klawiatury.",
    });
    return undefined;
  }
  return [...(raw as UiKeyModifier[])];
}

function validateUiActionSpec(
  raw: unknown,
  fieldPrefix: string,
  errors: ValidationIssue[],
): UiActionSpec | null {
  if (!isPlainObject(raw)) {
    errors.push({
      field: fieldPrefix,
      code: "INVALID_UI_ACTION",
      message: "Akcja etapu UI musi być obiektem JSON.",
    });
    return null;
  }
  const kind = raw.kind;
  if (typeof kind !== "string" || !(VALID_UI_ACTION_KINDS as readonly string[]).includes(kind)) {
    errors.push({
      field: `${fieldPrefix}.kind`,
      code: "UNKNOWN_UI_ACTION_KIND",
      message: `Nieznany typ akcji UI '${String(kind)}'.`,
    });
    return null;
  }

  switch (kind as UiActionKind) {
    case "click": {
      const target = validateSemanticTargetLocator(raw.target, `${fieldPrefix}.target`, errors);
      const modifiers = validateOptionalModifiers(raw.modifiers, fieldPrefix, errors);
      let button: "left" | "right" | "middle" | undefined;
      if (raw.button !== undefined) {
        if (raw.button !== "left" && raw.button !== "right" && raw.button !== "middle") {
          errors.push({
            field: `${fieldPrefix}.button`,
            code: "INVALID_ACTION_BUTTON",
            message: "Pole button musi mieć wartość 'left', 'right' lub 'middle'.",
          });
        } else {
          button = raw.button;
        }
      }
      let position: { readonly x: number; readonly y: number } | undefined;
      if (raw.position !== undefined) {
        if (
          !isPlainObject(raw.position) ||
          typeof raw.position.x !== "number" ||
          !Number.isFinite(raw.position.x) ||
          typeof raw.position.y !== "number" ||
          !Number.isFinite(raw.position.y)
        ) {
          errors.push({
            field: `${fieldPrefix}.position`,
            code: "INVALID_ACTION_POSITION",
            message: "Pole position musi zawierać skończone współrzędne { x, y }.",
          });
        } else {
          position = { x: raw.position.x, y: raw.position.y };
        }
      }
      if (!target) return null;
      return {
        kind: "click",
        target,
        ...(button ? { button } : {}),
        ...(modifiers ? { modifiers } : {}),
        ...(position ? { position } : {}),
      };
    }
    case "double_click": {
      const target = validateSemanticTargetLocator(raw.target, `${fieldPrefix}.target`, errors);
      const modifiers = validateOptionalModifiers(raw.modifiers, fieldPrefix, errors);
      if (!target) return null;
      return {
        kind: "double_click",
        target,
        ...(modifiers ? { modifiers } : {}),
      };
    }
    case "hover": {
      const target = validateSemanticTargetLocator(raw.target, `${fieldPrefix}.target`, errors);
      if (!target) return null;
      return { kind: "hover", target };
    }
    case "press_key": {
      if (!isNonEmptyTrimmedString(raw.key)) {
        errors.push({
          field: `${fieldPrefix}.key`,
          code: "INVALID_ACTION_KEY",
          message: "Akcja 'press_key' wymaga niepustego pola key.",
        });
        return null;
      }
      const target =
        raw.target !== undefined
          ? validateSemanticTargetLocator(raw.target, `${fieldPrefix}.target`, errors)
          : undefined;
      const modifiers = validateOptionalModifiers(raw.modifiers, fieldPrefix, errors);
      if (raw.target !== undefined && !target) return null;
      return {
        kind: "press_key",
        key: raw.key.trim(),
        ...(target ? { target } : {}),
        ...(modifiers ? { modifiers } : {}),
      };
    }
    case "fill_text": {
      const target = validateSemanticTargetLocator(raw.target, `${fieldPrefix}.target`, errors);
      if (typeof raw.value !== "string") {
        errors.push({
          field: `${fieldPrefix}.value`,
          code: "INVALID_ACTION_VALUE",
          message: "Akcja 'fill_text' wymaga pola tekstowego value.",
        });
        return null;
      }
      if (raw.submit_key !== undefined && !isNonEmptyTrimmedString(raw.submit_key)) {
        errors.push({
          field: `${fieldPrefix}.submit_key`,
          code: "INVALID_ACTION_KEY",
          message: "Opcjonalne pole submit_key musi być niepustym tekstem.",
        });
        return null;
      }
      if (!target) return null;
      return {
        kind: "fill_text",
        target,
        value: raw.value,
        ...(isNonEmptyTrimmedString(raw.submit_key) ? { submit_key: raw.submit_key.trim() } : {}),
      };
    }
    case "numeric_commit": {
      const target = validateSemanticTargetLocator(raw.target, `${fieldPrefix}.target`, errors);
      if (!isNonEmptyTrimmedString(raw.value)) {
        errors.push({
          field: `${fieldPrefix}.value`,
          code: "INVALID_ACTION_VALUE",
          message: "Akcja 'numeric_commit' wymaga niepustego ciągu liczbowego value.",
        });
        return null;
      }
      if (raw.commit_via !== undefined && raw.commit_via !== "Enter" && raw.commit_via !== "blur") {
        errors.push({
          field: `${fieldPrefix}.commit_via`,
          code: "INVALID_COMMIT_VIA",
          message: "Pole commit_via w 'numeric_commit' musi mieć wartość 'Enter' albo 'blur'.",
        });
        return null;
      }
      if (!target) return null;
      return {
        kind: "numeric_commit",
        target,
        value: raw.value.trim(),
        ...(raw.commit_via === "Enter" || raw.commit_via === "blur"
          ? { commit_via: raw.commit_via }
          : {}),
      };
    }
    case "numeric_draft_typing": {
      const target = validateSemanticTargetLocator(raw.target, `${fieldPrefix}.target`, errors);
      if (typeof raw.partial !== "string") {
        errors.push({
          field: `${fieldPrefix}.partial`,
          code: "INVALID_ACTION_VALUE",
          message: "Akcja 'numeric_draft_typing' wymaga pola tekstowego partial.",
        });
        return null;
      }
      if (!target) return null;
      return {
        kind: "numeric_draft_typing",
        target,
        partial: raw.partial,
      };
    }
    case "inspector_apply": {
      const target = validateSemanticTargetLocator(raw.target, `${fieldPrefix}.target`, errors);
      if (raw.via !== undefined && raw.via !== "click" && raw.via !== "Ctrl+Enter") {
        errors.push({
          field: `${fieldPrefix}.via`,
          code: "INVALID_INSPECTOR_APPLY_VIA",
          message: "Pole via w 'inspector_apply' musi mieć wartość 'click' albo 'Ctrl+Enter'.",
        });
        return null;
      }
      if (
        raw.assert_dom_root_preserved !== undefined &&
        typeof raw.assert_dom_root_preserved !== "boolean"
      ) {
        errors.push({
          field: `${fieldPrefix}.assert_dom_root_preserved`,
          code: "INVALID_INSPECTOR_APPLY_FLAG",
          message: "Pole assert_dom_root_preserved musi być wartością logiczną.",
        });
        return null;
      }
      if (!target) return null;
      return {
        kind: "inspector_apply",
        target,
        ...(raw.via === "click" || raw.via === "Ctrl+Enter" ? { via: raw.via } : {}),
        ...(typeof raw.assert_dom_root_preserved === "boolean"
          ? { assert_dom_root_preserved: raw.assert_dom_root_preserved }
          : {}),
      };
    }
    case "codemirror_set":
    case "codemirror_set_doc": {
      if (typeof raw.text !== "string") {
        errors.push({
          field: `${fieldPrefix}.text`,
          code: "INVALID_CODEMIRROR_TEXT",
          message: `Akcja '${kind}' wymaga pola tekstowego text.`,
        });
        return null;
      }
      if (raw.slot !== undefined && !isNonEmptyTrimmedString(raw.slot)) {
        errors.push({
          field: `${fieldPrefix}.slot`,
          code: "INVALID_CODEMIRROR_SLOT",
          message: "Opcjonalne pole slot musi być niepustym tekstem.",
        });
        return null;
      }
      const target =
        raw.target !== undefined
          ? validateSemanticTargetLocator(raw.target, `${fieldPrefix}.target`, errors)
          : undefined;
      if (raw.target !== undefined && !target) return null;
      return {
        kind: kind as "codemirror_set" | "codemirror_set_doc",
        ...(isNonEmptyTrimmedString(raw.slot) ? { slot: raw.slot.trim() } : {}),
        ...(target ? { target } : {}),
        text: raw.text,
      };
    }
    case "codemirror_replace_range": {
      if (
        typeof raw.from !== "number" ||
        !Number.isInteger(raw.from) ||
        raw.from < 0 ||
        typeof raw.to !== "number" ||
        !Number.isInteger(raw.to) ||
        raw.to < raw.from ||
        typeof raw.insert !== "string"
      ) {
        errors.push({
          field: fieldPrefix,
          code: "INVALID_CODEMIRROR_RANGE",
          message:
            "Akcja 'codemirror_replace_range' wymaga całkowitych indeksów 0 <= from <= to oraz tekstu insert.",
        });
        return null;
      }
      if (raw.slot !== undefined && !isNonEmptyTrimmedString(raw.slot)) {
        errors.push({
          field: `${fieldPrefix}.slot`,
          code: "INVALID_CODEMIRROR_SLOT",
          message: "Opcjonalne pole slot musi być niepustym tekstem.",
        });
        return null;
      }
      const target =
        raw.target !== undefined
          ? validateSemanticTargetLocator(raw.target, `${fieldPrefix}.target`, errors)
          : undefined;
      if (raw.target !== undefined && !target) return null;
      return {
        kind: "codemirror_replace_range",
        ...(isNonEmptyTrimmedString(raw.slot) ? { slot: raw.slot.trim() } : {}),
        ...(target ? { target } : {}),
        from: raw.from,
        to: raw.to,
        insert: raw.insert,
      };
    }
    case "select_option": {
      const target = validateSemanticTargetLocator(raw.target, `${fieldPrefix}.target`, errors);
      const hasLabel = raw.option_label !== undefined;
      const hasVal = raw.option_value !== undefined;
      if (
        (!hasLabel && !hasVal) ||
        (hasLabel && typeof raw.option_label !== "string") ||
        (hasVal && typeof raw.option_value !== "string")
      ) {
        errors.push({
          field: fieldPrefix,
          code: "INVALID_SELECT_OPTION",
          message: "Akcja 'select_option' wymaga tekstowego option_label lub option_value.",
        });
        return null;
      }
      if (!target) return null;
      return {
        kind: "select_option",
        target,
        ...(typeof raw.option_label === "string" ? { option_label: raw.option_label } : {}),
        ...(typeof raw.option_value === "string" ? { option_value: raw.option_value } : {}),
      };
    }
    case "toggle_switch": {
      const target = validateSemanticTargetLocator(raw.target, `${fieldPrefix}.target`, errors);
      if (raw.expected_checked !== undefined && typeof raw.expected_checked !== "boolean") {
        errors.push({
          field: `${fieldPrefix}.expected_checked`,
          code: "INVALID_TOGGLE_EXPECTED",
          message: "Opcjonalne pole expected_checked musi być wartością logiczną.",
        });
        return null;
      }
      if (!target) return null;
      return {
        kind: "toggle_switch",
        target,
        ...(typeof raw.expected_checked === "boolean"
          ? { expected_checked: raw.expected_checked }
          : {}),
      };
    }
    case "file_upload": {
      const target = validateSemanticTargetLocator(raw.target, `${fieldPrefix}.target`, errors);
      if (!isSafePackageRelativePath(raw.fixture_path)) {
        errors.push({
          field: `${fieldPrefix}.fixture_path`,
          code: "INVALID_UI_FIXTURE_PATH",
          message:
            "Akcja 'file_upload' wymaga bezpiecznej względnej ścieżki fixture_path wewnątrz pakietu.",
        });
        return null;
      }
      if (!target) return null;
      return {
        kind: "file_upload",
        target,
        fixture_path: raw.fixture_path.trim(),
      };
    }
    case "viewport3d_pick": {
      const uv = raw.uv;
      if (
        !Array.isArray(uv) ||
        uv.length !== 2 ||
        typeof uv[0] !== "number" ||
        !Number.isFinite(uv[0]) ||
        uv[0] < 0 ||
        uv[0] > 1 ||
        typeof uv[1] !== "number" ||
        !Number.isFinite(uv[1]) ||
        uv[1] < 0 ||
        uv[1] > 1
      ) {
        errors.push({
          field: `${fieldPrefix}.uv`,
          code: "INVALID_VIEWPORT_UV",
          message: "Akcja 'viewport3d_pick' wymaga znormalizowanych współrzędnych uv: [u, v] z [0, 1].",
        });
        return null;
      }
      const target =
        raw.target !== undefined
          ? validateSemanticTargetLocator(raw.target, `${fieldPrefix}.target`, errors)
          : undefined;
      const cameraPose =
        raw.camera_pose !== undefined
          ? validateCameraSnapshot(raw.camera_pose, `${fieldPrefix}.camera_pose`, errors)
          : undefined;
      if (
        raw.expected_selected_names !== undefined &&
        (!Array.isArray(raw.expected_selected_names) ||
          !raw.expected_selected_names.every((n) => typeof n === "string"))
      ) {
        errors.push({
          field: `${fieldPrefix}.expected_selected_names`,
          code: "INVALID_EXPECTED_SELECTION",
          message: "expected_selected_names musi być tablicą nazw obiektów.",
        });
        return null;
      }
      if ((raw.target !== undefined && !target) || (raw.camera_pose !== undefined && !cameraPose)) {
        return null;
      }
      return {
        kind: "viewport3d_pick",
        ...(target ? { target } : {}),
        uv: [uv[0], uv[1]],
        ...(cameraPose ? { camera_pose: cameraPose } : {}),
        ...(Array.isArray(raw.expected_selected_names)
          ? { expected_selected_names: [...(raw.expected_selected_names as string[])] }
          : {}),
      };
    }
    case "viewport3d_orbit": {
      const target =
        raw.target !== undefined
          ? validateSemanticTargetLocator(raw.target, `${fieldPrefix}.target`, errors)
          : undefined;
      const cameraPose = validateCameraSnapshot(
        raw.camera_pose,
        `${fieldPrefix}.camera_pose`,
        errors,
      );
      let deltaPx: readonly [number, number] | undefined;
      if (raw.delta_px !== undefined) {
        if (
          !Array.isArray(raw.delta_px) ||
          raw.delta_px.length !== 2 ||
          typeof raw.delta_px[0] !== "number" ||
          !Number.isFinite(raw.delta_px[0]) ||
          typeof raw.delta_px[1] !== "number" ||
          !Number.isFinite(raw.delta_px[1])
        ) {
          errors.push({
            field: `${fieldPrefix}.delta_px`,
            code: "INVALID_VIEWPORT_DELTA",
            message: "Opcjonalne pole delta_px musi być parą skończonych liczb [dx, dy].",
          });
          return null;
        }
        deltaPx = [raw.delta_px[0], raw.delta_px[1]];
      }
      if ((raw.target !== undefined && !target) || !cameraPose) return null;
      return {
        kind: "viewport3d_orbit",
        ...(target ? { target } : {}),
        camera_pose: cameraPose,
        ...(deltaPx ? { delta_px: deltaPx } : {}),
      };
    }
    case "noop_seal": {
      if (raw.reason !== undefined && !isNonEmptyTrimmedString(raw.reason)) {
        errors.push({
          field: `${fieldPrefix}.reason`,
          code: "INVALID_NOOP_SEAL_REASON",
          message: "Opcjonalne pole reason w 'noop_seal' musi być niepustym tekstem.",
        });
        return null;
      }
      return {
        kind: "noop_seal",
        ...(isNonEmptyTrimmedString(raw.reason) ? { reason: raw.reason.trim() } : {}),
      };
    }
  }
}

function validateStageBarrierSpec(
  raw: unknown,
  fieldPrefix: string,
  errors: ValidationIssue[],
): StageBarrierSpec | null {
  if (!isPlainObject(raw)) {
    errors.push({
      field: fieldPrefix,
      code: "INVALID_STAGE_BARRIER",
      message: "Bariera etapu UI musi być obiektem JSON.",
    });
    return null;
  }
  const kind = raw.kind;
  if (
    typeof kind !== "string" ||
    !(VALID_STAGE_BARRIER_KINDS as readonly string[]).includes(kind)
  ) {
    errors.push({
      field: `${fieldPrefix}.kind`,
      code: "UNKNOWN_STAGE_BARRIER_KIND",
      message: `Nieznany typ bariery '${String(kind)}'. Dozwolone wyłącznie deterministyczne bariery v4: ${VALID_STAGE_BARRIER_KINDS.join(", ")}.`,
    });
    return null;
  }

  let timeoutMs: number | undefined;
  if (raw.timeout_ms !== undefined) {
    if (
      typeof raw.timeout_ms !== "number" ||
      !Number.isInteger(raw.timeout_ms) ||
      raw.timeout_ms <= 0
    ) {
      errors.push({
        field: `${fieldPrefix}.timeout_ms`,
        code: "INVALID_BARRIER_TIMEOUT",
        message: "Pole timeout_ms w barierze musi być dodatnią liczbą całkowitą.",
      });
      return null;
    }
    timeoutMs = raw.timeout_ms;
  }

  switch (kind as StageBarrierKind) {
    case "scene_revision_advance": {
      let minDelta: number | undefined;
      if (raw.min_delta !== undefined) {
        if (
          typeof raw.min_delta !== "number" ||
          !Number.isInteger(raw.min_delta) ||
          raw.min_delta < 1
        ) {
          errors.push({
            field: `${fieldPrefix}.min_delta`,
            code: "INVALID_BARRIER_MIN_DELTA",
            message: "Pole min_delta w 'scene_revision_advance' musi być liczbą całkowitą >= 1.",
          });
          return null;
        }
        minDelta = raw.min_delta;
      }
      return {
        kind: "scene_revision_advance",
        ...(minDelta !== undefined ? { min_delta: minDelta } : {}),
        ...(timeoutMs !== undefined ? { timeout_ms: timeoutMs } : {}),
      };
    }
    case "mesh_build_completed": {
      return {
        kind: "mesh_build_completed",
        ...(timeoutMs !== undefined ? { timeout_ms: timeoutMs } : {}),
      };
    }
    case "simulation_run_completed": {
      if (raw.command_kind !== undefined && !isNonEmptyTrimmedString(raw.command_kind)) {
        errors.push({
          field: `${fieldPrefix}.command_kind`,
          code: "INVALID_BARRIER_COMMAND_KIND",
          message: "Opcjonalne pole command_kind musi być niepustym tekstem.",
        });
        return null;
      }
      return {
        kind: "simulation_run_completed",
        ...(isNonEmptyTrimmedString(raw.command_kind)
          ? { command_kind: raw.command_kind.trim() }
          : {}),
        ...(timeoutMs !== undefined ? { timeout_ms: timeoutMs } : {}),
      };
    }
    case "field_revision_rendered": {
      let minFrames: number | undefined;
      if (raw.min_frames !== undefined) {
        if (
          typeof raw.min_frames !== "number" ||
          !Number.isInteger(raw.min_frames) ||
          raw.min_frames < 1
        ) {
          errors.push({
            field: `${fieldPrefix}.min_frames`,
            code: "INVALID_BARRIER_MIN_FRAMES",
            message: "Pole min_frames w 'field_revision_rendered' musi być liczbą całkowitą >= 1.",
          });
          return null;
        }
        minFrames = raw.min_frames;
      }
      return {
        kind: "field_revision_rendered",
        ...(minFrames !== undefined ? { min_frames: minFrames } : {}),
        ...(timeoutMs !== undefined ? { timeout_ms: timeoutMs } : {}),
      };
    }
    case "workspace_state_settled": {
      let resource: "selection" | "layout" | "ribbon" | "visualization" | undefined;
      if (raw.resource !== undefined) {
        if (
          typeof raw.resource !== "string" ||
          !VALID_WORKSPACE_BARRIER_RESOURCES.has(raw.resource)
        ) {
          errors.push({
            field: `${fieldPrefix}.resource`,
            code: "INVALID_BARRIER_RESOURCE",
            message:
              "Pole resource w 'workspace_state_settled' musi mieć wartość 'selection', 'layout', 'ribbon' lub 'visualization'.",
          });
          return null;
        }
        resource = raw.resource as "selection" | "layout" | "ribbon" | "visualization";
      }
      return {
        kind: "workspace_state_settled",
        ...(resource ? { resource } : {}),
        ...(timeoutMs !== undefined ? { timeout_ms: timeoutMs } : {}),
      };
    }
    case "project_lifecycle_state": {
      if (raw.expected_state !== undefined && !isNonEmptyTrimmedString(raw.expected_state)) {
        errors.push({
          field: `${fieldPrefix}.expected_state`,
          code: "INVALID_BARRIER_EXPECTED_STATE",
          message: "Opcjonalne pole expected_state musi być niepustym tekstem.",
        });
        return null;
      }
      if (raw.expect_no_session !== undefined && typeof raw.expect_no_session !== "boolean") {
        errors.push({
          field: `${fieldPrefix}.expect_no_session`,
          code: "INVALID_BARRIER_EXPECT_NO_SESSION",
          message: "Opcjonalne pole expect_no_session musi być wartością logiczną.",
        });
        return null;
      }
      return {
        kind: "project_lifecycle_state",
        ...(isNonEmptyTrimmedString(raw.expected_state)
          ? { expected_state: raw.expected_state.trim() }
          : {}),
        ...(typeof raw.expect_no_session === "boolean"
          ? { expect_no_session: raw.expect_no_session }
          : {}),
        ...(timeoutMs !== undefined ? { timeout_ms: timeoutMs } : {}),
      };
    }
  }
}

function validateUiStageAssertionSpec(
  raw: unknown,
  fieldPrefix: string,
  errors: ValidationIssue[],
): UiStageAssertionSpec | null {
  if (!isPlainObject(raw)) {
    errors.push({
      field: fieldPrefix,
      code: "INVALID_STAGE_ASSERTION",
      message: "Asercja etapu UI musi być obiektem JSON.",
    });
    return null;
  }
  const kind = raw.kind;
  if (
    typeof kind !== "string" ||
    !(VALID_UI_STAGE_ASSERTION_KINDS as readonly string[]).includes(kind)
  ) {
    errors.push({
      field: `${fieldPrefix}.kind`,
      code: "INVALID_STAGE_ASSERTION_KIND",
      message: `Nieznany typ asercji etapu UI '${String(kind)}'.`,
    });
    return null;
  }

  switch (kind as UiStageAssertionKind) {
    case "dom_text_contains": {
      const target = validateSemanticTargetLocator(raw.target, `${fieldPrefix}.target`, errors);
      const hasText = raw.text !== undefined;
      const hasAbsent = raw.absent !== undefined;
      if (hasText && !isNonEmptyTrimmedString(raw.text)) {
        errors.push({
          field: `${fieldPrefix}.text`,
          code: "INVALID_STAGE_ASSERTION",
          message: "Pole text w 'dom_text_contains' musi być niepustym tekstem.",
        });
        return null;
      }
      if (hasAbsent && typeof raw.absent !== "boolean") {
        errors.push({
          field: `${fieldPrefix}.absent`,
          code: "INVALID_STAGE_ASSERTION",
          message: "Pole absent w 'dom_text_contains' musi być wartością logiczną.",
        });
        return null;
      }
      if (!hasText && raw.absent !== true) {
        errors.push({
          field: fieldPrefix,
          code: "INVALID_STAGE_ASSERTION",
          message: "Asercja 'dom_text_contains' wymaga niepustego text lub absent: true.",
        });
        return null;
      }
      if (!target) return null;
      return {
        kind: "dom_text_contains",
        target,
        ...(isNonEmptyTrimmedString(raw.text) ? { text: raw.text } : {}),
        ...(typeof raw.absent === "boolean" ? { absent: raw.absent } : {}),
      };
    }
    case "dom_visible": {
      const target = validateSemanticTargetLocator(raw.target, `${fieldPrefix}.target`, errors);
      if (raw.expected !== undefined && typeof raw.expected !== "boolean") {
        errors.push({
          field: `${fieldPrefix}.expected`,
          code: "INVALID_STAGE_ASSERTION",
          message: "Pole expected w 'dom_visible' musi być wartością logiczną.",
        });
        return null;
      }
      if (!target) return null;
      return {
        kind: "dom_visible",
        target,
        ...(typeof raw.expected === "boolean" ? { expected: raw.expected } : {}),
      };
    }
    case "dom_value_equals": {
      const target = validateSemanticTargetLocator(raw.target, `${fieldPrefix}.target`, errors);
      if (
        typeof raw.expected !== "string" &&
        !(typeof raw.expected === "number" && Number.isFinite(raw.expected))
      ) {
        errors.push({
          field: `${fieldPrefix}.expected`,
          code: "INVALID_STAGE_ASSERTION",
          message: "Pole expected w 'dom_value_equals' musi być tekstem lub skończoną liczbą.",
        });
        return null;
      }
      if (!target) return null;
      return {
        kind: "dom_value_equals",
        target,
        expected: raw.expected,
      };
    }
    case "dom_attribute_equals": {
      const target = validateSemanticTargetLocator(raw.target, `${fieldPrefix}.target`, errors);
      if (!isNonEmptyTrimmedString(raw.attribute)) {
        errors.push({
          field: `${fieldPrefix}.attribute`,
          code: "INVALID_STAGE_ASSERTION",
          message: "Pole attribute w 'dom_attribute_equals' musi być niepustym tekstem.",
        });
        return null;
      }
      if (raw.expected !== null && typeof raw.expected !== "string") {
        errors.push({
          field: `${fieldPrefix}.expected`,
          code: "INVALID_STAGE_ASSERTION",
          message: "Pole expected w 'dom_attribute_equals' musi być tekstem albo null.",
        });
        return null;
      }
      if (!target) return null;
      return {
        kind: "dom_attribute_equals",
        target,
        attribute: raw.attribute.trim(),
        expected: raw.expected,
      };
    }
    case "viewport_3d_healthy": {
      if (
        raw.min_pixel_entropy_bits !== undefined &&
        !(
          typeof raw.min_pixel_entropy_bits === "number" &&
          Number.isFinite(raw.min_pixel_entropy_bits) &&
          raw.min_pixel_entropy_bits >= 0
        )
      ) {
        errors.push({
          field: `${fieldPrefix}.min_pixel_entropy_bits`,
          code: "INVALID_STAGE_ASSERTION",
          message: "Pole min_pixel_entropy_bits musi być nieujemną liczbą skończoną.",
        });
        return null;
      }
      return {
        kind: "viewport_3d_healthy",
        ...(typeof raw.min_pixel_entropy_bits === "number"
          ? { min_pixel_entropy_bits: raw.min_pixel_entropy_bits }
          : {}),
      };
    }
    case "echarts_non_empty": {
      const target = validateSemanticTargetLocator(raw.target, `${fieldPrefix}.target`, errors);
      if (!target) return null;
      return { kind: "echarts_non_empty", target };
    }
    case "inspector_clean": {
      if (raw.scope !== undefined && !isNonEmptyTrimmedString(raw.scope)) {
        errors.push({
          field: `${fieldPrefix}.scope`,
          code: "INVALID_STAGE_ASSERTION",
          message: "Opcjonalne pole scope w 'inspector_clean' musi być niepustym tekstem.",
        });
        return null;
      }
      return {
        kind: "inspector_clean",
        ...(isNonEmptyTrimmedString(raw.scope) ? { scope: raw.scope.trim() } : {}),
      };
    }
  }
}

export interface UiStagesValidationResult {
  readonly ok: boolean;
  readonly errors: ValidationIssue[];
  readonly webgl_profile?: WebGlProfile;
  readonly ui_seed?: UiSeedSpec;
  readonly ui_stages?: readonly UiStageSpec[];
  readonly ui_guardian_policy?: UiGuardianPolicy;
  readonly functional_verdict?: FunctionalVerdict;
  readonly visual_hygiene?: VisualHygieneVerdict;
}

function validateUiStagesFields(
  manifestInput: unknown,
  options: { readonly skipHeaderChecks?: boolean; readonly resolvedMode?: ScenarioMode } = {},
): UiStagesValidationResult {
  const errors: ValidationIssue[] = [];
  if (!isPlainObject(manifestInput)) {
    return {
      ok: false,
      errors: [
        {
          field: "manifest",
          code: "INVALID_PAYLOAD",
          message: "Manifest UI musi być obiektem JSON/YAML.",
        },
      ],
    };
  }

  let effectiveMode: ScenarioMode | undefined = options.resolvedMode;
  if (!options.skipHeaderChecks) {
    const rawId =
      manifestInput.scenario_id !== undefined ? manifestInput.scenario_id : manifestInput.id;
    if (rawId !== undefined) {
      const candidateId = typeof rawId === "string" ? rawId.trim() : "";
      if (!SCENARIO_ID_RE.test(candidateId)) {
        errors.push({
          field: manifestInput.scenario_id !== undefined ? "scenario_id" : "id",
          code: "INVALID_SCENARIO_ID",
          message:
            "Identyfikator scenariusza musi składać się z 2–64 małych liter, cyfr, '-' lub '_' i zaczynać od litery lub cyfry.",
        });
      }
    }
    const rawTitle =
      manifestInput.title !== undefined ? manifestInput.title : manifestInput.name;
    if (rawTitle !== undefined) {
      const candidateTitle = typeof rawTitle === "string" ? rawTitle.trim() : "";
      if (candidateTitle.length < 2 || candidateTitle.length > 160) {
        errors.push({
          field: manifestInput.title !== undefined ? "title" : "name",
          code: "INVALID_TITLE",
          message: "Tytuł scenariusza musi mieć od 2 do 160 znaków.",
        });
      }
    }
    if (manifestInput.mode !== undefined) {
      const normalizedMode =
        manifestInput.mode === "solver" ? "solver_headless" : manifestInput.mode;
      if (!isScenarioMode(normalizedMode)) {
        errors.push({
          field: "mode",
          code: "INVALID_MODE",
          message: "Tryb musi mieć wartość 'solver_headless' ('solver') albo 'ui'.",
        });
      } else {
        effectiveMode = normalizedMode;
      }
    }
    if (manifestInput.ui_scope !== undefined && manifestInput.ui_scope !== null) {
      if (!isUiScope(manifestInput.ui_scope)) {
        errors.push({
          field: "ui_scope",
          code: "INVALID_UI_SCOPE",
          message: "Pole 'ui_scope' musi mieć wartość 'interface_only' albo 'interface_and_solver'.",
        });
      }
    }
  }

  const hasAnyUiV4Field =
    (manifestInput.webgl_profile !== undefined && manifestInput.webgl_profile !== null) ||
    (manifestInput.ui_seed !== undefined && manifestInput.ui_seed !== null) ||
    (manifestInput.ui_stages !== undefined && manifestInput.ui_stages !== null) ||
    (manifestInput.ui_guardian_policy !== undefined && manifestInput.ui_guardian_policy !== null);

  if (effectiveMode === "solver_headless" && hasAnyUiV4Field) {
    errors.push({
      field: "mode",
      code: "UI_STAGES_FORBIDDEN_FOR_SOLVER_HEADLESS",
      message:
        "Pola 'webgl_profile', 'ui_seed', 'ui_stages' i 'ui_guardian_policy' są dozwolone wyłącznie dla trybu 'ui'.",
    });
  }

  let normalizedWebglProfile: WebGlProfile | undefined;
  if (manifestInput.webgl_profile !== undefined && manifestInput.webgl_profile !== null) {
    if (
      typeof manifestInput.webgl_profile === "string" &&
      (VALID_WEBGL_PROFILES as readonly string[]).includes(manifestInput.webgl_profile)
    ) {
      normalizedWebglProfile = manifestInput.webgl_profile as WebGlProfile;
    } else {
      errors.push({
        field: "webgl_profile",
        code: "INVALID_WEBGL_PROFILE",
        message: "Pole webgl_profile musi mieć wartość 'swiftshader' albo 'nvidia_egl'.",
      });
    }
  }

  let normalizedFunctionalVerdict: FunctionalVerdict | undefined;
  if (manifestInput.functional_verdict !== undefined && manifestInput.functional_verdict !== null) {
    if (
      typeof manifestInput.functional_verdict === "string" &&
      (VALID_FUNCTIONAL_VERDICTS as readonly string[]).includes(manifestInput.functional_verdict)
    ) {
      normalizedFunctionalVerdict = manifestInput.functional_verdict as FunctionalVerdict;
    } else {
      errors.push({
        field: "functional_verdict",
        code: "INVALID_FUNCTIONAL_VERDICT",
        message: "Pole functional_verdict musi mieć wartość 'passed', 'failed' lub 'incomplete'.",
      });
    }
  }

  let normalizedVisualHygiene: VisualHygieneVerdict | undefined;
  if (manifestInput.visual_hygiene !== undefined && manifestInput.visual_hygiene !== null) {
    if (
      typeof manifestInput.visual_hygiene === "string" &&
      (VALID_VISUAL_HYGIENE_STATUSES as readonly string[]).includes(manifestInput.visual_hygiene)
    ) {
      normalizedVisualHygiene = manifestInput.visual_hygiene as VisualHygieneVerdict;
    } else {
      errors.push({
        field: "visual_hygiene",
        code: "INVALID_VISUAL_HYGIENE",
        message:
          "Pole visual_hygiene musi mieć wartość 'clean', 'warning', 'failed' lub 'not_applicable'.",
      });
    }
  }

  let normalizedUiSeed: UiSeedSpec | undefined;
  if (manifestInput.ui_seed !== undefined && manifestInput.ui_seed !== null) {
    if (!isPlainObject(manifestInput.ui_seed)) {
      errors.push({
        field: "ui_seed",
        code: "INVALID_UI_SEED",
        message: "Pole ui_seed musi być obiektem JSON.",
      });
    } else {
      const seed = manifestInput.ui_seed;
      let workspaceStatePath: string | undefined;
      let wsValid = true;
      if (seed.workspace_state_path !== undefined) {
        if (!isSafePackageRelativePath(seed.workspace_state_path)) {
          wsValid = false;
          errors.push({
            field: "ui_seed.workspace_state_path",
            code: "INVALID_UI_SEED_PATH",
            message:
              "ui_seed.workspace_state_path musi być bezpieczną ścieżką względną wewnątrz pakietu bez '/', '\\' ani '..'.",
          });
        } else {
          workspaceStatePath = seed.workspace_state_path.trim();
        }
      }

      if (seed.kind === "empty_workspace") {
        if (seed.script_path !== undefined || seed.archive_path !== undefined) {
          errors.push({
            field: "ui_seed",
            code: "INVALID_UI_SEED",
            message: "ui_seed 'empty_workspace' nie może definiować script_path ani archive_path.",
          });
        } else if (wsValid) {
          normalizedUiSeed = {
            kind: "empty_workspace",
            ...(workspaceStatePath ? { workspace_state_path: workspaceStatePath } : {}),
          };
        }
      } else if (seed.kind === "python_script") {
        if (!isSafePackageRelativePath(seed.script_path)) {
          errors.push({
            field: "ui_seed.script_path",
            code: "INVALID_UI_SEED_PATH",
            message:
              "ui_seed.script_path musi być bezpieczną ścieżką względną wewnątrz pakietu bez '/', '\\' ani '..'.",
          });
        } else if (wsValid) {
          normalizedUiSeed = {
            kind: "python_script",
            script_path: seed.script_path.trim(),
            ...(workspaceStatePath ? { workspace_state_path: workspaceStatePath } : {}),
          };
        }
      } else if (seed.kind === "fms_archive") {
        let restoreMode: FmsRestoreMode | undefined;
        let restoreOk = true;
        if (seed.restore_mode !== undefined) {
          if (
            typeof seed.restore_mode === "string" &&
            (VALID_FMS_RESTORE_MODES as readonly string[]).includes(seed.restore_mode)
          ) {
            restoreMode = seed.restore_mode as FmsRestoreMode;
          } else {
            restoreOk = false;
            errors.push({
              field: "ui_seed.restore_mode",
              code: "INVALID_UI_SEED_RESTORE_MODE",
              message: "ui_seed.restore_mode musi mieć wartość 'replace_project' albo 'resume'.",
            });
          }
        }
        if (!isSafePackageRelativePath(seed.archive_path)) {
          errors.push({
            field: "ui_seed.archive_path",
            code: "INVALID_UI_SEED_PATH",
            message:
              "ui_seed.archive_path musi być bezpieczną ścieżką względną wewnątrz pakietu bez '/', '\\' ani '..'.",
          });
        } else if (wsValid && restoreOk) {
          normalizedUiSeed = {
            kind: "fms_archive",
            archive_path: seed.archive_path.trim(),
            ...(restoreMode ? { restore_mode: restoreMode } : {}),
            ...(workspaceStatePath ? { workspace_state_path: workspaceStatePath } : {}),
          };
        }
      } else {
        errors.push({
          field: "ui_seed.kind",
          code: "INVALID_UI_SEED_KIND",
          message:
            "ui_seed.kind musi mieć wartość 'empty_workspace', 'python_script' albo 'fms_archive'.",
        });
      }
    }
  }

  let normalizedUiStages: UiStageSpec[] | undefined;
  const seenStageIds = new Set<string>();
  if (manifestInput.ui_stages !== undefined && manifestInput.ui_stages !== null) {
    if (!Array.isArray(manifestInput.ui_stages)) {
      errors.push({
        field: "ui_stages",
        code: "INVALID_UI_STAGES",
        message: "Pole ui_stages musi być tablicą etapów.",
      });
    } else {
      normalizedUiStages = [];
      manifestInput.ui_stages.forEach((rawStage, idx) => {
        const prefix = `ui_stages[${idx}]`;
        if (!isPlainObject(rawStage)) {
          errors.push({
            field: prefix,
            code: "INVALID_UI_STAGE",
            message: "Każdy etap w ui_stages musi być obiektem JSON.",
          });
          return;
        }
        const stageId = typeof rawStage.stage_id === "string" ? rawStage.stage_id.trim() : "";
        if (!IDENTIFIER_RE.test(stageId)) {
          errors.push({
            field: `${prefix}.stage_id`,
            code: "INVALID_STAGE_ID",
            message: "stage_id musi być niepustym identyfikatorem alfanumerycznym (np. stage_1).",
          });
        } else if (seenStageIds.has(stageId)) {
          errors.push({
            field: `${prefix}.stage_id`,
            code: "DUPLICATE_STAGE_ID",
            message: `Zduplikowany identyfikator etapu '${stageId}' w ui_stages.`,
          });
        } else {
          seenStageIds.add(stageId);
        }

        const stageTitle = typeof rawStage.title === "string" ? rawStage.title.trim() : "";
        if (!stageTitle) {
          errors.push({
            field: `${prefix}.title`,
            code: "INVALID_STAGE_TITLE",
            message: "Każdy etap UI musi posiadać niepusty tytuł.",
          });
        }

        const checkpointRaw = rawStage.guardian_checkpoint;
        let checkpoint: GuardianCheckpointKind = "quick";
        if (
          typeof checkpointRaw === "string" &&
          (VALID_GUARDIAN_CHECKPOINTS as readonly string[]).includes(checkpointRaw)
        ) {
          checkpoint = checkpointRaw as GuardianCheckpointKind;
        } else {
          errors.push({
            field: `${prefix}.guardian_checkpoint`,
            code: "INVALID_GUARDIAN_CHECKPOINT",
            message: "guardian_checkpoint musi mieć wartość 'none', 'quick' albo 'full_matrix'.",
          });
        }

        let notes: string | undefined;
        if (rawStage.notes !== undefined) {
          if (typeof rawStage.notes !== "string") {
            errors.push({
              field: `${prefix}.notes`,
              code: "INVALID_STAGE_NOTES",
              message: "Opcjonalne pole notes musi być tekstem.",
            });
          } else if (rawStage.notes.trim().length > 0) {
            notes = rawStage.notes.trim();
          }
        }

        const setupActions: UiActionSpec[] = [];
        if (!Array.isArray(rawStage.setup_actions)) {
          errors.push({
            field: `${prefix}.setup_actions`,
            code: "INVALID_SETUP_ACTIONS",
            message: "Pole setup_actions etapu UI musi być tablicą.",
          });
        } else {
          rawStage.setup_actions.forEach((rawAct, aIdx) => {
            const act = validateUiActionSpec(rawAct, `${prefix}.setup_actions[${aIdx}]`, errors);
            if (act) setupActions.push(act);
          });
        }

        const sealAction = validateUiActionSpec(rawStage.seal_action, `${prefix}.seal_action`, errors);

        const barriers: StageBarrierSpec[] = [];
        if (!Array.isArray(rawStage.barriers)) {
          errors.push({
            field: `${prefix}.barriers`,
            code: "INVALID_STAGE_BARRIERS",
            message: "Pole barriers etapu UI musi być tablicą.",
          });
        } else {
          rawStage.barriers.forEach((rawBar, bIdx) => {
            const bar = validateStageBarrierSpec(rawBar, `${prefix}.barriers[${bIdx}]`, errors);
            if (bar) barriers.push(bar);
          });
        }

        const stageAssertions: UiStageAssertionSpec[] = [];
        if (!Array.isArray(rawStage.assertions)) {
          errors.push({
            field: `${prefix}.assertions`,
            code: "INVALID_STAGE_ASSERTIONS",
            message: "Pole assertions etapu UI musi być tablicą.",
          });
        } else {
          rawStage.assertions.forEach((rawAs, asIdx) => {
            const asSpec = validateUiStageAssertionSpec(
              rawAs,
              `${prefix}.assertions[${asIdx}]`,
              errors,
            );
            if (asSpec) stageAssertions.push(asSpec);
          });
        }

        if (stageId && stageTitle && sealAction) {
          normalizedUiStages!.push({
            stage_id: stageId,
            title: stageTitle,
            setup_actions: setupActions,
            seal_action: sealAction,
            barriers,
            assertions: stageAssertions,
            guardian_checkpoint: checkpoint,
            ...(notes !== undefined ? { notes } : {}),
          });
        }
      });
    }
  }

  let normalizedGuardianPolicy: UiGuardianPolicy | undefined;
  if (manifestInput.ui_guardian_policy !== undefined && manifestInput.ui_guardian_policy !== null) {
    if (!isPlainObject(manifestInput.ui_guardian_policy)) {
      errors.push({
        field: "ui_guardian_policy",
        code: "INVALID_GUARDIAN_POLICY",
        message: "Pole ui_guardian_policy musi być obiektem JSON.",
      });
    } else {
      const pol = manifestInput.ui_guardian_policy;
      for (const boolKey of [
        "quick_on_every_stage",
        "check_reduced_transparency",
        "fail_on_warning",
      ] as const) {
        if (pol[boolKey] !== undefined && typeof pol[boolKey] !== "boolean") {
          errors.push({
            field: `ui_guardian_policy.${boolKey}`,
            code: "INVALID_GUARDIAN_POLICY",
            message: `Pole ui_guardian_policy.${boolKey} musi być wartością logiczną.`,
          });
        }
      }

      let fullMatrixStages: string[] | undefined;
      if (pol.full_matrix_stages !== undefined) {
        if (!Array.isArray(pol.full_matrix_stages)) {
          errors.push({
            field: "ui_guardian_policy.full_matrix_stages",
            code: "INVALID_FULL_MATRIX_STAGES",
            message: "ui_guardian_policy.full_matrix_stages musi być tablicą stage_id.",
          });
        } else {
          fullMatrixStages = [];
          pol.full_matrix_stages.forEach((ref, sIdx) => {
            const refId = typeof ref === "string" ? ref.trim() : "";
            if (!IDENTIFIER_RE.test(refId)) {
              errors.push({
                field: `ui_guardian_policy.full_matrix_stages[${sIdx}]`,
                code: "INVALID_FULL_MATRIX_STAGE_REF",
                message: "Każdy wpis w full_matrix_stages musi być poprawnym stage_id.",
              });
              return;
            }
            if (seenStageIds.size > 0 && !seenStageIds.has(refId)) {
              errors.push({
                field: `ui_guardian_policy.full_matrix_stages[${sIdx}]`,
                code: "UNKNOWN_FULL_MATRIX_STAGE_REF",
                message: `full_matrix_stages odwołuje się do nieistniejącego etapu '${refId}'.`,
              });
              return;
            }
            fullMatrixStages!.push(refId);
          });
        }
      }

      let viewports: string[] | undefined;
      if (pol.viewports !== undefined) {
        if (!Array.isArray(pol.viewports) || pol.viewports.length === 0) {
          errors.push({
            field: "ui_guardian_policy.viewports",
            code: "INVALID_GUARDIAN_VIEWPORT",
            message: "ui_guardian_policy.viewports musi być niepustą tablicą rozdzielczości WxH.",
          });
        } else {
          viewports = [];
          pol.viewports.forEach((vp, vIdx) => {
            const vpStr = typeof vp === "string" ? vp.trim() : "";
            const match = VIEWPORT_SPEC_RE.exec(vpStr);
            const width = match ? Number(match[1]) : 0;
            const height = match ? Number(match[2]) : 0;
            if (
              !match ||
              !Number.isSafeInteger(width) ||
              !Number.isSafeInteger(height) ||
              width < 200 ||
              height < 200 ||
              width > 16384 ||
              height > 16384
            ) {
              errors.push({
                field: `ui_guardian_policy.viewports[${vIdx}]`,
                code: "INVALID_GUARDIAN_VIEWPORT",
                message: `Rozdzielczość '${String(vp)}' musi mieć format '<szerokość>x<wysokość>' z liczbami całkowitymi >= 200x200.`,
              });
              return;
            }
            viewports!.push(`${width}x${height}`);
          });
        }
      }

      let themes: GuardianTheme[] | undefined;
      if (pol.themes !== undefined) {
        if (!Array.isArray(pol.themes) || pol.themes.length === 0) {
          errors.push({
            field: "ui_guardian_policy.themes",
            code: "INVALID_GUARDIAN_THEME",
            message: "ui_guardian_policy.themes musi być niepustą tablicą motywów ('dark' | 'light').",
          });
        } else {
          themes = [];
          pol.themes.forEach((th, tIdx) => {
            if (typeof th === "string" && (VALID_GUARDIAN_THEMES as readonly string[]).includes(th)) {
              themes!.push(th as GuardianTheme);
            } else {
              errors.push({
                field: `ui_guardian_policy.themes[${tIdx}]`,
                code: "INVALID_GUARDIAN_THEME",
                message: `Motyw '${String(th)}' w ui_guardian_policy.themes musi mieć wartość 'dark' albo 'light'.`,
              });
            }
          });
        }
      }

      let expectedConsoleErrors: string[] | undefined;
      if (pol.expected_console_errors !== undefined) {
        if (
          !Array.isArray(pol.expected_console_errors) ||
          !pol.expected_console_errors.every(isNonEmptyTrimmedString)
        ) {
          errors.push({
            field: "ui_guardian_policy.expected_console_errors",
            code: "INVALID_EXPECTED_CONSOLE_ERRORS",
            message: "expected_console_errors musi być tablicą niepustych wzorców tekstowych.",
          });
        } else {
          expectedConsoleErrors = pol.expected_console_errors.map((s) => s.trim());
        }
      }

      let expectedHttpErrors: Array<string | GuardianExpectedHttpError> | undefined;
      if (pol.expected_http_errors !== undefined) {
        if (!Array.isArray(pol.expected_http_errors)) {
          errors.push({
            field: "ui_guardian_policy.expected_http_errors",
            code: "INVALID_EXPECTED_HTTP_ERRORS",
            message: "expected_http_errors musi być tablicą reguł błędów HTTP.",
          });
        } else {
          expectedHttpErrors = [];
          pol.expected_http_errors.forEach((entry, hIdx) => {
            if (isNonEmptyTrimmedString(entry)) {
              expectedHttpErrors!.push(entry.trim());
              return;
            }
            if (
              isPlainObject(entry) &&
              isNonEmptyTrimmedString(entry.path_pattern) &&
              typeof entry.status === "number" &&
              Number.isInteger(entry.status) &&
              entry.status >= 400 &&
              entry.status <= 599 &&
              (entry.method === undefined || isNonEmptyTrimmedString(entry.method)) &&
              (entry.max_count === undefined ||
                (typeof entry.max_count === "number" &&
                  Number.isInteger(entry.max_count) &&
                  entry.max_count >= 1))
            ) {
              expectedHttpErrors!.push({
                ...(isNonEmptyTrimmedString(entry.method)
                  ? { method: entry.method.trim().toUpperCase() }
                  : {}),
                path_pattern: entry.path_pattern.trim(),
                status: entry.status,
                ...(typeof entry.max_count === "number" ? { max_count: entry.max_count } : {}),
              });
              return;
            }
            errors.push({
              field: `ui_guardian_policy.expected_http_errors[${hIdx}]`,
              code: "INVALID_EXPECTED_HTTP_ERRORS",
              message:
                "Każdy wpis expected_http_errors musi być niepustym wzorcem albo obiektem { path_pattern, status: 400..599 }.",
            });
          });
        }
      }

      normalizedGuardianPolicy = {
        ...(typeof pol.quick_on_every_stage === "boolean"
          ? { quick_on_every_stage: pol.quick_on_every_stage }
          : {}),
        ...(fullMatrixStages !== undefined ? { full_matrix_stages: fullMatrixStages } : {}),
        ...(viewports !== undefined ? { viewports } : {}),
        ...(themes !== undefined ? { themes } : {}),
        ...(typeof pol.check_reduced_transparency === "boolean"
          ? { check_reduced_transparency: pol.check_reduced_transparency }
          : {}),
        ...(typeof pol.fail_on_warning === "boolean"
          ? { fail_on_warning: pol.fail_on_warning }
          : {}),
        ...(expectedConsoleErrors !== undefined
          ? { expected_console_errors: expectedConsoleErrors }
          : {}),
        ...(expectedHttpErrors !== undefined ? { expected_http_errors: expectedHttpErrors } : {}),
      };
    }
  }

  return {
    ok: errors.length === 0,
    errors,
    ...(normalizedWebglProfile !== undefined ? { webgl_profile: normalizedWebglProfile } : {}),
    ...(normalizedUiSeed !== undefined ? { ui_seed: normalizedUiSeed } : {}),
    ...(normalizedUiStages !== undefined ? { ui_stages: normalizedUiStages } : {}),
    ...(normalizedGuardianPolicy !== undefined
      ? { ui_guardian_policy: normalizedGuardianPolicy }
      : {}),
    ...(normalizedFunctionalVerdict !== undefined
      ? { functional_verdict: normalizedFunctionalVerdict }
      : {}),
    ...(normalizedVisualHygiene !== undefined ? { visual_hygiene: normalizedVisualHygiene } : {}),
  };
}

export function validateUiStagesManifest(
  manifest: Partial<ScenarioManifestV1> | Record<string, unknown>,
): UiStagesValidationResult {
  return validateUiStagesFields(manifest, { skipHeaderChecks: false });
}

export const MAX_SCENARIO_TIMEOUT_S = 259_200;
export const VALID_SCENARIO_MODES: readonly ScenarioMode[] = ["solver_headless", "ui"];
export const VALID_UI_SCOPES: readonly UiScope[] = ["interface_only", "interface_and_solver"];
export const VALID_TEST_LEVELS: readonly TestLevel[] = [
  "unit",
  "contract",
  "integration",
  "physics_validation",
  "ui_e2e",
  "performance",
];
export const VALID_PRODUCT_AREAS: readonly ProductArea[] = [
  "fdm",
  "fem",
  "mesh",
  "control_room",
  "api",
  "python_dsl",
  "storage_build",
  "docs_contracts",
  "other",
];
export const VALID_EVIDENCE_TIERS: readonly EvidenceTier[] = [
  "source_unit",
  "runtime_api",
  "runtime_solver",
  "legacy_compat",
];
export const VALID_EXECUTION_ADAPTERS: readonly ExecutionAdapter[] = [
  "fullmag_solver",
  "mumax3_oracle",
  "playwright_ui",
  "repo_command",
  "external_ci",
];
export const VALID_EXECUTION_LANES: readonly ExecutionLane[] = [
  "fdm_cpu",
  "fdm_gpu",
  "fem_cpu",
  "fem_gpu",
  "auto",
];
export const VALID_TARGET_REF_KINDS: readonly TargetRefKind[] = [
  "latest_remote_master",
  "branch",
  "commit_sha",
  "worktree",
];
export const VALID_SCHEMA_VERSIONS: readonly ScenarioSchemaVersion[] = [
  "testlab/v1",
  "testlab/scenario-v1",
];
export const VALID_TOLERANCE_PROFILES: readonly ToleranceProfileId[] = [
  "same_disc_fp64_cpu_gpu",
  "fdm_fp64_vs_fp32",
  "fdm_vs_mumax3_fp32",
  "fdm_vs_fem_converged",
];
export const VALID_SWEEP_APPLICATION_SCOPES: readonly SweepApplicationScope[] = [
  "all",
  "finest_only",
];
export const VALID_FIELD3D_INVARIANCES: readonly Field3dInvarianceKind[] = [
  "none",
  "collective_shift",
  "discrete_group",
  "zero_mean_gauge",
  "u1_complex_phase",
];
export const VALID_PHYSICS_BASELINE_SOURCES: readonly PhysicsBaselineSource[] = [
  "oracle_mumax3",
  "baseline_variant",
  "analytical",
];

export function isScenarioSchemaVersion(value: unknown): value is ScenarioSchemaVersion {
  return typeof value === "string" && (VALID_SCHEMA_VERSIONS as readonly string[]).includes(value);
}

export function isToleranceProfileId(value: unknown): value is ToleranceProfileId {
  return (
    typeof value === "string" && (VALID_TOLERANCE_PROFILES as readonly string[]).includes(value)
  );
}

export function isSweepApplicationScope(value: unknown): value is SweepApplicationScope {
  return (
    typeof value === "string" &&
    (VALID_SWEEP_APPLICATION_SCOPES as readonly string[]).includes(value)
  );
}

export function isField3dInvarianceKind(value: unknown): value is Field3dInvarianceKind {
  return (
    typeof value === "string" && (VALID_FIELD3D_INVARIANCES as readonly string[]).includes(value)
  );
}

export function isPhysicsBaselineSource(value: unknown): value is PhysicsBaselineSource {
  return (
    typeof value === "string" &&
    (VALID_PHYSICS_BASELINE_SOURCES as readonly string[]).includes(value)
  );
}

export function isTestLevel(value: unknown): value is TestLevel {
  return typeof value === "string" && (VALID_TEST_LEVELS as readonly string[]).includes(value);
}

export function isProductArea(value: unknown): value is ProductArea {
  return typeof value === "string" && (VALID_PRODUCT_AREAS as readonly string[]).includes(value);
}

export function isEvidenceTier(value: unknown): value is EvidenceTier {
  return typeof value === "string" && (VALID_EVIDENCE_TIERS as readonly string[]).includes(value);
}

export function isExecutionAdapter(value: unknown): value is ExecutionAdapter {
  return typeof value === "string" && (VALID_EXECUTION_ADAPTERS as readonly string[]).includes(value);
}

export function isExecutionLane(value: unknown): value is ExecutionLane {
  return typeof value === "string" && (VALID_EXECUTION_LANES as readonly string[]).includes(value);
}

export function isTargetRefKind(value: unknown): value is TargetRefKind {
  return typeof value === "string" && (VALID_TARGET_REF_KINDS as readonly string[]).includes(value);
}

export function isScenarioMode(value: unknown): value is ScenarioMode {
  return value === "solver_headless" || value === "ui";
}

export function isUiScope(value: unknown): value is UiScope {
  return value === "interface_only" || value === "interface_and_solver";
}

export function expectedEntrypointForMode(mode: ScenarioMode): ScenarioEntrypoint {
  return mode === "ui" ? "scenario.spec.ts" : "scenario.py";
}

export function workerTypeForMode(mode: ScenarioMode): WorkerType {
  return mode === "ui" ? "runner-ui" : "runner-solver";
}

export function requiredResourcesForExecution(
  mode: ScenarioMode,
  uiScope: UiScope | null,
): readonly ResourceKind[] {
  if (mode === "solver_headless") {
    return ["solver_compute"];
  }
  if (uiScope === "interface_and_solver") {
    return ["browser_session", "solver_compute"];
  }
  return ["browser_session"];
}

export function resolveTestRepositoryLayout(
  scenarioId: string,
  mode: ScenarioMode,
): ScenarioTestLayout {
  const entrypoint_filename = expectedEntrypointForMode(mode);
  const rootPrefix = mode === "ui" ? "<frontend>/tests" : "<backend>/tests";
  const directory = `${rootPrefix}/${scenarioId}`;
  return {
    directory,
    manifest_path: `${directory}/scenario.yaml`,
    entrypoint_path: `${directory}/${entrypoint_filename}`,
    entrypoint_filename,
    fixtures_dir: `${directory}/fixtures`,
    runner_service: workerTypeForMode(mode),
  };
}

export interface ModeScopeValidationResult {
  readonly ok: boolean;
  readonly mode?: ScenarioMode;
  readonly ui_scope: UiScope | null;
  readonly errors: readonly ValidationIssue[];
}

export function validateModeAndScope(
  mode: unknown,
  uiScope: unknown,
): ModeScopeValidationResult {
  const errors: ValidationIssue[] = [];
  const normalizedMode = mode === "solver" ? "solver_headless" : mode;

  if (!isScenarioMode(normalizedMode)) {
    errors.push({
      field: "mode",
      code: "INVALID_MODE",
      message: "Tryb musi mieć wartość 'solver_headless' ('solver') albo 'ui'.",
    });
    return { ok: false, ui_scope: null, errors };
  }

  const hasScope =
    uiScope !== undefined &&
    uiScope !== null &&
    !(typeof uiScope === "string" && uiScope.trim() === "");

  if (normalizedMode === "solver_headless") {
    if (hasScope) {
      errors.push({
        field: "ui_scope",
        code: "UI_SCOPE_FORBIDDEN_FOR_SOLVER_HEADLESS",
        message: "Dla trybu 'solver_headless' pole 'ui_scope' musi pozostać puste.",
      });
      return { ok: false, mode: normalizedMode, ui_scope: null, errors };
    }
    return { ok: true, mode: normalizedMode, ui_scope: null, errors: [] };
  }

  // normalizedMode === "ui"
  if (!hasScope) {
    errors.push({
      field: "ui_scope",
      code: "UI_SCOPE_REQUIRED_FOR_UI",
      message: "Dla trybu 'ui' wymagane jest pole 'ui_scope' ('interface_only' albo 'interface_and_solver').",
    });
    return { ok: false, mode: normalizedMode, ui_scope: null, errors };
  }

  if (!isUiScope(uiScope)) {
    errors.push({
      field: "ui_scope",
      code: "INVALID_UI_SCOPE",
      message: "Pole 'ui_scope' musi mieć wartość 'interface_only' albo 'interface_and_solver'.",
    });
    return { ok: false, mode: normalizedMode, ui_scope: null, errors };
  }

  return { ok: true, mode: normalizedMode, ui_scope: uiScope, errors: [] };
}

function validateUiLocator(locator: unknown, fieldPrefix: string, errors: ValidationIssue[]): UiLocator | null {
  if (!locator || typeof locator !== "object" || Array.isArray(locator)) {
    errors.push({
      field: `${fieldPrefix}.locator`,
      code: "INVALID_LOCATOR",
      message: "Asercja UI wymaga obiektu locator z 'test_id' albo 'role'.",
    });
    return null;
  }

  const record = locator as Record<string, unknown>;
  const definedKeys = Object.keys(record).filter((k) => record[k] !== undefined);
  const testId = typeof record.test_id === "string" ? record.test_id.trim() : "";
  const role = typeof record.role === "string" ? record.role.trim() : "";
  const hasName = record.name !== undefined;
  const name = typeof record.name === "string" ? record.name.trim() : "";

  if (testId && !role) {
    const extraKeys = definedKeys.filter((k) => k !== "test_id");
    if (extraKeys.length > 0) {
      errors.push({
        field: `${fieldPrefix}.locator`,
        code: "INVALID_LOCATOR",
        message: "Locator z 'test_id' nie dopuszcza dodatkowych pól (np. 'name' ani 'role').",
      });
      return null;
    }
    return { test_id: testId };
  }
  if (role && !testId) {
    const extraKeys = definedKeys.filter((k) => k !== "role" && k !== "name");
    if (extraKeys.length > 0) {
      errors.push({
        field: `${fieldPrefix}.locator`,
        code: "INVALID_LOCATOR",
        message: "Locator z 'role' dopuszcza wyłącznie opcjonalne pole 'name'.",
      });
      return null;
    }
    if (hasName && (typeof record.name !== "string" || !name)) {
      errors.push({
        field: `${fieldPrefix}.locator.name`,
        code: "INVALID_LOCATOR",
        message: "Opcjonalne pole 'name' w locatorze 'role' musi być niepustym tekstem.",
      });
      return null;
    }
    return hasName ? { role, name } : { role };
  }

  errors.push({
    field: `${fieldPrefix}.locator`,
    code: "INVALID_LOCATOR",
    message: "Locator UI musi podawać wyłącznie 'test_id' albo 'role' (z opcjonalnym 'name').",
  });
  return null;
}

export interface DraftValidationResult {
  readonly ok: boolean;
  readonly errors: readonly ValidationIssue[];
  readonly manifest?: ScenarioManifestV1;
  readonly manifest_yaml?: string;
  readonly layout?: ScenarioTestLayout;
}

export function validateScenarioDraftInput(input: ScenarioDraftInput): DraftValidationResult {
  const errors: ValidationIssue[] = [];
  if (!isPlainObject(input)) {
    return {
      ok: false,
      errors: [
        {
          field: "body",
          code: "INVALID_PAYLOAD",
          message: "Treść żądania scenariusza musi być obiektem JSON.",
        },
      ],
    };
  }

  if (input.schema_version !== undefined && !isScenarioSchemaVersion(input.schema_version)) {
    errors.push({
      field: "schema_version",
      code: "UNSUPPORTED_SCHEMA_VERSION",
      message: "Manifest musi deklarować schema_version: 'testlab/v1' albo 'testlab/scenario-v1'.",
    });
  }

  const rawInputRecord = input as unknown as Record<string, unknown>;
  const rawScenarioId =
    typeof input.scenario_id === "string" && input.scenario_id.trim().length > 0
      ? input.scenario_id
      : typeof rawInputRecord.id === "string"
        ? rawInputRecord.id
        : input.scenario_id;
  const scenarioId = typeof rawScenarioId === "string" ? rawScenarioId.trim() : "";
  if (!SCENARIO_ID_RE.test(scenarioId)) {
    errors.push({
      field: "scenario_id",
      code: "INVALID_SCENARIO_ID",
      message:
        "Identyfikator scenariusza musi składać się z 2–64 małych liter, cyfr, '-' lub '_' i zaczynać od litery lub cyfry.",
    });
  }

  const rawTitle =
    typeof input.title === "string" && input.title.trim().length > 0
      ? input.title
      : typeof rawInputRecord.name === "string"
        ? rawInputRecord.name
        : input.title;
  const title = typeof rawTitle === "string" ? rawTitle.trim() : "";
  if (title.length < 2 || title.length > 160) {
    errors.push({
      field: "title",
      code: "INVALID_TITLE",
      message: "Tytuł scenariusza musi mieć od 2 do 160 znaków.",
    });
  }

  const fallbackGoal = title.length >= 3 ? title : scenarioId ? `Scenario ${scenarioId}` : title;
  const goal =
    input.goal === undefined || input.goal === null
      ? fallbackGoal
      : typeof input.goal === "string"
        ? input.goal.trim()
        : "";
  if (goal.length < 3 || goal.length > 2000) {
    errors.push({
      field: "goal",
      code: "INVALID_GOAL",
      message: "Cel scenariusza jest wymagany (3–2000 znaków).",
    });
  }

  const modeScope = validateModeAndScope(input.mode, input.ui_scope);
  errors.push(...modeScope.errors);

  const mode = modeScope.mode;
  const uiScope = modeScope.ui_scope;

  let entrypoint: ScenarioEntrypoint = mode ? expectedEntrypointForMode(mode) : "scenario.py";
  if (mode && input.entrypoint !== undefined && input.entrypoint !== null && input.entrypoint !== "") {
    const expectedEntry = expectedEntrypointForMode(mode);
    if (input.entrypoint !== expectedEntry) {
      errors.push({
        field: "entrypoint",
        code: "ENTRYPOINT_MODE_MISMATCH",
        message: `Dla trybu '${mode}' wymagany plik wykonawczy to '${expectedEntry}'.`,
      });
    } else {
      entrypoint = expectedEntry;
    }
  }

  const defaultTarget = mode === "ui" ? "application-ui" : "solver-runtime-cpu";
  const target =
    typeof input.target === "string" && input.target.trim().length > 0
      ? input.target.trim()
      : defaultTarget;

  const defaultProfile = mode === "ui" ? "chromium-headless" : "solver-cpu-default";
  const profile =
    typeof input.profile === "string" && input.profile.trim().length > 0
      ? input.profile.trim()
      : defaultProfile;

  const timeoutRaw = input.timeout_s ?? 120;
  const timeout_s =
    typeof timeoutRaw === "number" && Number.isInteger(timeoutRaw) && timeoutRaw >= 1 && timeoutRaw <= MAX_SCENARIO_TIMEOUT_S
      ? timeoutRaw
      : -1;
  if (timeout_s < 1) {
    errors.push({
      field: "timeout_s",
      code: "INVALID_TIMEOUT",
      message: `Limit timeout_s musi być liczbą całkowitą z zakresu 1..${MAX_SCENARIO_TIMEOUT_S}.`,
    });
  }

  const normalizedInputs: ScenarioInputRef[] = [];
  if (input.inputs !== undefined) {
    if (!Array.isArray(input.inputs)) {
      errors.push({
        field: "inputs",
        code: "INVALID_INPUTS",
        message: "Pole inputs musi być tablicą.",
      });
    } else {
      input.inputs.forEach((entry, idx) => {
        if (!isPlainObject(entry)) {
          errors.push({
            field: `inputs[${idx}]`,
            code: "INVALID_INPUT",
            message: "Każdy element inputs musi być obiektem JSON.",
          });
          return;
        }
        const path = typeof entry.path === "string" ? entry.path.trim() : "";
        const sha256 = typeof entry.sha256 === "string" ? entry.sha256.trim().toLowerCase() : "";
        const hasInputId = entry.input_id !== undefined && entry.input_id !== null && entry.input_id !== "";
        const inputId = typeof entry.input_id === "string" ? entry.input_id.trim() : "";
        const hasSource = entry.source !== undefined && entry.source !== null && entry.source !== "";
        const source = typeof entry.source === "string" ? entry.source.trim() : "";
        const hasDescription =
          entry.description !== undefined && entry.description !== null && entry.description !== "";
        const description = typeof entry.description === "string" ? entry.description.trim() : "";

        if (!path || !isSafeRelativePath(path)) {
          errors.push({
            field: `inputs[${idx}].path`,
            code: "INVALID_INPUT_PATH",
            message: "Wejście musi wskazywać bezpieczną ścieżkę względną bez segmentów '..'.",
          });
        } else if (source === "fixture" && !path.replace(/\\/g, "/").startsWith("fixtures/")) {
          errors.push({
            field: `inputs[${idx}].path`,
            code: "INVALID_FIXTURE_BOUNDARY",
            message: "Wejście ze źródłem 'fixture' musi znajdować się w katalogu 'fixtures/'.",
          });
        }
        if (!SHA256_RE.test(sha256)) {
          errors.push({
            field: `inputs[${idx}].sha256`,
            code: "INVALID_INPUT_SHA256",
            message: "Wejście wymaga poprawnego 64-znakowego skrótu SHA-256.",
          });
        }
        if (hasInputId && (typeof entry.input_id !== "string" || !IDENTIFIER_RE.test(inputId))) {
          errors.push({
            field: `inputs[${idx}].input_id`,
            code: "INVALID_INPUT_ID",
            message: "Opcjonalne pole input_id musi być poprawnym identyfikatorem tekstowym.",
          });
        }
        if (hasSource && (typeof entry.source !== "string" || !VALID_INPUT_SOURCES.has(source))) {
          errors.push({
            field: `inputs[${idx}].source`,
            code: "INVALID_INPUT_SOURCE",
            message: "Dozwolone źródła wejścia to wyłącznie 'fixture' albo 'artifact_store'.",
          });
        }
        if (hasDescription && typeof entry.description !== "string") {
          errors.push({
            field: `inputs[${idx}].description`,
            code: "INVALID_INPUT_DESCRIPTION",
            message: "Pole description w inputs musi być tekstem.",
          });
        }
        normalizedInputs.push({
          ...(hasInputId && inputId ? { input_id: inputId } : {}),
          path: path.replace(/\\/g, "/"),
          sha256,
          ...(hasSource && VALID_INPUT_SOURCES.has(source)
            ? { source: source as "fixture" | "artifact_store" }
            : {}),
          ...(hasDescription && description ? { description } : {}),
        });
      });
    }
  }

  const hasUiStagesExtension =
    (input.webgl_profile !== undefined && input.webgl_profile !== null) ||
    (input.ui_seed !== undefined && input.ui_seed !== null) ||
    (input.ui_stages !== undefined && input.ui_stages !== null) ||
    (input.ui_guardian_policy !== undefined && input.ui_guardian_policy !== null) ||
    (input.functional_verdict !== undefined && input.functional_verdict !== null) ||
    (input.visual_hygiene !== undefined && input.visual_hygiene !== null);
  const uiStagesValidation = hasUiStagesExtension
    ? validateUiStagesFields(rawInputRecord, { skipHeaderChecks: true, resolvedMode: mode })
    : undefined;
  if (uiStagesValidation && !uiStagesValidation.ok) {
    errors.push(...uiStagesValidation.errors);
  }
  const hasNonEmptyUiStages =
    mode === "ui" &&
    Array.isArray(uiStagesValidation?.ui_stages) &&
    uiStagesValidation.ui_stages.length > 0;

  const normalizedSteps: ScenarioStep[] = [];
  const stepIds = new Set<string>();
  if ((input.steps === undefined || input.steps === null) && mode === "solver_headless") {
    normalizedSteps.push({ step_id: "solve", action: "Execute solver scenario" });
    stepIds.add("solve");
  } else if (
    (input.steps === undefined ||
      input.steps === null ||
      (Array.isArray(input.steps) && input.steps.length === 0)) &&
    hasNonEmptyUiStages
  ) {
    for (const stage of uiStagesValidation!.ui_stages!) {
      if (IDENTIFIER_RE.test(stage.stage_id) && !stepIds.has(stage.stage_id)) {
        stepIds.add(stage.stage_id);
        normalizedSteps.push({ step_id: stage.stage_id, action: stage.title });
      }
    }
  } else if (!Array.isArray(input.steps) || input.steps.length === 0) {
    errors.push({
      field: "steps",
      code: "STEPS_REQUIRED",
      message: "Scenariusz musi zawierać co najmniej jeden krok.",
    });
  } else {
    input.steps.forEach((step, idx) => {
      if (!isPlainObject(step)) {
        errors.push({
          field: `steps[${idx}]`,
          code: "INVALID_STEP",
          message: "Każdy element steps musi być obiektem JSON.",
        });
        return;
      }
      const stepId = typeof step.step_id === "string" ? step.step_id.trim() : "";
      const action = typeof step.action === "string" ? step.action.trim() : "";
      if (!IDENTIFIER_RE.test(stepId)) {
        errors.push({
          field: `steps[${idx}].step_id`,
          code: "INVALID_STEP_ID",
          message: "step_id musi być poprawnym identyfikatorem (np. s1).",
        });
      } else if (stepIds.has(stepId)) {
        errors.push({
          field: `steps[${idx}].step_id`,
          code: "DUPLICATE_STEP_ID",
          message: `Zduplikowany identyfikator kroku '${stepId}'.`,
        });
      } else {
        stepIds.add(stepId);
      }
      if (!action) {
        errors.push({
          field: `steps[${idx}].action`,
          code: "EMPTY_STEP_ACTION",
          message: "Opis działania kroku nie może być pusty.",
        });
      }
      normalizedSteps.push({ step_id: stepId, action });
    });
  }

  const normalizedAssertions: ScenarioAssertion[] = [];
  const assertionIds = new Set<string>();
  const allowEmptyTopLevelAssertions =
    hasNonEmptyUiStages &&
    (input.assertions === undefined ||
      input.assertions === null ||
      (Array.isArray(input.assertions) && input.assertions.length === 0));
  if (!Array.isArray(input.assertions) || input.assertions.length === 0) {
    if (!allowEmptyTopLevelAssertions) {
      errors.push({
        field: "assertions",
        code: "ASSERTIONS_REQUIRED",
        message: "Scenariusz musi definiować co najmniej jeden oczekiwany wynik (asercję).",
      });
    }
  } else {
    input.assertions.forEach((rawAssertion, idx) => {
      const prefix = `assertions[${idx}]`;
      if (!isPlainObject(rawAssertion)) {
        errors.push({
          field: prefix,
          code: "INVALID_ASSERTION",
          message: "Każda asercja musi być obiektem JSON.",
        });
        return;
      }
      const assertionId =
        typeof rawAssertion.assertion_id === "string" ? rawAssertion.assertion_id.trim() : "";
      const hasExplicitStepId =
        rawAssertion.step_id !== undefined && rawAssertion.step_id !== null;
      const stepId = hasExplicitStepId
        ? typeof rawAssertion.step_id === "string"
          ? rawAssertion.step_id.trim()
          : ""
        : (normalizedSteps[0]?.step_id ?? "solve");
      const kind = rawAssertion.kind;
      const description =
        typeof rawAssertion.description === "string" && rawAssertion.description.trim().length > 0
          ? rawAssertion.description.trim()
          : undefined;

      if (!IDENTIFIER_RE.test(assertionId)) {
        errors.push({
          field: `${prefix}.assertion_id`,
          code: "INVALID_ASSERTION_ID",
          message: "assertion_id musi być poprawnym identyfikatorem (np. a1).",
        });
      } else if (assertionIds.has(assertionId)) {
        errors.push({
          field: `${prefix}.assertion_id`,
          code: "DUPLICATE_ASSERTION_ID",
          message: `Zduplikowany identyfikator asercji '${assertionId}'.`,
        });
      } else {
        assertionIds.add(assertionId);
      }

      if (hasExplicitStepId && (!stepId || !stepIds.has(stepId))) {
        errors.push({
          field: `${prefix}.step_id`,
          code: "UNKNOWN_STEP_REF",
          message: `Asercja '${assertionId || idx}' odwołuje się do nieistniejącego kroku '${stepId}'.`,
        });
      }

      if (kind === "ui.visible") {
        const locator = validateUiLocator(rawAssertion.locator, prefix, errors);
        if (typeof rawAssertion.expected !== "boolean") {
          errors.push({
            field: `${prefix}.expected`,
            code: "INVALID_EXPECTED",
            message: "Asercja ui.visible wymaga wartości logicznej expected (true/false).",
          });
        }
        if (locator && typeof rawAssertion.expected === "boolean") {
          normalizedAssertions.push({
            assertion_id: assertionId,
            step_id: stepId,
            kind,
            locator,
            expected: rawAssertion.expected,
            ...(description ? { description } : {}),
          });
        }
      } else if (kind === "ui.text") {
        const locator = validateUiLocator(rawAssertion.locator, prefix, errors);
        if (typeof rawAssertion.expected !== "string" || rawAssertion.expected.length === 0) {
          errors.push({
            field: `${prefix}.expected`,
            code: "INVALID_EXPECTED",
            message: "Asercja ui.text wymaga niepustego ciągu znaków expected.",
          });
        }
        if (locator && typeof rawAssertion.expected === "string" && rawAssertion.expected.length > 0) {
          normalizedAssertions.push({
            assertion_id: assertionId,
            step_id: stepId,
            kind,
            locator,
            expected: rawAssertion.expected,
            ...(description ? { description } : {}),
          });
        }
      } else if (kind === "ui.value") {
        const locator = validateUiLocator(rawAssertion.locator, prefix, errors);
        const validExpected =
          typeof rawAssertion.expected === "string" ||
          (typeof rawAssertion.expected === "number" && Number.isFinite(rawAssertion.expected));
        if (!validExpected) {
          errors.push({
            field: `${prefix}.expected`,
            code: "INVALID_EXPECTED",
            message: "Asercja ui.value wymaga tekstu lub skończonej liczby expected.",
          });
        }
        if (locator && validExpected) {
          normalizedAssertions.push({
            assertion_id: assertionId,
            step_id: stepId,
            kind,
            locator,
            expected: rawAssertion.expected as string | number,
            ...(description ? { description } : {}),
          });
        }
      } else if (kind === "solver.completed") {
        const expectedProfile =
          typeof rawAssertion.expected_profile === "string" &&
          rawAssertion.expected_profile.trim().length > 0
            ? rawAssertion.expected_profile.trim()
            : undefined;
        normalizedAssertions.push({
          assertion_id: assertionId,
          step_id: stepId,
          kind,
          ...(expectedProfile ? { expected_profile: expectedProfile } : {}),
          ...(description ? { description } : {}),
        });
      } else if (kind === "numeric.close") {
        const numAssertion = rawAssertion as unknown as NumericCloseAssertion;
        const actualArtifact =
          typeof numAssertion.actual?.artifact === "string" ? numAssertion.actual.artifact.trim() : "";
        const actualField =
          typeof numAssertion.actual?.field === "string" ? numAssertion.actual.field.trim() : "";

        const rawExpectedVal = (numAssertion as { expected_value?: unknown }).expected_value;
        let expectedValue: number | readonly number[] | undefined;
        if (rawExpectedVal !== undefined && rawExpectedVal !== null) {
          if (typeof rawExpectedVal === "number" && Number.isFinite(rawExpectedVal)) {
            expectedValue = rawExpectedVal;
          } else if (
            Array.isArray(rawExpectedVal) &&
            rawExpectedVal.length > 0 &&
            rawExpectedVal.every((v) => typeof v === "number" && Number.isFinite(v))
          ) {
            expectedValue = [...(rawExpectedVal as number[])];
          } else {
            errors.push({
              field: `${prefix}.expected_value`,
              code: "INVALID_EXPECTED_VALUE",
              message:
                "expected_value w numeric.close musi być skończoną liczbą albo niepustą tablicą skończonych liczb.",
            });
          }
        }

        const hasExplicitReference =
          rawAssertion.reference !== undefined && rawAssertion.reference !== null;
        const rawRefField =
          typeof numAssertion.reference?.field === "string" ? numAssertion.reference.field.trim() : "";
        const refField =
          !hasExplicitReference && expectedValue !== undefined ? actualField : rawRefField;
        const refSha =
          typeof numAssertion.reference?.sha256 === "string" &&
          numAssertion.reference.sha256.trim().length > 0
            ? numAssertion.reference.sha256.trim().toLowerCase()
            : undefined;
        const refSource =
          typeof numAssertion.reference?.source === "string" &&
          numAssertion.reference.source.trim().length > 0
            ? numAssertion.reference.source.trim()
            : undefined;
        const rawOracleRunId: unknown = numAssertion.reference?.oracle_run_id;
        const rawOracleArtifactPath: unknown = numAssertion.reference?.oracle_artifact_path;
        const rawOracleArtifactSha: unknown = numAssertion.reference?.oracle_artifact_sha256;
        const oracleRunId = typeof rawOracleRunId === "string" ? rawOracleRunId.trim() : undefined;
        const oracleArtifactPath = typeof rawOracleArtifactPath === "string"
          ? rawOracleArtifactPath.trim() : undefined;
        const oracleArtifactSha = typeof rawOracleArtifactSha === "string"
          ? rawOracleArtifactSha.trim().toLowerCase() : undefined;
        const unit = typeof numAssertion.unit === "string" ? numAssertion.unit.trim() : "";

        const rawToleranceProfile = (numAssertion as { tolerance_profile?: unknown }).tolerance_profile;
        let toleranceProfile: ToleranceProfileId | undefined;
        if (rawToleranceProfile !== undefined && rawToleranceProfile !== null) {
          if (isToleranceProfileId(rawToleranceProfile)) {
            toleranceProfile = rawToleranceProfile;
          } else {
            errors.push({
              field: `${prefix}.tolerance_profile`,
              code: "INVALID_TOLERANCE_PROFILE",
              message: `Nieznany profil tolerancji '${String(rawToleranceProfile)}'.`,
            });
          }
        }

        const rawApplyOnSweep = (numAssertion as { apply_on_sweep?: unknown }).apply_on_sweep;
        let applyOnSweep: SweepApplicationScope | undefined;
        if (rawApplyOnSweep !== undefined && rawApplyOnSweep !== null) {
          if (isSweepApplicationScope(rawApplyOnSweep)) {
            applyOnSweep = rawApplyOnSweep;
          } else {
            errors.push({
              field: `${prefix}.apply_on_sweep`,
              code: "INVALID_APPLY_ON_SWEEP",
              message: "apply_on_sweep musi mieć wartość 'all' albo 'finest_only'.",
            });
          }
        }

        const rawAtol = (numAssertion as { atol?: unknown }).atol;
        const rawRtol = (numAssertion as { rtol?: unknown }).rtol;
        const explicitValidAtol =
          typeof rawAtol === "number" && Number.isFinite(rawAtol) && rawAtol >= 0;
        const explicitValidRtol =
          typeof rawRtol === "number" && Number.isFinite(rawRtol) && rawRtol >= 0;
        const validAtol =
          explicitValidAtol ||
          (rawAtol === undefined && (explicitValidRtol || toleranceProfile !== undefined));
        const validRtol =
          explicitValidRtol ||
          (rawRtol === undefined && (explicitValidAtol || toleranceProfile !== undefined));

        if (!actualArtifact || !isSafeRelativePath(actualArtifact)) {
          errors.push({
            field: `${prefix}.actual.artifact`,
            code: "INVALID_NUMERIC_ACTUAL",
            message: "numeric.close wymaga bezpiecznej ścieżki względnej actual.artifact wewnątrz katalogu wyników.",
          });
        }
        if (!actualField) {
          errors.push({
            field: `${prefix}.actual.field`,
            code: "INVALID_NUMERIC_ACTUAL",
            message: "numeric.close wymaga nazwy pola actual.field.",
          });
        }
        if (!refField) {
          errors.push({
            field: `${prefix}.reference.field`,
            code: "INVALID_NUMERIC_REFERENCE",
            message: "numeric.close wymaga nazwy pola reference.field albo inline expected_value.",
          });
        }
        if (refSha !== undefined && !SHA256_RE.test(refSha)) {
          errors.push({
            field: `${prefix}.reference.sha256`,
            code: "INVALID_REFERENCE_SHA256",
            message: "reference.sha256 musi być 64-znakowym skrótem SHA-256.",
          });
        }
        if (rawOracleRunId !== undefined && (!oracleRunId || Array.from(oracleRunId).length > 120)) {
          errors.push({
            field: `${prefix}.reference.oracle_run_id`,
            code: "INVALID_ORACLE_RUN_ID",
            message: "reference.oracle_run_id musi zawierać od 1 do 120 znaków.",
          });
        }
        if (
          rawOracleArtifactPath !== undefined &&
          (!oracleArtifactPath || Array.from(oracleArtifactPath).length > 260 || !isSafeRelativePath(oracleArtifactPath))
        ) {
          errors.push({
            field: `${prefix}.reference.oracle_artifact_path`,
            code: "INVALID_ORACLE_ARTIFACT_PATH",
            message: "reference.oracle_artifact_path musi być bezpieczną ścieżką względną o długości do 260 znaków.",
          });
        }
        if (
          rawOracleArtifactSha !== undefined &&
          (oracleArtifactSha === undefined || !SHA256_RE.test(oracleArtifactSha))
        ) {
          errors.push({
            field: `${prefix}.reference.oracle_artifact_sha256`,
            code: "INVALID_ORACLE_ARTIFACT_SHA256",
            message: "reference.oracle_artifact_sha256 musi być 64-znakowym skrótem SHA-256.",
          });
        }
        if (!unit) {
          errors.push({
            field: `${prefix}.unit`,
            code: "INVALID_UNIT",
            message: "numeric.close wymaga określenia jednostki (np. '1', 'A/m', 'T', 'J/m^3').",
          });
        }
        if (!validAtol) {
          errors.push({
            field: `${prefix}.atol`,
            code: "INVALID_ATOL",
            message: "Tolerancja bezwzględna atol musi być liczbą nieujemną.",
          });
        }
        if (!validRtol) {
          errors.push({
            field: `${prefix}.rtol`,
            code: "INVALID_RTOL",
            message: "Tolerancja względna rtol musi być liczbą nieujemną.",
          });
        }

        const rawNorm = (numAssertion as { norm?: unknown }).norm;
        if (
          rawNorm !== undefined &&
          rawNorm !== null &&
          rawNorm !== "abs" &&
          rawNorm !== "rel" &&
          rawNorm !== "l2" &&
          rawNorm !== "linf"
        ) {
          errors.push({
            field: `${prefix}.norm`,
            code: "INVALID_NORM",
            message: "norm w numeric.close musi mieć wartość 'abs', 'rel', 'l2' albo 'linf'.",
          });
        }
        const norm =
          rawNorm === "abs" || rawNorm === "rel" || rawNorm === "l2" || rawNorm === "linf"
            ? rawNorm
            : undefined;
        const rawSourceLine = (numAssertion as { source_line?: unknown }).source_line;
        const sourceLine =
          typeof rawSourceLine === "number" && Number.isInteger(rawSourceLine) && rawSourceLine >= 1
            ? rawSourceLine
            : undefined;

        normalizedAssertions.push({
          assertion_id: assertionId,
          step_id: stepId,
          kind,
          actual: { artifact: actualArtifact, field: actualField },
          reference: {
            ...(refSha ? { sha256: refSha } : {}),
            field: refField,
            ...(refSource ? { source: refSource } : {}),
            ...(oracleRunId ? { oracle_run_id: oracleRunId } : {}),
            ...(oracleArtifactPath ? { oracle_artifact_path: oracleArtifactPath } : {}),
            ...(oracleArtifactSha ? { oracle_artifact_sha256: oracleArtifactSha } : {}),
          },
          ...(expectedValue !== undefined ? { expected_value: expectedValue } : {}),
          ...(norm ? { norm } : {}),
          ...(toleranceProfile ? { tolerance_profile: toleranceProfile } : {}),
          ...(applyOnSweep ? { apply_on_sweep: applyOnSweep } : {}),
          ...(sourceLine !== undefined ? { source_line: sourceLine } : {}),
          unit,
          atol: explicitValidAtol ? rawAtol : 0,
          rtol: explicitValidRtol ? rawRtol : 0,
          ...(description ? { description } : {}),
        });
      } else if (kind === "parity.close") {
        const parityAssertion = rawAssertion as unknown as ParityCloseAssertion;
        const actualArtifact =
          typeof parityAssertion.actual?.artifact === "string"
            ? parityAssertion.actual.artifact.trim()
            : "";
        const actualField =
          typeof parityAssertion.actual?.field === "string"
            ? parityAssertion.actual.field.trim()
            : "";
        const baselineSource = parityAssertion.baseline?.source;
        const baselineField =
          typeof parityAssertion.baseline?.field === "string"
            ? parityAssertion.baseline.field.trim()
            : "";
        const baselineVariantId =
          typeof parityAssertion.baseline?.variant_id === "string" &&
          parityAssertion.baseline.variant_id.trim().length > 0
            ? parityAssertion.baseline.variant_id.trim()
            : undefined;
        const unit = typeof parityAssertion.unit === "string" ? parityAssertion.unit.trim() : "";

        const rawToleranceProfile = (parityAssertion as { tolerance_profile?: unknown }).tolerance_profile;
        let toleranceProfile: ToleranceProfileId | undefined;
        if (rawToleranceProfile !== undefined && rawToleranceProfile !== null) {
          if (isToleranceProfileId(rawToleranceProfile)) {
            toleranceProfile = rawToleranceProfile;
          } else {
            errors.push({
              field: `${prefix}.tolerance_profile`,
              code: "INVALID_TOLERANCE_PROFILE",
              message: `Nieznany profil tolerancji '${String(rawToleranceProfile)}'.`,
            });
          }
        }

        const rawApplyOnSweep = (parityAssertion as { apply_on_sweep?: unknown }).apply_on_sweep;
        let applyOnSweep: SweepApplicationScope | undefined;
        if (rawApplyOnSweep !== undefined && rawApplyOnSweep !== null) {
          if (isSweepApplicationScope(rawApplyOnSweep)) {
            applyOnSweep = rawApplyOnSweep;
          } else {
            errors.push({
              field: `${prefix}.apply_on_sweep`,
              code: "INVALID_APPLY_ON_SWEEP",
              message: "apply_on_sweep musi mieć wartość 'all' albo 'finest_only'.",
            });
          }
        }

        const rawAtol = (parityAssertion as { atol?: unknown }).atol;
        const rawRtol = (parityAssertion as { rtol?: unknown }).rtol;
        const explicitValidAtol =
          typeof rawAtol === "number" && Number.isFinite(rawAtol) && rawAtol >= 0;
        const explicitValidRtol =
          typeof rawRtol === "number" && Number.isFinite(rawRtol) && rawRtol >= 0;
        const validAtol =
          explicitValidAtol ||
          (rawAtol === undefined && (explicitValidRtol || toleranceProfile !== undefined));
        const validRtol =
          explicitValidRtol ||
          (rawRtol === undefined && (explicitValidAtol || toleranceProfile !== undefined));

        const rawNorm = (parityAssertion as { norm?: unknown }).norm;
        if (
          rawNorm !== undefined &&
          rawNorm !== null &&
          rawNorm !== "abs" &&
          rawNorm !== "rel" &&
          rawNorm !== "l2" &&
          rawNorm !== "linf"
        ) {
          errors.push({
            field: `${prefix}.norm`,
            code: "INVALID_NORM",
            message: "norm w parity.close musi mieć wartość 'abs', 'rel', 'l2' albo 'linf'.",
          });
        }
        const norm =
          rawNorm === "abs" || rawNorm === "rel" || rawNorm === "l2" || rawNorm === "linf"
            ? rawNorm
            : "linf";
        const rawSourceLine = (parityAssertion as { source_line?: unknown }).source_line;
        const sourceLine =
          typeof rawSourceLine === "number" && Number.isInteger(rawSourceLine) && rawSourceLine >= 1
            ? rawSourceLine
            : undefined;

        if (!actualArtifact || !isSafeRelativePath(actualArtifact)) {
          errors.push({
            field: `${prefix}.actual.artifact`,
            code: "INVALID_PARITY_ACTUAL",
            message: "parity.close wymaga bezpiecznej ścieżki względnej actual.artifact.",
          });
        }
        if (!actualField) {
          errors.push({
            field: `${prefix}.actual.field`,
            code: "INVALID_PARITY_ACTUAL",
            message: "parity.close wymaga nazwy pola actual.field.",
          });
        }
        if (!isPhysicsBaselineSource(baselineSource)) {
          errors.push({
            field: `${prefix}.baseline.source`,
            code: "INVALID_PARITY_BASELINE",
            message:
              "parity.close wymaga baseline.source ('oracle_mumax3', 'baseline_variant' lub 'analytical').",
          });
        }
        if (!baselineField) {
          errors.push({
            field: `${prefix}.baseline.field`,
            code: "INVALID_PARITY_BASELINE",
            message: "parity.close wymaga nazwy pola baseline.field.",
          });
        }
        if (!unit) {
          errors.push({
            field: `${prefix}.unit`,
            code: "INVALID_UNIT",
            message: "parity.close wymaga określenia jednostki SI.",
          });
        }
        if (!validAtol) {
          errors.push({
            field: `${prefix}.atol`,
            code: "INVALID_ATOL",
            message: "Tolerancja atol w parity.close musi być liczbą nieujemną.",
          });
        }
        if (!validRtol) {
          errors.push({
            field: `${prefix}.rtol`,
            code: "INVALID_RTOL",
            message: "Tolerancja rtol w parity.close musi być liczbą nieujemną.",
          });
        }

        normalizedAssertions.push({
          assertion_id: assertionId,
          step_id: stepId,
          kind,
          actual: { artifact: actualArtifact, field: actualField },
          baseline: {
            source: isPhysicsBaselineSource(baselineSource) ? baselineSource : "oracle_mumax3",
            ...(baselineVariantId ? { variant_id: baselineVariantId } : {}),
            field: baselineField,
          },
          norm,
          ...(toleranceProfile ? { tolerance_profile: toleranceProfile } : {}),
          ...(applyOnSweep ? { apply_on_sweep: applyOnSweep } : {}),
          ...(sourceLine !== undefined ? { source_line: sourceLine } : {}),
          unit,
          atol: explicitValidAtol ? rawAtol : 0,
          rtol: explicitValidRtol ? rawRtol : 0,
          ...(description ? { description } : {}),
        });
      } else if (kind === "series.close") {
        const metric = typeof rawAssertion.metric === "string" ? rawAssertion.metric.trim() : "";
        const unit = typeof rawAssertion.unit === "string" ? rawAssertion.unit.trim() : "";
        const rawArtifact = rawAssertion.artifact;
        const artifact =
          typeof rawArtifact === "string" && rawArtifact.trim().length > 0
            ? rawArtifact.trim()
            : undefined;
        const baselineSource = rawAssertion.baseline_source;
        const baselineVariantId =
          typeof rawAssertion.baseline_variant_id === "string" &&
          rawAssertion.baseline_variant_id.trim().length > 0
            ? rawAssertion.baseline_variant_id.trim()
            : undefined;
        const maxRelL2 = rawAssertion.max_rel_l2;
        const maxLinf = rawAssertion.max_linf;
        const maxLagS = rawAssertion.max_lag_s;
        const maxSwitchTimeErrS = rawAssertion.max_switch_time_err_s;
        const minDomainCoverage = rawAssertion.min_domain_coverage;

        if (!metric) {
          errors.push({
            field: `${prefix}.metric`,
            code: "INVALID_SERIES_METRIC",
            message: "series.close wymaga niepustej nazwy metryki (np. 'mx').",
          });
        }
        if (!unit) {
          errors.push({
            field: `${prefix}.unit`,
            code: "INVALID_UNIT",
            message: "series.close wymaga określenia jednostki SI.",
          });
        }
        if (rawArtifact !== undefined && rawArtifact !== null && (!artifact || !isSafeRelativePath(artifact))) {
          errors.push({
            field: `${prefix}.artifact`,
            code: "INVALID_SERIES_ARTIFACT",
            message: "series.close.artifact musi być bezpieczną ścieżką względną.",
          });
        }
        if (!isPhysicsBaselineSource(baselineSource)) {
          errors.push({
            field: `${prefix}.baseline_source`,
            code: "INVALID_SERIES_BASELINE",
            message:
              "series.close wymaga baseline_source ('oracle_mumax3', 'baseline_variant' lub 'analytical').",
          });
        }
        const validMaxRelL2 =
          typeof maxRelL2 === "number" && Number.isFinite(maxRelL2) && maxRelL2 >= 0;
        if (!validMaxRelL2) {
          errors.push({
            field: `${prefix}.max_rel_l2`,
            code: "INVALID_TOLERANCE",
            message: "series.close.max_rel_l2 musi być skończoną liczbą nieujemną.",
          });
        }
        const validMaxLinf =
          typeof maxLinf === "number" && Number.isFinite(maxLinf) && maxLinf >= 0;
        if (!validMaxLinf) {
          errors.push({
            field: `${prefix}.max_linf`,
            code: "INVALID_TOLERANCE",
            message: "series.close.max_linf musi być skończoną liczbą nieujemną.",
          });
        }
        if (
          maxLagS !== undefined &&
          maxLagS !== null &&
          !(typeof maxLagS === "number" && Number.isFinite(maxLagS) && maxLagS >= 0)
        ) {
          errors.push({
            field: `${prefix}.max_lag_s`,
            code: "INVALID_TOLERANCE",
            message: "series.close.max_lag_s musi być skończoną liczbą nieujemną.",
          });
        }
        if (
          maxSwitchTimeErrS !== undefined &&
          maxSwitchTimeErrS !== null &&
          !(
            typeof maxSwitchTimeErrS === "number" &&
            Number.isFinite(maxSwitchTimeErrS) &&
            maxSwitchTimeErrS >= 0
          )
        ) {
          errors.push({
            field: `${prefix}.max_switch_time_err_s`,
            code: "INVALID_TOLERANCE",
            message: "series.close.max_switch_time_err_s musi być skończoną liczbą nieujemną.",
          });
        }
        if (
          minDomainCoverage !== undefined &&
          minDomainCoverage !== null &&
          !(
            typeof minDomainCoverage === "number" &&
            Number.isFinite(minDomainCoverage) &&
            minDomainCoverage > 0 &&
            minDomainCoverage <= 1
          )
        ) {
          errors.push({
            field: `${prefix}.min_domain_coverage`,
            code: "INVALID_SERIES_COVERAGE",
            message: "series.close.min_domain_coverage musi należeć do przedziału (0, 1].",
          });
        }

        const rawToleranceProfile = rawAssertion.tolerance_profile;
        if (
          rawToleranceProfile !== undefined &&
          rawToleranceProfile !== null &&
          !isToleranceProfileId(rawToleranceProfile)
        ) {
          errors.push({
            field: `${prefix}.tolerance_profile`,
            code: "INVALID_TOLERANCE_PROFILE",
            message: `Nieznany profil tolerancji '${String(rawToleranceProfile)}'.`,
          });
        }
        const rawApplyOnSweep = rawAssertion.apply_on_sweep;
        if (
          rawApplyOnSweep !== undefined &&
          rawApplyOnSweep !== null &&
          !isSweepApplicationScope(rawApplyOnSweep)
        ) {
          errors.push({
            field: `${prefix}.apply_on_sweep`,
            code: "INVALID_APPLY_ON_SWEEP",
            message: "apply_on_sweep musi mieć wartość 'all' albo 'finest_only'.",
          });
        }

        normalizedAssertions.push({
          assertion_id: assertionId,
          step_id: stepId,
          kind,
          metric,
          unit,
          ...(artifact ? { artifact } : {}),
          baseline_source: isPhysicsBaselineSource(baselineSource)
            ? baselineSource
            : "oracle_mumax3",
          ...(baselineVariantId ? { baseline_variant_id: baselineVariantId } : {}),
          max_rel_l2: validMaxRelL2 ? maxRelL2 : 0,
          max_linf: validMaxLinf ? maxLinf : 0,
          ...(typeof maxLagS === "number" && Number.isFinite(maxLagS) && maxLagS >= 0
            ? { max_lag_s: maxLagS }
            : {}),
          ...(typeof maxSwitchTimeErrS === "number" &&
          Number.isFinite(maxSwitchTimeErrS) &&
          maxSwitchTimeErrS >= 0
            ? { max_switch_time_err_s: maxSwitchTimeErrS }
            : {}),
          ...(typeof minDomainCoverage === "number" &&
          Number.isFinite(minDomainCoverage) &&
          minDomainCoverage > 0 &&
          minDomainCoverage <= 1
            ? { min_domain_coverage: minDomainCoverage }
            : {}),
          ...(isToleranceProfileId(rawToleranceProfile)
            ? { tolerance_profile: rawToleranceProfile }
            : {}),
          ...(isSweepApplicationScope(rawApplyOnSweep) ? { apply_on_sweep: rawApplyOnSweep } : {}),
          ...(description ? { description } : {}),
        });
      } else if (kind === "field3d.close") {
        const quantity =
          typeof rawAssertion.quantity === "string" ? rawAssertion.quantity.trim() : "";
        const baselineSource = rawAssertion.baseline_source;
        const baselineVariantId =
          typeof rawAssertion.baseline_variant_id === "string" &&
          rawAssertion.baseline_variant_id.trim().length > 0
            ? rawAssertion.baseline_variant_id.trim()
            : undefined;
        const rawArtifact = rawAssertion.artifact;
        const artifact =
          typeof rawArtifact === "string" && rawArtifact.trim().length > 0
            ? rawArtifact.trim()
            : undefined;
        const stageId =
          typeof rawAssertion.stage_id === "string" && rawAssertion.stage_id.trim().length > 0
            ? rawAssertion.stage_id.trim()
            : undefined;
        const rawInvariance = rawAssertion.invariance ?? "none";

        if (!quantity) {
          errors.push({
            field: `${prefix}.quantity`,
            code: "INVALID_FIELD3D_QUANTITY",
            message: "field3d.close wymaga określenia pola fizycznego quantity (np. 'm').",
          });
        }
        if (!isPhysicsBaselineSource(baselineSource)) {
          errors.push({
            field: `${prefix}.baseline_source`,
            code: "INVALID_FIELD3D_BASELINE",
            message:
              "field3d.close wymaga baseline_source ('oracle_mumax3', 'baseline_variant' lub 'analytical').",
          });
        }
        if (rawArtifact !== undefined && rawArtifact !== null && (!artifact || !isSafeRelativePath(artifact))) {
          errors.push({
            field: `${prefix}.artifact`,
            code: "INVALID_FIELD3D_ARTIFACT",
            message: "field3d.close.artifact musi być bezpieczną ścieżką względną.",
          });
        }
        if (!isField3dInvarianceKind(rawInvariance)) {
          errors.push({
            field: `${prefix}.invariance`,
            code: "INVALID_FIELD3D_INVARIANCE",
            message: `Nieznany tryb niezmienniczości field3d.close '${String(rawInvariance)}'.`,
          });
        }

        const toleranceFields = [
          "max_rel_l2_global",
          "max_linf_global",
          "max_rel_l2_interior",
          "max_linf_interior",
          "max_core_shift_nm",
          "max_skyrmion_charge_err",
          "max_unit_norm_defect",
        ] as const;
        const parsedTolerances: Partial<Record<(typeof toleranceFields)[number], number>> = {};
        let hasAnyField3dThreshold = false;

        for (const key of toleranceFields) {
          const val = rawAssertion[key];
          if (val === undefined || val === null) continue;
          hasAnyField3dThreshold = true;
          if (typeof val === "number" && Number.isFinite(val) && val >= 0) {
            parsedTolerances[key] = val;
          } else {
            errors.push({
              field: `${prefix}.${key}`,
              code: "INVALID_TOLERANCE",
              message: `field3d.close.${key} musi być skończoną liczbą nieujemną.`,
            });
          }
        }

        if (!hasAnyField3dThreshold) {
          errors.push({
            field: prefix,
            code: "INVALID_TOLERANCE",
            message: "field3d.close wymaga co najmniej jednego progu błędu (np. max_rel_l2_interior).",
          });
        }

        const minOverlap = rawAssertion.min_volume_overlap_ratio;
        if (
          minOverlap !== undefined &&
          minOverlap !== null &&
          !(typeof minOverlap === "number" && Number.isFinite(minOverlap) && minOverlap > 0 && minOverlap <= 1)
        ) {
          errors.push({
            field: `${prefix}.min_volume_overlap_ratio`,
            code: "INVALID_FIELD3D_OVERLAP",
            message: "min_volume_overlap_ratio musi należeć do przedziału (0, 1].",
          });
        }

        const interiorMargin = rawAssertion.interior_margin_cells;
        if (
          interiorMargin !== undefined &&
          interiorMargin !== null &&
          !(typeof interiorMargin === "number" && Number.isFinite(interiorMargin) && interiorMargin >= 0)
        ) {
          errors.push({
            field: `${prefix}.interior_margin_cells`,
            code: "INVALID_FIELD3D_MARGIN",
            message: "interior_margin_cells musi być skończoną liczbą nieujemną.",
          });
        }

        const retainArchive = rawAssertion.retain_raw_field_archive;
        if (
          retainArchive !== undefined &&
          retainArchive !== null &&
          retainArchive !== "on_failure" &&
          retainArchive !== "always" &&
          retainArchive !== "never"
        ) {
          errors.push({
            field: `${prefix}.retain_raw_field_archive`,
            code: "INVALID_FIELD3D_ARCHIVE_POLICY",
            message: "retain_raw_field_archive musi mieć wartość 'on_failure', 'always' albo 'never'.",
          });
        }

        const rawToleranceProfile = rawAssertion.tolerance_profile;
        if (
          rawToleranceProfile !== undefined &&
          rawToleranceProfile !== null &&
          !isToleranceProfileId(rawToleranceProfile)
        ) {
          errors.push({
            field: `${prefix}.tolerance_profile`,
            code: "INVALID_TOLERANCE_PROFILE",
            message: `Nieznany profil tolerancji '${String(rawToleranceProfile)}'.`,
          });
        }
        const rawApplyOnSweep = rawAssertion.apply_on_sweep;
        if (
          rawApplyOnSweep !== undefined &&
          rawApplyOnSweep !== null &&
          !isSweepApplicationScope(rawApplyOnSweep)
        ) {
          errors.push({
            field: `${prefix}.apply_on_sweep`,
            code: "INVALID_APPLY_ON_SWEEP",
            message: "apply_on_sweep musi mieć wartość 'all' albo 'finest_only'.",
          });
        }

        normalizedAssertions.push({
          assertion_id: assertionId,
          step_id: stepId,
          kind,
          quantity,
          baseline_source: isPhysicsBaselineSource(baselineSource)
            ? baselineSource
            : "oracle_mumax3",
          ...(baselineVariantId ? { baseline_variant_id: baselineVariantId } : {}),
          ...(artifact ? { artifact } : {}),
          ...(stageId ? { stage_id: stageId } : {}),
          invariance: isField3dInvarianceKind(rawInvariance) ? rawInvariance : "none",
          ...parsedTolerances,
          ...(typeof minOverlap === "number" &&
          Number.isFinite(minOverlap) &&
          minOverlap > 0 &&
          minOverlap <= 1
            ? { min_volume_overlap_ratio: minOverlap }
            : {}),
          ...(typeof interiorMargin === "number" &&
          Number.isFinite(interiorMargin) &&
          interiorMargin >= 0
            ? { interior_margin_cells: interiorMargin }
            : {}),
          ...(retainArchive === "on_failure" ||
          retainArchive === "always" ||
          retainArchive === "never"
            ? { retain_raw_field_archive: retainArchive }
            : {}),
          ...(isToleranceProfileId(rawToleranceProfile)
            ? { tolerance_profile: rawToleranceProfile }
            : {}),
          ...(isSweepApplicationScope(rawApplyOnSweep) ? { apply_on_sweep: rawApplyOnSweep } : {}),
          ...(description ? { description } : {}),
        });
      } else if (kind === "convergence.order") {
        const metric = typeof rawAssertion.metric === "string" ? rawAssertion.metric.trim() : "";
        const rawArtifact = rawAssertion.artifact;
        const artifact =
          typeof rawArtifact === "string" && rawArtifact.trim().length > 0
            ? rawArtifact.trim()
            : undefined;
        const minOrderP = rawAssertion.min_order_p;
        const rawMinR2 = rawAssertion.min_r2;
        const rawRequireMonotonic = rawAssertion.require_monotonic_tail;
        const noiseFloor = rawAssertion.noise_floor;
        const maxFinestError = rawAssertion.max_finest_error;
        const maxGciFine = rawAssertion.max_gci_fine;

        if (!metric) {
          errors.push({
            field: `${prefix}.metric`,
            code: "INVALID_CONVERGENCE_METRIC",
            message: "convergence.order wymaga niepustej nazwy metryki błędu (np. 'l2_error').",
          });
        }
        if (rawArtifact !== undefined && rawArtifact !== null && (!artifact || !isSafeRelativePath(artifact))) {
          errors.push({
            field: `${prefix}.artifact`,
            code: "INVALID_CONVERGENCE_ARTIFACT",
            message: "convergence.order.artifact musi być bezpieczną ścieżką względną.",
          });
        }
        const validMinOrderP =
          typeof minOrderP === "number" && Number.isFinite(minOrderP) && minOrderP > 0;
        if (!validMinOrderP) {
          errors.push({
            field: `${prefix}.min_order_p`,
            code: "INVALID_MIN_ORDER_P",
            message: "convergence.order.min_order_p musi być dodatnią liczbą skończoną.",
          });
        }
        if (
          rawMinR2 !== undefined &&
          !(typeof rawMinR2 === "number" && Number.isFinite(rawMinR2) && rawMinR2 > 0 && rawMinR2 <= 1)
        ) {
          errors.push({
            field: `${prefix}.min_r2`,
            code: "INVALID_MIN_R2",
            message: "convergence.order.min_r2 musi należeć do przedziału (0, 1].",
          });
        }
        if (rawRequireMonotonic !== undefined && typeof rawRequireMonotonic !== "boolean") {
          errors.push({
            field: `${prefix}.require_monotonic_tail`,
            code: "INVALID_CONVERGENCE_MONOTONIC_TAIL",
            message: "convergence.order.require_monotonic_tail musi być wartością logiczną.",
          });
        }
        for (const [key, val] of [
          ["noise_floor", noiseFloor],
          ["max_finest_error", maxFinestError],
          ["max_gci_fine", maxGciFine],
        ] as const) {
          if (
            val !== undefined &&
            val !== null &&
            !(typeof val === "number" && Number.isFinite(val) && val >= 0)
          ) {
            errors.push({
              field: `${prefix}.${key}`,
              code: "INVALID_TOLERANCE",
              message: `convergence.order.${key} musi być skończoną liczbą nieujemną.`,
            });
          }
        }

        normalizedAssertions.push({
          assertion_id: assertionId,
          step_id: stepId,
          kind,
          metric,
          ...(artifact ? { artifact } : {}),
          min_order_p: validMinOrderP ? minOrderP : 1,
          ...(typeof rawMinR2 === "number" &&
          Number.isFinite(rawMinR2) &&
          rawMinR2 > 0 &&
          rawMinR2 <= 1
            ? { min_r2: rawMinR2 }
            : {}),
          ...(typeof rawRequireMonotonic === "boolean"
            ? { require_monotonic_tail: rawRequireMonotonic }
            : {}),
          ...(typeof noiseFloor === "number" && Number.isFinite(noiseFloor) && noiseFloor >= 0
            ? { noise_floor: noiseFloor }
            : {}),
          ...(typeof maxFinestError === "number" &&
          Number.isFinite(maxFinestError) &&
          maxFinestError >= 0
            ? { max_finest_error: maxFinestError }
            : {}),
          ...(typeof maxGciFine === "number" && Number.isFinite(maxGciFine) && maxGciFine >= 0
            ? { max_gci_fine: maxGciFine }
            : {}),
          ...(description ? { description } : {}),
        });
      } else if (kind === "spectrum.peaks") {
        const rawArtifact = rawAssertion.artifact ?? "spectrum.json";
        const artifact = typeof rawArtifact === "string" ? rawArtifact.trim() : "";
        const maxFreqErrGhz = rawAssertion.max_freq_err_ghz;
        const maxFwhmRelErr = rawAssertion.max_fwhm_rel_err;
        const maxDampingRelErr = rawAssertion.max_damping_rel_err;
        const rawExpectedPeaks = rawAssertion.expected_peaks_ghz;
        const baselineSource = rawAssertion.baseline_source;
        const baselineVariantId =
          typeof rawAssertion.baseline_variant_id === "string" &&
          rawAssertion.baseline_variant_id.trim().length > 0
            ? rawAssertion.baseline_variant_id.trim()
            : undefined;
        const dispersionRelation = rawAssertion.dispersion_relation;

        if (!artifact || !isSafeRelativePath(artifact)) {
          errors.push({
            field: `${prefix}.artifact`,
            code: "INVALID_SPECTRUM_ARTIFACT",
            message: "spectrum.peaks wymaga bezpiecznej ścieżki względnej artifact (np. 'spectrum.json').",
          });
        }
        const validMaxFreq =
          typeof maxFreqErrGhz === "number" &&
          Number.isFinite(maxFreqErrGhz) &&
          maxFreqErrGhz >= 0;
        if (!validMaxFreq) {
          errors.push({
            field: `${prefix}.max_freq_err_ghz`,
            code: "INVALID_TOLERANCE",
            message: "spectrum.peaks.max_freq_err_ghz musi być skończoną liczbą nieujemną.",
          });
        }
        if (
          maxFwhmRelErr !== undefined &&
          maxFwhmRelErr !== null &&
          !(typeof maxFwhmRelErr === "number" && Number.isFinite(maxFwhmRelErr) && maxFwhmRelErr >= 0)
        ) {
          errors.push({
            field: `${prefix}.max_fwhm_rel_err`,
            code: "INVALID_TOLERANCE",
            message: "spectrum.peaks.max_fwhm_rel_err musi być skończoną liczbą nieujemną.",
          });
        }
        if (
          maxDampingRelErr !== undefined &&
          maxDampingRelErr !== null &&
          !(
            typeof maxDampingRelErr === "number" &&
            Number.isFinite(maxDampingRelErr) &&
            maxDampingRelErr >= 0
          )
        ) {
          errors.push({
            field: `${prefix}.max_damping_rel_err`,
            code: "INVALID_TOLERANCE",
            message: "spectrum.peaks.max_damping_rel_err musi być skończoną liczbą nieujemną.",
          });
        }
        if (
          rawExpectedPeaks !== undefined &&
          rawExpectedPeaks !== null &&
          !(
            Array.isArray(rawExpectedPeaks) &&
            rawExpectedPeaks.length > 0 &&
            rawExpectedPeaks.every((v) => typeof v === "number" && Number.isFinite(v) && v >= 0)
          )
        ) {
          errors.push({
            field: `${prefix}.expected_peaks_ghz`,
            code: "INVALID_SPECTRUM_PEAKS",
            message: "expected_peaks_ghz musi być niepustą tablicą nieujemnych częstotliwości GHz.",
          });
        }
        if (
          baselineSource !== undefined &&
          baselineSource !== null &&
          !isPhysicsBaselineSource(baselineSource)
        ) {
          errors.push({
            field: `${prefix}.baseline_source`,
            code: "INVALID_SPECTRUM_BASELINE",
            message:
              "baseline_source w spectrum.peaks musi mieć wartość 'oracle_mumax3', 'baseline_variant' lub 'analytical'.",
          });
        }
        if (
          dispersionRelation !== undefined &&
          dispersionRelation !== null &&
          dispersionRelation !== "kittel" &&
          dispersionRelation !== "kalinikos_slavin"
        ) {
          errors.push({
            field: `${prefix}.dispersion_relation`,
            code: "INVALID_DISPERSION_RELATION",
            message: "dispersion_relation musi mieć wartość 'kittel' albo 'kalinikos_slavin'.",
          });
        }
        const rawApplyOnSweep = rawAssertion.apply_on_sweep;
        if (
          rawApplyOnSweep !== undefined &&
          rawApplyOnSweep !== null &&
          !isSweepApplicationScope(rawApplyOnSweep)
        ) {
          errors.push({
            field: `${prefix}.apply_on_sweep`,
            code: "INVALID_APPLY_ON_SWEEP",
            message: "apply_on_sweep musi mieć wartość 'all' albo 'finest_only'.",
          });
        }

        normalizedAssertions.push({
          assertion_id: assertionId,
          step_id: stepId,
          kind,
          artifact,
          ...(Array.isArray(rawExpectedPeaks) && rawExpectedPeaks.length > 0
            ? { expected_peaks_ghz: [...(rawExpectedPeaks as number[])] }
            : {}),
          ...(isPhysicsBaselineSource(baselineSource) ? { baseline_source: baselineSource } : {}),
          ...(baselineVariantId ? { baseline_variant_id: baselineVariantId } : {}),
          ...(dispersionRelation === "kittel" || dispersionRelation === "kalinikos_slavin"
            ? { dispersion_relation: dispersionRelation }
            : {}),
          max_freq_err_ghz: validMaxFreq ? maxFreqErrGhz : 0,
          ...(typeof maxFwhmRelErr === "number" &&
          Number.isFinite(maxFwhmRelErr) &&
          maxFwhmRelErr >= 0
            ? { max_fwhm_rel_err: maxFwhmRelErr }
            : {}),
          ...(typeof maxDampingRelErr === "number" &&
          Number.isFinite(maxDampingRelErr) &&
          maxDampingRelErr >= 0
            ? { max_damping_rel_err: maxDampingRelErr }
            : {}),
          ...(isSweepApplicationScope(rawApplyOnSweep) ? { apply_on_sweep: rawApplyOnSweep } : {}),
          ...(description ? { description } : {}),
        });
      } else if (kind === "hysteresis.metrics") {
        const rawArtifact = rawAssertion.artifact ?? "hysteresis.json";
        const artifact = typeof rawArtifact === "string" ? rawArtifact.trim() : "";
        const baselineSource = rawAssertion.baseline_source;

        if (!artifact || !isSafeRelativePath(artifact)) {
          errors.push({
            field: `${prefix}.artifact`,
            code: "INVALID_HYSTERESIS_ARTIFACT",
            message: "hysteresis.metrics wymaga bezpiecznej ścieżki względnej artifact (np. 'hysteresis.json').",
          });
        }
        if (
          baselineSource !== undefined &&
          baselineSource !== null &&
          !isPhysicsBaselineSource(baselineSource)
        ) {
          errors.push({
            field: `${prefix}.baseline_source`,
            code: "INVALID_HYSTERESIS_BASELINE",
            message:
              "baseline_source w hysteresis.metrics musi mieć wartość 'oracle_mumax3', 'baseline_variant' lub 'analytical'.",
          });
        }

        const expectedKeys = [
          "hc_expected_t",
          "mr_expected",
          "ms_sat_expected",
          "loop_area_expected",
          "heb_expected_t",
        ] as const;
        const toleranceKeys = [
          "hc_atol_t",
          "mr_atol",
          "ms_sat_atol",
          "loop_area_rtol",
          "heb_atol_t",
          "max_branch_asymmetry",
        ] as const;

        const parsedExpected: Partial<Record<(typeof expectedKeys)[number], number>> = {};
        const parsedTol: Partial<Record<(typeof toleranceKeys)[number], number>> = {};
        let hasAnyHysteresisTol = false;

        for (const key of expectedKeys) {
          const val = rawAssertion[key];
          if (val === undefined || val === null) continue;
          if (typeof val === "number" && Number.isFinite(val)) {
            parsedExpected[key] = val;
          } else {
            errors.push({
              field: `${prefix}.${key}`,
              code: "INVALID_EXPECTED_VALUE",
              message: `hysteresis.metrics.${key} musi być skończoną liczbą.`,
            });
          }
        }
        for (const key of toleranceKeys) {
          const val = rawAssertion[key];
          if (val === undefined || val === null) continue;
          hasAnyHysteresisTol = true;
          if (typeof val === "number" && Number.isFinite(val) && val >= 0) {
            parsedTol[key] = val;
          } else {
            errors.push({
              field: `${prefix}.${key}`,
              code: "INVALID_TOLERANCE",
              message: `hysteresis.metrics.${key} musi być skończoną liczbą nieujemną.`,
            });
          }
        }
        if (!hasAnyHysteresisTol) {
          errors.push({
            field: prefix,
            code: "INVALID_TOLERANCE",
            message: "hysteresis.metrics wymaga co najmniej jednej nieujemnej tolerancji (np. hc_atol_t, mr_atol).",
          });
        }

        const rawApplyOnSweep = rawAssertion.apply_on_sweep;
        if (
          rawApplyOnSweep !== undefined &&
          rawApplyOnSweep !== null &&
          !isSweepApplicationScope(rawApplyOnSweep)
        ) {
          errors.push({
            field: `${prefix}.apply_on_sweep`,
            code: "INVALID_APPLY_ON_SWEEP",
            message: "apply_on_sweep musi mieć wartość 'all' albo 'finest_only'.",
          });
        }

        normalizedAssertions.push({
          assertion_id: assertionId,
          step_id: stepId,
          kind,
          artifact,
          ...(isPhysicsBaselineSource(baselineSource) ? { baseline_source: baselineSource } : {}),
          ...parsedExpected,
          ...parsedTol,
          ...(isSweepApplicationScope(rawApplyOnSweep) ? { apply_on_sweep: rawApplyOnSweep } : {}),
          ...(description ? { description } : {}),
        });
      } else if (kind === "stochastic.ensemble") {
        const rawArtifact = rawAssertion.artifact ?? "ensemble_summary.json";
        const artifact = typeof rawArtifact === "string" ? rawArtifact.trim() : "";
        const confidenceLevel = rawAssertion.confidence_level;
        const maxKsStat = rawAssertion.max_ks_stat;
        const meanExpected = rawAssertion.mean_expected;
        const meanAtol = rawAssertion.mean_atol;
        const varianceExpected = rawAssertion.variance_expected;
        const varianceRtol = rawAssertion.variance_rtol;
        const minSamples = rawAssertion.min_samples;

        if (!artifact || !isSafeRelativePath(artifact)) {
          errors.push({
            field: `${prefix}.artifact`,
            code: "INVALID_STOCHASTIC_ARTIFACT",
            message:
              "stochastic.ensemble wymaga bezpiecznej ścieżki względnej artifact (np. 'ensemble_summary.json').",
          });
        }
        const validConfidence =
          typeof confidenceLevel === "number" &&
          Number.isFinite(confidenceLevel) &&
          confidenceLevel > 0 &&
          confidenceLevel < 1;
        if (!validConfidence) {
          errors.push({
            field: `${prefix}.confidence_level`,
            code: "INVALID_CONFIDENCE_LEVEL",
            message: "stochastic.ensemble.confidence_level musi należeć do przedziału (0, 1).",
          });
        }

        let hasAnyStochasticTol = false;
        for (const [key, val] of [
          ["max_ks_stat", maxKsStat],
          ["mean_atol", meanAtol],
          ["variance_rtol", varianceRtol],
        ] as const) {
          if (val === undefined || val === null) continue;
          hasAnyStochasticTol = true;
          if (!(typeof val === "number" && Number.isFinite(val) && val >= 0)) {
            errors.push({
              field: `${prefix}.${key}`,
              code: "INVALID_TOLERANCE",
              message: `stochastic.ensemble.${key} musi być skończoną liczbą nieujemną.`,
            });
          }
        }
        if (!hasAnyStochasticTol) {
          errors.push({
            field: prefix,
            code: "INVALID_TOLERANCE",
            message:
              "stochastic.ensemble wymaga co najmniej jednego progu (max_ks_stat, mean_atol lub variance_rtol).",
          });
        }
        for (const [key, val] of [
          ["mean_expected", meanExpected],
          ["variance_expected", varianceExpected],
        ] as const) {
          if (val !== undefined && val !== null && !(typeof val === "number" && Number.isFinite(val))) {
            errors.push({
              field: `${prefix}.${key}`,
              code: "INVALID_EXPECTED_VALUE",
              message: `stochastic.ensemble.${key} musi być skończoną liczbą.`,
            });
          }
        }
        if (
          minSamples !== undefined &&
          minSamples !== null &&
          !(typeof minSamples === "number" && Number.isInteger(minSamples) && minSamples >= 1)
        ) {
          errors.push({
            field: `${prefix}.min_samples`,
            code: "INVALID_MIN_SAMPLES",
            message: "stochastic.ensemble.min_samples musi być dodatnią liczbą całkowitą.",
          });
        }

        normalizedAssertions.push({
          assertion_id: assertionId,
          step_id: stepId,
          kind,
          artifact,
          confidence_level: validConfidence ? confidenceLevel : 0.99,
          ...(typeof maxKsStat === "number" && Number.isFinite(maxKsStat) && maxKsStat >= 0
            ? { max_ks_stat: maxKsStat }
            : {}),
          ...(typeof meanExpected === "number" && Number.isFinite(meanExpected)
            ? { mean_expected: meanExpected }
            : {}),
          ...(typeof meanAtol === "number" && Number.isFinite(meanAtol) && meanAtol >= 0
            ? { mean_atol: meanAtol }
            : {}),
          ...(typeof varianceExpected === "number" && Number.isFinite(varianceExpected)
            ? { variance_expected: varianceExpected }
            : {}),
          ...(typeof varianceRtol === "number" && Number.isFinite(varianceRtol) && varianceRtol >= 0
            ? { variance_rtol: varianceRtol }
            : {}),
          ...(typeof minSamples === "number" && Number.isInteger(minSamples) && minSamples >= 1
            ? { min_samples: minSamples }
            : {}),
          ...(description ? { description } : {}),
        });
      } else if (kind === "perf.regression") {
        const msPerStepMaxRatio = rawAssertion.ms_per_step_max_ratio;
        const vramMaxRatio = rawAssertion.vram_max_ratio;
        const maxMsPerStep = rawAssertion.max_ms_per_step;
        const maxVramBytes = rawAssertion.max_vram_bytes;
        const requireSameGpuUuid = rawAssertion.require_same_gpu_uuid;

        let hasAnyPerfBound = false;
        for (const [key, val] of [
          ["ms_per_step_max_ratio", msPerStepMaxRatio],
          ["vram_max_ratio", vramMaxRatio],
          ["max_ms_per_step", maxMsPerStep],
          ["max_vram_bytes", maxVramBytes],
        ] as const) {
          if (val === undefined || val === null) continue;
          hasAnyPerfBound = true;
          if (!(typeof val === "number" && Number.isFinite(val) && val > 0)) {
            errors.push({
              field: `${prefix}.${key}`,
              code: "INVALID_TOLERANCE",
              message: `perf.regression.${key} musi być dodatnią liczbą skończoną.`,
            });
          }
        }
        if (!hasAnyPerfBound) {
          errors.push({
            field: prefix,
            code: "INVALID_TOLERANCE",
            message:
              "perf.regression wymaga co najmniej jednego limitu (np. ms_per_step_max_ratio lub vram_max_ratio).",
          });
        }
        if (requireSameGpuUuid !== undefined && typeof requireSameGpuUuid !== "boolean") {
          errors.push({
            field: `${prefix}.require_same_gpu_uuid`,
            code: "INVALID_PERF_GPU_POLICY",
            message: "perf.regression.require_same_gpu_uuid musi być wartością logiczną.",
          });
        }

        normalizedAssertions.push({
          assertion_id: assertionId,
          step_id: stepId,
          kind,
          ...(typeof msPerStepMaxRatio === "number" &&
          Number.isFinite(msPerStepMaxRatio) &&
          msPerStepMaxRatio > 0
            ? { ms_per_step_max_ratio: msPerStepMaxRatio }
            : {}),
          ...(typeof vramMaxRatio === "number" && Number.isFinite(vramMaxRatio) && vramMaxRatio > 0
            ? { vram_max_ratio: vramMaxRatio }
            : {}),
          ...(typeof maxMsPerStep === "number" && Number.isFinite(maxMsPerStep) && maxMsPerStep > 0
            ? { max_ms_per_step: maxMsPerStep }
            : {}),
          ...(typeof maxVramBytes === "number" && Number.isFinite(maxVramBytes) && maxVramBytes > 0
            ? { max_vram_bytes: maxVramBytes }
            : {}),
          ...(typeof requireSameGpuUuid === "boolean"
            ? { require_same_gpu_uuid: requireSameGpuUuid }
            : {}),
          ...(description ? { description } : {}),
        });
      } else {
        errors.push({
          field: `${prefix}.kind`,
          code: "INVALID_ASSERTION_KIND",
          message:
            "Dozwolone typy asercji: ui.visible, ui.text, ui.value, solver.completed, numeric.close, parity.close, series.close, field3d.close, convergence.order, spectrum.peaks, hysteresis.metrics, stochastic.ensemble, perf.regression.",
        });
      }
    });
  }

  // Limits are validated against the already normalized base values of each assertion.
  if (Array.isArray(input.assertions)) {
    input.assertions.forEach((raw: unknown, idx) => {
      if (!isPlainObject(raw) || raw.discretization_limits === undefined) return;
      const pos = normalizedAssertions.findIndex((a) => a.assertion_id === raw.assertion_id);
      if (pos < 0) return;
      const target = normalizedAssertions[pos]!;
      const limits = validateAssertionLimitOverrides(
        raw.discretization_limits, target, `assertions[${idx}].discretization_limits`, errors,
      );
      if (limits) {
        normalizedAssertions[pos] = { ...target, discretization_limits: limits } as ScenarioAssertion;
      }
    });
  }
  const defaultSweep = validateManifestSweep(input.default_sweep, errors);

  // Cross-mode assertion requirements from Section 4 of the TestLab v3.2 / v4 specification.
  if (mode && (normalizedAssertions.length > 0 || hasNonEmptyUiStages)) {
    const hasUiAssertion = normalizedAssertions.some(
      (a) => a.kind === "ui.visible" || a.kind === "ui.text" || a.kind === "ui.value",
    );
    const hasEffectiveUiCheck = hasUiAssertion || hasNonEmptyUiStages;
    const hasSolverBarrierInStages =
      hasNonEmptyUiStages &&
      uiStagesValidation!.ui_stages!.some((st) =>
        st.barriers.some((b) => b.kind === "simulation_run_completed"),
      );
    const hasSolverCompleted = normalizedAssertions.some((a) => a.kind === "solver.completed");
    const hasEffectiveSolverCheck = hasSolverCompleted || hasSolverBarrierInStages;
    const hasPhysicsAssertion = normalizedAssertions.some(
      (a) =>
        a.kind === "numeric.close" ||
        a.kind === "parity.close" ||
        a.kind === "series.close" ||
        a.kind === "field3d.close" ||
        a.kind === "convergence.order" ||
        a.kind === "spectrum.peaks" ||
        a.kind === "hysteresis.metrics" ||
        a.kind === "stochastic.ensemble" ||
        a.kind === "perf.regression",
    );

    if (mode === "ui" && uiScope === "interface_only") {
      if (!hasEffectiveUiCheck) {
        errors.push({
          field: "assertions",
          code: "UI_ASSERTION_REQUIRED",
          message: "Zakres 'interface_only' wymaga co najmniej jednej asercji UI (ui.visible, ui.text lub ui.value).",
        });
      }
      if (hasSolverCompleted || hasPhysicsAssertion || hasSolverBarrierInStages) {
        errors.push({
          field: "assertions",
          code: "SOLVER_ASSERTION_FORBIDDEN_FOR_INTERFACE_ONLY",
          message:
            "Zakres 'interface_only' nie może zawierać asercji solverowych; użyj 'interface_and_solver'.",
        });
      }
    } else if (mode === "ui" && uiScope === "interface_and_solver") {
      if (!hasEffectiveUiCheck || !hasEffectiveSolverCheck) {
        errors.push({
          field: "assertions",
          code: "UI_AND_SOLVER_ASSERTIONS_REQUIRED",
          message:
            "Zakres 'interface_and_solver' wymaga zarówno asercji UI, jak i asercji 'solver.completed'.",
        });
      }
    } else if (mode === "solver_headless") {
      if (hasUiAssertion) {
        errors.push({
          field: "assertions",
          code: "UI_ASSERTION_FORBIDDEN_FOR_SOLVER_HEADLESS",
          message: "Tryb 'solver_headless' działa bez przeglądarki i nie dopuszcza asercji UI.",
        });
      }
      const isSourceSuiteAdapter =
        input.execution_adapter === "repo_command" || input.execution_adapter === "external_ci";
      if (isSourceSuiteAdapter ? !hasSolverCompleted && !hasPhysicsAssertion : !hasPhysicsAssertion) {
        errors.push({
          field: "assertions",
          code: "SOLVER_AND_NUMERIC_ASSERTIONS_REQUIRED",
          message: isSourceSuiteAdapter
            ? "Scenariusz repo_command / external_ci wymaga co najmniej asercji 'solver.completed'."
            : "Scenariusz 'solver_headless' wymaga co najmniej jednej asercji fizycznej / liczbowej.",
        });
      }
    }
  }

  if (errors.length > 0 || !mode) {
    return { ok: false, errors };
  }

  const manifest: ScenarioManifestV1 = {
    schema_version: "testlab/v1",
    scenario_id: scenarioId,
    title,
    goal,
    mode,
    ...(mode === "ui" && uiScope ? { ui_scope: uiScope } : {}),
    entrypoint,
    target,
    profile,
    timeout_s,
    ...(uiStagesValidation?.webgl_profile !== undefined
      ? { webgl_profile: uiStagesValidation.webgl_profile }
      : {}),
    ...(uiStagesValidation?.ui_seed !== undefined
      ? { ui_seed: uiStagesValidation.ui_seed }
      : {}),
    ...(uiStagesValidation?.ui_guardian_policy !== undefined
      ? { ui_guardian_policy: uiStagesValidation.ui_guardian_policy }
      : {}),
    ...(uiStagesValidation?.functional_verdict !== undefined
      ? { functional_verdict: uiStagesValidation.functional_verdict }
      : {}),
    ...(uiStagesValidation?.visual_hygiene !== undefined
      ? { visual_hygiene: uiStagesValidation.visual_hygiene }
      : {}),
    inputs: normalizedInputs,
    ...(defaultSweep ? { default_sweep: defaultSweep } : {}),
    steps: normalizedSteps,
    assertions: normalizedAssertions,
    ...(uiStagesValidation?.ui_stages !== undefined
      ? { ui_stages: uiStagesValidation.ui_stages }
      : {}),
  };

  const manifest_yaml = canonicalizeScenarioYaml(manifest);
  const layout = resolveTestRepositoryLayout(scenarioId, mode);

  return {
    ok: true,
    errors: [],
    manifest,
    manifest_yaml,
    layout,
  };
}

export const validateScenarioDraft = validateScenarioDraftInput;

function rawRecordToDraftInput(parsedRaw: Record<string, unknown>): ScenarioDraftInput {
  const rawScenarioId =
    typeof parsedRaw.scenario_id === "string" && parsedRaw.scenario_id.trim().length > 0
      ? parsedRaw.scenario_id
      : typeof parsedRaw.id === "string"
        ? parsedRaw.id
        : "";
  const rawTitle =
    typeof parsedRaw.title === "string" && parsedRaw.title.trim().length > 0
      ? parsedRaw.title
      : typeof parsedRaw.name === "string"
        ? parsedRaw.name
        : "";

  return {
    ...(parsedRaw.schema_version !== undefined
      ? { schema_version: parsedRaw.schema_version as ScenarioSchemaVersion }
      : {}),
    scenario_id: rawScenarioId,
    title: rawTitle,
    ...(parsedRaw.goal !== undefined ? { goal: String(parsedRaw.goal) } : {}),
    mode: parsedRaw.mode,
    ui_scope: parsedRaw.ui_scope,
    entrypoint: parsedRaw.entrypoint,
    target: typeof parsedRaw.target === "string" ? parsedRaw.target : undefined,
    profile: typeof parsedRaw.profile === "string" ? parsedRaw.profile : undefined,
    timeout_s: typeof parsedRaw.timeout_s === "number" ? parsedRaw.timeout_s : undefined,
    ...(parsedRaw.webgl_profile !== undefined
      ? { webgl_profile: parsedRaw.webgl_profile as WebGlProfile }
      : {}),
    ...(parsedRaw.ui_seed !== undefined ? { ui_seed: parsedRaw.ui_seed as UiSeedSpec } : {}),
    ...(parsedRaw.ui_stages !== undefined
      ? { ui_stages: parsedRaw.ui_stages as readonly UiStageSpec[] }
      : {}),
    ...(parsedRaw.ui_guardian_policy !== undefined
      ? { ui_guardian_policy: parsedRaw.ui_guardian_policy as UiGuardianPolicy }
      : {}),
    ...(parsedRaw.functional_verdict !== undefined
      ? { functional_verdict: parsedRaw.functional_verdict as FunctionalVerdict }
      : {}),
    ...(parsedRaw.visual_hygiene !== undefined
      ? { visual_hygiene: parsedRaw.visual_hygiene as VisualHygieneVerdict }
      : {}),
    ...(parsedRaw.execution_adapter !== undefined
      ? { execution_adapter: parsedRaw.execution_adapter as ExecutionAdapter }
      : {}),
    ...(parsedRaw.inputs !== undefined
      ? { inputs: parsedRaw.inputs as ScenarioDraftInput["inputs"] }
      : {}),
    ...(parsedRaw.default_sweep !== undefined
      ? { default_sweep: parsedRaw.default_sweep as ScenarioDraftInput["default_sweep"] }
      : {}),
    ...(parsedRaw.steps !== undefined
      ? { steps: parsedRaw.steps as ScenarioDraftInput["steps"] }
      : {}),
    assertions: (parsedRaw.assertions as ScenarioDraftInput["assertions"]) ?? [],
  };
}

export function validateScenarioManifest(
  manifestInput: string | Partial<ScenarioManifestV1> | ScenarioDraftInput | Record<string, unknown>,
): DraftValidationResult {
  if (typeof manifestInput === "string") {
    return validateScenarioManifestYaml(manifestInput);
  }
  if (!isPlainObject(manifestInput)) {
    return {
      ok: false,
      errors: [
        {
          field: "scenario.yaml",
          code: "INVALID_MANIFEST_ROOT",
          message: "Manifest scenariusza musi być obiektem mapującym pola scenariusza.",
        },
      ],
    };
  }
  return validateScenarioDraftInput(rawRecordToDraftInput(manifestInput));
}

export function validateScenarioManifestYaml(yamlText: string): DraftValidationResult {
  let parsedRaw: unknown;
  try {
    parsedRaw = YAML.parse(yamlText);
  } catch (err) {
    return {
      ok: false,
      errors: [
        {
          field: "scenario.yaml",
          code: "INVALID_YAML",
          message: `Błąd parsowania YAML: ${err instanceof Error ? err.message : String(err)}`,
        },
      ],
    };
  }

  if (!isPlainObject(parsedRaw)) {
    return {
      ok: false,
      errors: [
        {
          field: "scenario.yaml",
          code: "INVALID_MANIFEST_ROOT",
          message: "Manifest YAML musi być obiektem mapującym pola scenariusza.",
        },
      ],
    };
  }

  if (!isScenarioSchemaVersion(parsedRaw.schema_version)) {
    return {
      ok: false,
      errors: [
        {
          field: "schema_version",
          code: "UNSUPPORTED_SCHEMA_VERSION",
          message: "Manifest musi deklarować schema_version: 'testlab/v1' albo 'testlab/scenario-v1'.",
        },
      ],
    };
  }

  return validateScenarioDraftInput(rawRecordToDraftInput(parsedRaw));
}

export function parseScenarioManifestYaml(yamlText: string): ScenarioManifestV1 {
  const result = validateScenarioManifestYaml(yamlText);
  if (!result.ok || !result.manifest) {
    const details = result.errors
      .map((err) => `${err.field} [${err.code}]: ${err.message}`)
      .join("; ");
    throw new Error(`Invalid scenario manifest YAML: ${details}`);
  }
  return result.manifest;
}

export function hasEnergyRatioAssertion(assertions: readonly ScenarioAssertion[]): boolean {
  return assertions.some((assertion) =>
    (assertion.kind === "numeric.close" || assertion.kind === "parity.close") &&
    assertion.actual.artifact === "observables.json" && assertion.actual.field === "energy_ratio_R",
  );
}

export function hasOracleParityAssertions(assertions: readonly ScenarioAssertion[]): boolean {
  return assertions.some(
    (assertion) =>
      (assertion.kind === "parity.close" && assertion.baseline.source === "oracle_mumax3") ||
      ((assertion.kind === "series.close" ||
        assertion.kind === "field3d.close" ||
        assertion.kind === "spectrum.peaks" ||
        assertion.kind === "hysteresis.metrics") &&
        assertion.baseline_source === "oracle_mumax3"),
  );
}
