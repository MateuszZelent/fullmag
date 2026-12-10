import { ControlRoomApiError } from "@/kernel/api/ControlRoomApi";
import type {
  ProjectFromScriptLimitConsent,
  ProjectFromScriptLimitGateResource,
  WorkspaceLimitChange,
  WorkspaceLimitsPatch,
  WorkspaceLimitsResource,
} from "@/kernel/api/apiTypes";

export type ScriptImportLimitDecision = "continue_once" | "raise_and_continue" | "cancel";

export type ScriptImportLimitConfirmation = (
  challenge: ProjectFromScriptLimitGateResource,
  scopeLabel: string,
) => Promise<ScriptImportLimitDecision>;

export function importLimitRaiseChanges(
  challenge: ProjectFromScriptLimitGateResource,
): WorkspaceLimitChange[] | null {
  if (
    !challenge.code.endsWith("_limit_confirmation_required") ||
    !challenge.approval_id ||
    challenge.warnings.length === 0
  ) {
    return null;
  }
  const requiredByLimit = new Map<
    "script_import_bytes" | "stl_import_bytes",
    { value: number; enforcementMode: "warn_and_ask" | "hard_block" }
  >();
  for (const { limit_id: id, enforcement_mode: mode, setting_value: recommendation } of challenge.warnings) {
    if (mode === "allow_with_warning") continue;
    if (recommendation === null || (id !== "script_import_bytes" && id !== "stl_import_bytes")) {
      return null;
    }
    const current = requiredByLimit.get(id);
    if (current && current.enforcementMode !== mode) return null;
    requiredByLimit.set(id, {
      value: Math.max(current?.value ?? 0, recommendation),
      enforcementMode: mode,
    });
  }
  if (requiredByLimit.size === 0) return null;
  return [...requiredByLimit]
    .sort(([left], [right]) => left.localeCompare(right))
    .map(([id, recommendation]) => ({
      kind: "set",
      id,
      value: recommendation.value,
      enforcement_mode: recommendation.enforcementMode,
    }));
}

export function parseScriptImportLimitGate(error: unknown): ProjectFromScriptLimitGateResource | null {
  if (
    !(error instanceof ControlRoomApiError) ||
    error.status !== 409 ||
    error.details === null
  ) {
    return null;
  }
  const details = error.details;
  const code = details.code;
  const approvalId = details.approval_id;
  const warnings = details.warnings;
  if (
    typeof code !== "string" ||
    !/(?:_limit_confirmation_required|_limit_hard_block)$/.test(code) ||
    typeof details.message !== "string" ||
    typeof details.policy_revision !== "number" ||
    !Number.isSafeInteger(details.policy_revision) ||
    (approvalId !== null && typeof approvalId !== "string") ||
    typeof details.content_sha256 !== "string" ||
    !/^[0-9a-f]{64}$/.test(details.content_sha256) ||
    !Array.isArray(warnings) ||
    !warnings.every(isScriptImportLimitWarning)
  ) {
    return null;
  }
  return details as unknown as ProjectFromScriptLimitGateResource;
}

function isScriptImportLimitWarning(value: unknown): boolean {
  if (value === null || typeof value !== "object" || Array.isArray(value)) return false;
  const warning = value as Record<string, unknown>;
  return (
    typeof warning.limit_id === "string" &&
    (warning.limit_id === "script_import_bytes" || warning.limit_id === "stl_import_bytes") &&
    typeof warning.label === "string" &&
    warning.unit === "bytes" &&
    (warning.enforcement_mode === "warn_and_ask" ||
      warning.enforcement_mode === "hard_block" ||
      warning.enforcement_mode === "allow_with_warning") &&
    typeof warning.required_value === "number" && Number.isSafeInteger(warning.required_value) &&
    typeof warning.threshold_value === "number" && Number.isSafeInteger(warning.threshold_value) &&
    (warning.available_value === null ||
      (typeof warning.available_value === "number" && Number.isSafeInteger(warning.available_value))) &&
    (warning.setting_value === null ||
      (typeof warning.setting_value === "number" && Number.isSafeInteger(warning.setting_value)))
  );
}

export interface ImportLimitSubmissionOptions<Request, Response> {
  readonly request: Request;
  readonly submit: (request: Request) => Promise<Response>;
  readonly withConsent: (request: Request, consent: ProjectFromScriptLimitConsent) => Request;
  readonly updateLimits?: (patch: WorkspaceLimitsPatch) => Promise<WorkspaceLimitsResource>;
  readonly confirm?: ScriptImportLimitConfirmation;
  readonly scopeLabel: string;
  readonly assertCurrent?: () => void;
}

/** Retry one import or preview only after the user acts on a typed exact-input gate. */
export async function submitWithImportLimitConsent<Request, Response>({
  request,
  submit,
  withConsent,
  updateLimits,
  confirm,
  scopeLabel,
  assertCurrent = () => undefined,
}: ImportLimitSubmissionOptions<Request, Response>): Promise<Response> {
  let submittedRequest = request;
  for (let challengeCount = 0; ; challengeCount += 1) {
    try {
      return await submit(submittedRequest);
    } catch (error) {
      const challenge = parseScriptImportLimitGate(error);
      if (!challenge || !confirm) throw error;
      assertCurrent();
      if (challengeCount >= 2) {
        throw new Error(`The ${scopeLabel} limits kept changing. Review Limits & Budgets and start again.`);
      }
      const decision = await confirm(challenge, scopeLabel);
      assertCurrent();
      if (decision === "cancel") {
        throw new Error(`${scopeLabel} cancelled. The request was not completed.`);
      }
      if (!challenge.code.endsWith("_limit_confirmation_required") || !challenge.approval_id) {
        throw new Error(`A hard workspace limit blocks ${scopeLabel}; change the exact budget or cancel.`);
      }
      if (decision === "continue_once") {
        if (challenge.warnings.some((warning) => warning.enforcement_mode === "hard_block")) {
          throw new Error(`A hard workspace limit cannot be bypassed for ${scopeLabel}. Raise the exact budget or cancel.`);
        }
        submittedRequest = withConsent(request, {
          approval_id: challenge.approval_id,
          expected_policy_revision: challenge.policy_revision,
          action: "continue_once",
        });
        continue;
      }
      const changes = importLimitRaiseChanges(challenge);
      if (!changes || !updateLimits) {
        throw new Error("These limits cannot be raised automatically. Edit the budget in Settings, then start again.");
      }
      let updated: WorkspaceLimitsResource;
      try {
        updated = await updateLimits({
          expected_revision: challenge.policy_revision,
          changes,
        });
      } catch (updateError) {
        if (updateError instanceof ControlRoomApiError && updateError.status === 409) {
          throw new Error("Workspace limits changed while confirming. The request was not retried; review Limits & Budgets and start again.");
        }
        throw updateError;
      }
      assertCurrent();
      if (!Number.isSafeInteger(updated.revision)) {
        throw new Error("The updated workspace limit revision is unavailable. The request was not retried.");
      }
      submittedRequest = withConsent(request, {
        approval_id: challenge.approval_id,
        expected_policy_revision: updated.revision,
        action: "raise_and_continue",
      });
    }
  }
}
