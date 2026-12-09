import type {
  MtjAuthoringCapability,
  MtjAuthoringCapabilityMap,
} from "@/kernel/api/apiTypes";

export type MtjCapabilityKey = Exclude<
  keyof MtjAuthoringCapabilityMap,
  "contract_version" | "validation_state"
>;

export interface EvaluatedMtjCapability {
  readonly authoring_allowed: boolean;
  readonly reason: string;
  readonly status: "semantic_only" | "unsupported" | "checking";
  readonly validation_state: "unvalidated";
}

function normalizeValidationState(
  _raw: string | null | undefined,
): "unvalidated" {
  // Authoring capability maps never promote runtime qualification to validated.
  return "unvalidated";
}

export function getMtjAuthoringCapability(
  key: MtjCapabilityKey,
  capabilities: MtjAuthoringCapabilityMap | null | undefined,
  hasLiveSessionStatus = true,
): EvaluatedMtjCapability {
  if (!capabilities) {
    if (!hasLiveSessionStatus) {
      return {
        authoring_allowed: true,
        status: "semantic_only",
        reason: "Semantic MTJ authoring enabled (unvalidated runtime status).",
        validation_state: "unvalidated",
      };
    }
    return {
      authoring_allowed: false,
      status: "checking",
      reason: "MTJ authoring capability status is loading or not yet confirmed.",
      validation_state: "unvalidated",
    };
  }

  const cap: MtjAuthoringCapability | undefined = capabilities[key];
  const validation_state = normalizeValidationState(capabilities.validation_state);
  if (!cap) {
    return {
      authoring_allowed: false,
      status: "unsupported",
      reason: `${key}: MTJ authoring capability is absent.`,
      validation_state,
    };
  }

  const normalizedStatus =
    cap.authoring_allowed && cap.status === "semantic_only"
      ? "semantic_only"
      : "unsupported";

  return {
    authoring_allowed: Boolean(cap.authoring_allowed) && normalizedStatus === "semantic_only",
    reason: cap.reason || `${key}: semantic_only (unvalidated runtime).`,
    status: normalizedStatus,
    validation_state,
  };
}
