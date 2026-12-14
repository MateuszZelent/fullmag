export const VALID_WEBGL_PROFILES = ["swiftshader", "nvidia_egl"] as const;
export type WebGlProfile = (typeof VALID_WEBGL_PROFILES)[number];

export const VALID_VISUAL_HYGIENE_STATUSES = [
  "clean",
  "warning",
  "failed",
  "not_applicable",
] as const;
export type VisualHygieneStatus = (typeof VALID_VISUAL_HYGIENE_STATUSES)[number];
export type VisualHygieneVerdict = VisualHygieneStatus;

export const VALID_FUNCTIONAL_VERDICTS = ["passed", "failed", "incomplete"] as const;
export type FunctionalVerdict = (typeof VALID_FUNCTIONAL_VERDICTS)[number];

export const VALID_FMS_RESTORE_MODES = ["replace_project", "resume"] as const;
export type FmsRestoreMode = (typeof VALID_FMS_RESTORE_MODES)[number];

export type UiSeedSpec =
  | {
      readonly kind: "empty_workspace";
      readonly workspace_state_path?: string;
    }
  | {
      readonly kind: "python_script";
      readonly script_path: string;
      readonly workspace_state_path?: string;
    }
  | {
      readonly kind: "fms_archive";
      readonly archive_path: string;
      readonly restore_mode?: FmsRestoreMode;
      readonly workspace_state_path?: string;
    };

export const VALID_SEMANTIC_TARGET_STRATEGIES = [
  "action_id",
  "command_id",
  "scene_node",
  "scoped_testid",
  "aria_role",
  "form_label",
  "css_fallback",
] as const;
export type SemanticTargetStrategy = (typeof VALID_SEMANTIC_TARGET_STRATEGIES)[number];

export type SemanticTargetLocator =
  | {
      readonly strategy: "action_id";
      readonly action_id: string;
      readonly scope?: string;
    }
  | {
      readonly strategy: "command_id";
      readonly command_id: string;
      readonly scope?: string;
    }
  | {
      readonly strategy: "scene_node";
      readonly label?: string;
      readonly node_id?: string;
      readonly node_kind?: string;
      readonly path?: readonly string[];
      readonly scope?: string;
    }
  | {
      readonly strategy: "scoped_testid";
      readonly testid: string;
      readonly scope?: string;
      readonly slot?: string;
    }
  | {
      readonly strategy: "aria_role";
      readonly role: string;
      readonly name?: string;
      readonly exact?: boolean;
      readonly scope?: string;
    }
  | {
      readonly strategy: "form_label";
      readonly label: string;
      readonly scope?: string;
      readonly exact?: boolean;
    }
  | {
      readonly strategy: "css_fallback";
      readonly selector: string;
      readonly scope?: string;
      readonly warning_reason?: string;
    };

export interface Viewport3DCameraSnapshot {
  readonly position: readonly [number, number, number];
  readonly target: readonly [number, number, number];
  readonly up: readonly [number, number, number];
  readonly zoom?: number;
  readonly projection?: "perspective" | "orthographic" | (string & {});
}

export type UiKeyModifier = "Alt" | "Control" | "ControlOrMeta" | "Meta" | "Shift";

export const VALID_UI_ACTION_KINDS = [
  "click",
  "double_click",
  "hover",
  "press_key",
  "fill_text",
  "numeric_commit",
  "numeric_draft_typing",
  "inspector_apply",
  "codemirror_set",
  "codemirror_set_doc",
  "codemirror_replace_range",
  "select_option",
  "toggle_switch",
  "file_upload",
  "viewport3d_pick",
  "viewport3d_orbit",
  "noop_seal",
] as const;
export type UiActionKind = (typeof VALID_UI_ACTION_KINDS)[number];

