import type {
  GuardianCheckpointKind,
  GuardianReport,
  SemanticTargetLocator,
  StageBarrierSpec,
  UiActionSpec,
  UiSeedSpec,
  UiStageSpec,
  Viewport3DCameraSnapshot,
} from "@testlab/contracts";

export const RECORDER_WIRE_PROTOCOL_VERSION = "fullmagvalid/recorder-wire-v1" as const;

export type SealModifier = "ctrl" | "alt";

export type BackgroundTrackingMode = "track" | "ignore_explore";

export type RecorderLifecycleStatus =
  | "dirty_prep"
  | "recording"
  | "saving"
  | "closed"
  | "failed";

export type SealActionKindHint =
  | "click"
  | "inspector_apply"
  | "viewport3d_pick"
  | "toggle_switch";

export interface InjectedRecorderAgentConfig {
  readonly sealModifier: SealModifier;
  readonly backgroundTracking: BackgroundTrackingMode;
}

export interface CapturedViewportPickSnapshot {
  readonly uv: readonly [number, number];
  readonly camera_pose?: Viewport3DCameraSnapshot;
}

export interface CapturedSealPointerDownPayload {
  readonly clientX: number;
  readonly clientY: number;
  readonly sealModifier: SealModifier;
  readonly inspectorDirtyDraftActions: readonly UiActionSpec[];
  readonly target: SemanticTargetLocator;
  readonly sealActionKindHint?: SealActionKindHint;
  readonly viewportPick?: CapturedViewportPickSnapshot;
  readonly expectedChecked?: boolean;
  readonly suggestedTitle?: string;
  readonly localStorageSnapshot?: Readonly<Record<string, string>>;
  readonly cameraSnapshot?: Viewport3DCameraSnapshot | null;
  readonly timestampIso?: string;
}

export interface ObservedRecorderHttpActivity {
  readonly method: string;
  readonly url: string;
  readonly status?: number;
  readonly requestBody?: unknown;
  readonly responseBody?: unknown;
  readonly responseHeaders?: Readonly<Record<string, string>>;
}

export interface ModelDriftAlertSnapshot {
  readonly baselineSceneRevision: number;
  readonly observedSceneRevision: number;
  readonly hasActiveCheckpoint: boolean;
  readonly detectedAtIso: string;
}

export interface RecorderWorkspaceStateBundle {
  readonly layout?: unknown;
  readonly ribbon?: unknown;
  readonly selection?: unknown;
  readonly visualization?: unknown;
  readonly camera?: Viewport3DCameraSnapshot | null;
  readonly localStorage?: Readonly<Record<string, string>>;
}

export interface RecorderSessionSnapshot {
  readonly protocolVersion: typeof RECORDER_WIRE_PROTOCOL_VERSION;
  readonly status: RecorderLifecycleStatus;
  readonly sealModifier: SealModifier;
  readonly backgroundTracking: BackgroundTrackingMode;
  readonly autoSeedCaptured: boolean;
  readonly uiSeed: UiSeedSpec | null;
  readonly stages: readonly UiStageSpec[];
  readonly pendingSetupActions: readonly UiActionSpec[];
  readonly unresolvedExplorationDrift: boolean;
  readonly driftAlert: ModelDriftAlertSnapshot | null;
  readonly latestGuardianReports: Readonly<Record<string, GuardianReport>>;
  readonly generatedFixturePaths: readonly string[];
}

export type RecorderWireEvent =
  | {
      readonly type: "captured_seal_pointerdown";
      readonly payload: CapturedSealPointerDownPayload;
    }
  | {
      readonly type: "background_setup_action";
      readonly action: UiActionSpec;
    }
  | {
      readonly type: "toggle_seal_modifier_shortcut";
      readonly nextSealModifier: SealModifier;
    }
  | {
      readonly type: "observed_scene_revision";
      readonly revision: number;
    }
  | {
      readonly type: "observed_http_activity";
      readonly activity: ObservedRecorderHttpActivity;
    }
  | {
      readonly type: "session_snapshot";
      readonly snapshot: RecorderSessionSnapshot;
    }
  | {
      readonly type: "stage_sealed";
      readonly stage: UiStageSpec;
      readonly snapshot: RecorderSessionSnapshot;
    }
  | {
      readonly type: "drift_detected";
      readonly alert: ModelDriftAlertSnapshot;
      readonly snapshot: RecorderSessionSnapshot;
    }
  | {
      readonly type: "recorder_error";
      readonly code: string;
      readonly message: string;
    };

export type RecorderWireCommand =
  | {
      readonly type: "set_seal_modifier";
      readonly sealModifier: SealModifier;
    }
  | {
      readonly type: "set_background_tracking";
      readonly mode: BackgroundTrackingMode;
    }
  | {
      readonly type: "seal_pending_stage_now";
      readonly title?: string;
      readonly barriers?: readonly StageBarrierSpec[];
      readonly guardianCheckpoint?: GuardianCheckpointKind;
    }
  | {
      readonly type: "rename_stage";
      readonly stageId: string;
      readonly title: string;
    }
  | {
      readonly type: "delete_stage";
      readonly stageId: string;
    }
  | {
      readonly type: "reorder_stages";
      readonly orderedStageIds: readonly string[];
    }
  | {
      readonly type: "clear_pending_setup_actions";
    }
  | {
      readonly type: "adopt_exploration_drift";
    }
  | {
      readonly type: "revert_exploration_drift";
    }
  | {
      readonly type: "request_snapshot";
    };