export type UiActionSpec =
  | {
      readonly kind: "click";
      readonly target: SemanticTargetLocator;
      readonly button?: "left" | "right" | "middle";
      readonly modifiers?: readonly UiKeyModifier[];
      readonly position?: { readonly x: number; readonly y: number };
    }
  | {
      readonly kind: "double_click";
      readonly target: SemanticTargetLocator;
      readonly modifiers?: readonly UiKeyModifier[];
    }
  | {
      readonly kind: "hover";
      readonly target: SemanticTargetLocator;
    }
  | {
      readonly kind: "press_key";
      readonly key: string;
      readonly target?: SemanticTargetLocator;
      readonly modifiers?: readonly UiKeyModifier[];
    }
  | {
      readonly kind: "fill_text";
      readonly target: SemanticTargetLocator;
      readonly value: string;
      readonly submit_key?: string;
    }
  | {
      readonly kind: "numeric_commit";
      readonly target: SemanticTargetLocator;
      readonly value: string;
      readonly commit_via?: "Enter" | "blur";
    }
  | {
      readonly kind: "numeric_draft_typing";
      readonly target: SemanticTargetLocator;
      readonly partial: string;
    }
  | {
      readonly kind: "inspector_apply";
      readonly target: SemanticTargetLocator;
      readonly via?: "click" | "Ctrl+Enter";
      readonly assert_dom_root_preserved?: boolean;
    }
  | {
      readonly kind: "codemirror_set";
      readonly slot?: string;
      readonly target?: SemanticTargetLocator;
      readonly text: string;
    }
  | {
      readonly kind: "codemirror_set_doc";
      readonly slot?: string;
      readonly target?: SemanticTargetLocator;
      readonly text: string;
    }
  | {
      readonly kind: "codemirror_replace_range";
      readonly slot?: string;
      readonly target?: SemanticTargetLocator;
      readonly from: number;
      readonly to: number;
      readonly insert: string;
    }
  | {
      readonly kind: "select_option";
      readonly target: SemanticTargetLocator;
      readonly option_label?: string;
      readonly option_value?: string;
    }
  | {
      readonly kind: "toggle_switch";
      readonly target: SemanticTargetLocator;
      readonly expected_checked?: boolean;
    }
  | {
      readonly kind: "file_upload";
      readonly target: SemanticTargetLocator;
      readonly fixture_path: string;
    }
  | {
      readonly kind: "viewport3d_pick";
      readonly target?: SemanticTargetLocator;
      readonly uv: readonly [number, number];
      readonly camera_pose?: Viewport3DCameraSnapshot;
      readonly expected_selected_names?: readonly string[];
    }
  | {
      readonly kind: "viewport3d_orbit";
      readonly target?: SemanticTargetLocator;
      readonly camera_pose: Viewport3DCameraSnapshot;
      readonly delta_px?: readonly [number, number];
    }
  | {
      readonly kind: "noop_seal";
      readonly reason?: string;
    };

export const VALID_STAGE_BARRIER_KINDS = [
  "scene_revision_advance",
  "mesh_build_completed",
  "simulation_run_completed",
  "field_revision_rendered",
  "workspace_state_settled",
  "project_lifecycle_state",
] as const;
export type StageBarrierKind = (typeof VALID_STAGE_BARRIER_KINDS)[number];

export type StageBarrierSpec =
  | {
      readonly kind: "scene_revision_advance";
      readonly min_delta?: number;
      readonly timeout_ms?: number;
    }
  | {
      readonly kind: "mesh_build_completed";
      readonly timeout_ms?: number;
    }
  | {
      readonly kind: "simulation_run_completed";
      readonly command_kind?: string;
      readonly timeout_ms?: number;
    }
  | {
      readonly kind: "field_revision_rendered";
      readonly min_frames?: number;
      readonly timeout_ms?: number;
    }
  | {
      readonly kind: "workspace_state_settled";
      readonly resource?: "selection" | "layout" | "ribbon" | "visualization";
      readonly timeout_ms?: number;
    }
  | {
      readonly kind: "project_lifecycle_state";
      readonly expected_state?: string;
      readonly expect_no_session?: boolean;
      readonly timeout_ms?: number;
    };

export const VALID_UI_STAGE_ASSERTION_KINDS = [
  "dom_text_contains",
  "dom_visible",
  "dom_value_equals",
  "dom_attribute_equals",
  "viewport_3d_healthy",
  "echarts_non_empty",
  "inspector_clean",
] as const;
export type UiStageAssertionKind = (typeof VALID_UI_STAGE_ASSERTION_KINDS)[number];

export type UiStageAssertionSpec =
  | {
      readonly kind: "dom_text_contains";
      readonly target: SemanticTargetLocator;
      readonly text?: string;
      readonly absent?: boolean;
    }
  | {
      readonly kind: "dom_visible";
      readonly target: SemanticTargetLocator;
      readonly expected?: boolean;
    }
  | {
      readonly kind: "dom_value_equals";
      readonly target: SemanticTargetLocator;
      readonly expected: string | number;
    }
  | {
      readonly kind: "dom_attribute_equals";
      readonly target: SemanticTargetLocator;
      readonly attribute: string;
      readonly expected: string | null;
    }
  | {
      readonly kind: "viewport_3d_healthy";
      readonly min_pixel_entropy_bits?: number;
    }
  | {
      readonly kind: "echarts_non_empty";
      readonly target: SemanticTargetLocator;
    }
  | {
      readonly kind: "inspector_clean";
      readonly scope?: string;
    };

export const VALID_GUARDIAN_CHECKPOINTS = ["none", "quick", "full_matrix"] as const;
export type GuardianCheckpointKind = (typeof VALID_GUARDIAN_CHECKPOINTS)[number];

export interface UiStageSpec {
  readonly stage_id: string;
  readonly title: string;
  readonly setup_actions: readonly UiActionSpec[];
  readonly seal_action: UiActionSpec;
  readonly barriers: readonly StageBarrierSpec[];
  readonly assertions: readonly UiStageAssertionSpec[];
  readonly guardian_checkpoint: GuardianCheckpointKind;
  readonly notes?: string;
}

export const VALID_GUARDIAN_THEMES = ["dark", "light"] as const;
export type GuardianTheme = (typeof VALID_GUARDIAN_THEMES)[number];

export interface GuardianExpectedHttpError {
  readonly method?: string;
  readonly path_pattern: string;
  readonly status: number;
  readonly max_count?: number;
}

export interface UiGuardianPolicy {
  readonly quick_on_every_stage?: boolean;
  readonly full_matrix_stages?: readonly string[];
  readonly viewports?: readonly string[];
  readonly themes?: readonly GuardianTheme[];
  readonly check_reduced_transparency?: boolean;
  readonly fail_on_warning?: boolean;
  readonly expected_console_errors?: readonly string[];
  readonly expected_http_errors?: readonly (string | GuardianExpectedHttpError)[];
}

export const VALID_GUARDIAN_ENGINE_IDS = [
  "contrast_glass",
  "text_collision",
  "layout_occlusion",
  "viewport_health",
  "runtime_hygiene",
] as const;
export type GuardianEngineId = (typeof VALID_GUARDIAN_ENGINE_IDS)[number];

export type GuardianFindingSeverity = "warning" | "failed";

export interface GuardianBoundingBox {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
}

export interface GuardianFinding {
  readonly engine: GuardianEngineId;
  readonly code: string;
  readonly severity: GuardianFindingSeverity;
  readonly viewport: string;
  readonly theme: GuardianTheme;
  readonly reduced_transparency?: boolean;
  readonly stage_id: string;
  readonly selector?: string | null;
  readonly bounding_box?: GuardianBoundingBox | null;
  readonly measured_value?: number | string | null;
  readonly threshold_value?: number | string | null;
  readonly message: string;
  readonly screenshot_annotation_id?: string | null;
}

export interface GuardianStageMatrixEntry {
  readonly stage_id: string;
  readonly viewport: string;
  readonly theme: GuardianTheme;
  readonly reduced_transparency?: boolean;
  readonly status: VisualHygieneStatus;
  readonly findings_count: number;
  readonly failed_count: number;
  readonly warning_count: number;
  readonly duration_ms?: number;
  readonly annotated_screenshot_path?: string | null;
}

export interface GuardianReport {
  readonly schema_version?: "fullmagvalid/guardian-report-v1";
  readonly stage_id?: string;
  readonly mode?: "quick" | "full_matrix";
  readonly status: VisualHygieneStatus;
  readonly visual_hygiene?: VisualHygieneVerdict;
  readonly failed_count: number;
  readonly warning_count: number;
  readonly findings: readonly GuardianFinding[];
  readonly matrix: readonly GuardianStageMatrixEntry[];
  readonly annotated_screenshots?: readonly string[];
  readonly generated_at?: string;
}
