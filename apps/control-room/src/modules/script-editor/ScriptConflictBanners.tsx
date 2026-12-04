"use client";

import {
  AlertTriangle,
  Copy,
  FileWarning,
  GitCompareArrows,
  HardDrive,
  Lock,
  Play,
  RefreshCw,
  Save,
  ShieldAlert,
  ShieldCheck,
} from "lucide-react";

import {
  AlertDialog,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "@/shared/ui/AlertDialog";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";

import {
  buildScriptConsentKey,
  type DiskWritePolicy,
  type ScriptConsentTuple,
  type ScriptOrigin,
  type UnpatchableItem,
} from "./scriptEditorStore";

// ============================================================================
// R3 Execute Consent Keying & Decision Helper (ADR 0091)
// ============================================================================

export interface R3ScriptConsentTuple extends ScriptConsentTuple {
  readonly sessionScope: string;
}

export function buildR3SessionConsentKey(tuple: R3ScriptConsentTuple): string {
  return `${tuple.sessionScope}::${buildScriptConsentKey(tuple)}`;
}

export function buildR3BindingRevisionKey(
  tuple: Pick<R3ScriptConsentTuple, "sessionScope" | "scriptBindingId" | "bindingRevision">,
): string {
  return `${tuple.sessionScope}::${tuple.scriptBindingId}::${tuple.bindingRevision}`;
}

export interface ScriptExecuteConsentCheckInput {
  readonly tuple: R3ScriptConsentTuple;
  readonly origin: ScriptOrigin;
  readonly diskConflict: boolean;
  /** Exact `(session_scope, script_binding_id, binding_revision, script_sha256)` consents already approved. */
  readonly consentedExactKeys: ReadonlySet<string>;
  /** `(session_scope, script_binding_id, binding_revision)` prefixes previously consented in this session. */
  readonly consentedBindingKeys: ReadonlySet<string>;
  /** True only when the current buffer hash came from the user's own in-session edits after opening/consenting. */
  readonly isUserInSessionEdit: boolean;
}

/**
 * Evaluates ADR 0091 R3 execution consent policy.
 *
 * Requires explicit modal confirmation:
 * 1. After any `DISK_CONFLICT`.
 * 2. On first execution of a disk-bound (`user_file`) script in this session.
 * 3. Whenever `script_binding_id` changes (even if `script_sha256` bytes are identical!),
 *    whenever `binding_revision` changes (re-binding another file in the same session),
 *    or whenever `session_scope` changes.
 * 4. Whenever an external hash change arrives (not a user's own in-session edit).
 *
 * Does NOT re-prompt for the user's own in-session edits on an already-consented
 * `(session_scope, script_binding_id, binding_revision)` when no `DISK_CONFLICT` occurred.
 */
export function shouldPromptForScriptExecuteConsent(
  input: ScriptExecuteConsentCheckInput,
): boolean {
  if (input.diskConflict) return true;

  const exactKey = buildR3SessionConsentKey(input.tuple);
  if (input.consentedExactKeys.has(exactKey)) {
    return false;
  }

  const bindingKey = buildR3BindingRevisionKey(input.tuple);
  if (input.isUserInSessionEdit && input.consentedBindingKeys.has(bindingKey)) {
    return false;
  }

  if (input.origin === "user_file" || input.origin === "project") {
    return true;
  }

  return !input.isUserInSessionEdit;
}

// ============================================================================
// Disk Write Policy Presentation Descriptor (All 4 Policies)
// ============================================================================

export interface DiskWritePolicyDescriptor {
  readonly policy: DiskWritePolicy;
  readonly badge: string;
  readonly badgeVariant: "success" | "secondary" | "warning" | "accent";
  readonly summary: string;
  readonly primaryActionLabel: string;
  readonly allowsDirectSessionSave: boolean;
}

export function describeDiskWritePolicy(
  policy: DiskWritePolicy,
): DiskWritePolicyDescriptor {
  switch (policy) {
    case "direct":
      return {
        policy,
        badge: "Direct RW (/state)",
        badgeVariant: "success",
        summary: "Session script is writable directly inside managed session storage.",
        primaryActionLabel: "Save (Ctrl+S)",
        allowsDirectSessionSave: true,
      };
    case "explicit_save_only":
      return {
        policy,
        badge: "Explicit Save",
        badgeVariant: "accent",
        summary:
          "Writes explicitly to your bound file with SHA-256 drift check and backup copy.",
        primaryActionLabel: "Save to File (Ctrl+S)",
        allowsDirectSessionSave: true,
      };
    case "export_copy_only":
      return {
        policy,
        badge: "Read-Only Source",
        badgeVariant: "warning",
        summary:
          "Original source path is mounted read-only in container. Export a managed copy instead of overwriting the original.",
        primaryActionLabel: "Export Managed Copy",
        allowsDirectSessionSave: false,
      };
    case "host_dialog_required":
      return {
        policy,
        badge: "Save via Host Dialog",
        badgeVariant: "secondary",
        summary:
          "Desktop host dialog is required to choose and bind a destination script file safely.",
        primaryActionLabel: "Save & Bind...",
        allowsDirectSessionSave: false,
      };
  }
}

function shortSha(sha: string | null | undefined): string {
  if (!sha) return "none";
  return sha.length > 12 ? `${sha.slice(0, 12)}…` : sha;
}

function basename(path: string): string {
  const normalized = path.replace(/\\/g, "/");
  const idx = normalized.lastIndexOf("/");
  return idx >= 0 ? normalized.slice(idx + 1) : normalized;
}

// ============================================================================
// 1. DISK_CONFLICT Banner
// ============================================================================

export interface ScriptDiskConflictBannerProps {
  readonly scriptPath: string;
  readonly diskSha256?: string | null;
  readonly bufferSha256?: string | null;
  readonly busy?: boolean;
  readonly onCompareDiff: () => void;
  readonly onReloadFromDisk: () => void;
  readonly onKeepBuffer: () => void;
}

export function ScriptDiskConflictBanner({
  scriptPath,
  diskSha256,
  bufferSha256,
  busy = false,
  onCompareDiff,
  onReloadFromDisk,
  onKeepBuffer,
}: ScriptDiskConflictBannerProps) {
  return (
    <div
      role="alert"
      data-slot="script-disk-conflict-banner"
      style={{
        display: "flex",
        flexWrap: "wrap",
        alignItems: "center",
        justifyContent: "space-between",
        gap: "var(--fm-space-2)",
        padding: "var(--fm-space-2) var(--fm-space-3)",
        borderBottom: "1px solid var(--fm-warning)",
        background: "var(--fm-bg-surface)",
        fontSize: "var(--fm-font-size-xs)",
      }}
    >
      <div style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-2)" }}>
        <FileWarning
          aria-hidden="true"
          size={15}
          style={{ color: "var(--fm-warning)", flexShrink: 0 }}
        />
        <div>
          <strong>Disk conflict on {basename(scriptPath) || "script"}:</strong>{" "}
          The file changed on disk (disk {shortSha(diskSha256)} vs buffer{" "}
          {shortSha(bufferSha256)}). Fresh execution consent is required before
          applying.
        </div>
      </div>
      <div style={{ display: "flex", flexWrap: "wrap", gap: "var(--fm-space-1-5)" }}>
        <Button
          type="button"
          variant="secondary"
          size="sm"
          disabled={busy}
          data-conflict-action="compare_diff"
          onClick={onCompareDiff}
        >
          <GitCompareArrows aria-hidden="true" size={14} />
          <span>Compare Diff</span>
        </Button>
        <Button
          type="button"
          variant="danger"
          size="sm"
          disabled={busy}
          data-conflict-action="reload_from_disk"
          onClick={onReloadFromDisk}
        >
          <RefreshCw aria-hidden="true" size={14} />
          <span>Reload from Disk</span>
        </Button>
        <Button
          type="button"
          variant="primary"
          size="sm"
          disabled={busy}
          data-conflict-action="keep_buffer"
          onClick={onKeepBuffer}
        >
          <span>Keep Buffer</span>
        </Button>
      </div>
    </div>
  );
}

// ============================================================================
// 2. RUN_LOCKED Banner
// ============================================================================

export interface ScriptRunLockedBannerProps {
  readonly reason?: string | null;
}

export function ScriptRunLockedBanner({ reason }: ScriptRunLockedBannerProps) {
  return (
    <div
      role="status"
      data-slot="script-run-locked-banner"
      style={{
        display: "flex",
        alignItems: "center",
        gap: "var(--fm-space-2)",
        padding: "var(--fm-space-1-5) var(--fm-space-3)",
        borderBottom: "1px solid var(--fm-border-subtle)",
        background: "var(--fm-bg-surface)",
        fontSize: "var(--fm-font-size-xs)",
        color: "var(--fm-text-secondary)",
      }}
    >
      <Lock aria-hidden="true" size={14} style={{ color: "var(--fm-warning)", flexShrink: 0 }} />
      <span>
        <strong>Run locked:</strong>{" "}
        {reason?.trim() ||
          "Active execution locks /apply, /restore, and Compute. Buffer editing, live CST /analyze, /patch preview, and disk save remain available."}
      </span>
    </div>
  );
}

// ============================================================================
// 3. SCENE_AHEAD_UNPATCHED Banner + 409 Compute Conflict Dialog
// ============================================================================

const OPTION_A_PROTECTED_EDITABILITY_KINDS = new Set([
  "complex_expr",
  "env_read",
  "dict_lookup",
  "loop_generated",
  "unpacked_kwargs",
  "branch_bound",
  "helper_indirected",
]);

/**
 * Returns `true` when at least one unpatchable diff item was blocked by an
 * Option-A-protected Python construct (loops, complex expressions, dict/env
 * lookups, `**kwargs`, helper indirection) rather than an unmapped UI field.
 */
export function hasOptionAProtectedConstructs(
  items: readonly UnpatchableItem[],
): boolean {
  return items.some((item) =>
    OPTION_A_PROTECTED_EDITABILITY_KINDS.has(item.editability.kind),
  );
}

export interface ScriptUnpatchedDriftBannerProps {
  readonly unpatchedCount: number;
  readonly unpatchedItems?: readonly UnpatchableItem[];
  readonly canRegenerateFromScene?: boolean;
  readonly hasBufferEdits?: boolean;
  readonly onReviewInScript: () => void;
  readonly onSyncScript: () => void;
}

export function ScriptUnpatchedDriftBanner({
  unpatchedCount,
  unpatchedItems,
  canRegenerateFromScene,
  hasBufferEdits,
  onReviewInScript,
  onSyncScript,
}: ScriptUnpatchedDriftBannerProps) {
  const isOptionA = unpatchedItems
    ? hasOptionAProtectedConstructs(unpatchedItems)
    : false;
  const editNoun = unpatchedCount === 1 ? "1 UI edit" : `${unpatchedCount} UI edits`;
  const driftReason = isOptionA
    ? `${editNoun} touched Option-A-protected script constructs.`
    : `${editNoun} could not be patched automatically into the script.`;
  const showSyncButton =
    hasBufferEdits !== undefined || canRegenerateFromScene !== undefined
      ? Boolean(hasBufferEdits || canRegenerateFromScene)
      : true;
  const syncButtonLabel = hasBufferEdits
    ? "Apply Script Edits"
    : canRegenerateFromScene
      ? "Sync Script from Scene"
      : "Apply / Sync Script";

  return (
    <div
      role="status"
      data-slot="script-unpatched-drift-banner"
      style={{
        display: "flex",
        flexWrap: "wrap",
        alignItems: "center",
        justifyContent: "space-between",
        gap: "var(--fm-space-2)",
        padding: "var(--fm-space-2) var(--fm-space-3)",
        borderBottom: "1px solid var(--fm-warning)",
        background: "var(--fm-bg-surface)",
        fontSize: "var(--fm-font-size-xs)",
      }}
    >
      <div style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-2)" }}>
        <AlertTriangle
          aria-hidden="true"
          size={15}
          style={{ color: "var(--fm-warning)", flexShrink: 0 }}
        />
        <span>
          <strong>Unpatched scene drift (SCENE_AHEAD_UNPATCHED):</strong>{" "}
          {driftReason}{" "}
          {canRegenerateFromScene && !hasBufferEdits
            ? "Sync the script from the current scene before Compute, or choose canonical scene fallback explicitly."
            : "Update and apply the script before Compute, or choose canonical scene fallback explicitly."}
        </span>
      </div>
      <div style={{ display: "flex", gap: "var(--fm-space-1-5)" }}>
        <Button
          type="button"
          variant={showSyncButton ? "secondary" : "primary"}
          size="sm"
          data-unpatched-action="review"
          onClick={onReviewInScript}
        >
          Review in Script
        </Button>
        {showSyncButton ? (
          <Button
            type="button"
            variant="primary"
            size="sm"
            data-unpatched-action="sync"
            onClick={onSyncScript}
          >
            {syncButtonLabel}
          </Button>
        ) : null}
      </div>
    </div>
  );
}

export interface ScriptUnpatchedComputeDialogProps {
  readonly open: boolean;
  readonly unpatchedItems: readonly UnpatchableItem[];
  readonly canRegenerateFromScene?: boolean;
  readonly hasBufferEdits?: boolean;
  readonly busyAction?: "sync" | "fallback" | null;
  readonly errorMessage?: string | null;
  readonly onSyncScript: () => void | Promise<void>;
  readonly onComputeCanonicalFallback: () => void | Promise<void>;
  readonly onCancel: () => void;
}

/**
 * Explicit 409 `script_scene_unpatched_conflict` resolution modal (ADR 0091).
 *
 * Ensures Compute NEVER silently drops custom Python code when
 * `SCENE_AHEAD_UNPATCHED` is active: the user must either Apply/Sync the
 * script or explicitly opt into `allow_canonical_scene_fallback: true`.
 */
export function ScriptUnpatchedComputeDialog({
  open,
  unpatchedItems,
  canRegenerateFromScene,
  hasBufferEdits,
  busyAction = null,
  errorMessage = null,
  onSyncScript,
  onComputeCanonicalFallback,
  onCancel,
}: ScriptUnpatchedComputeDialogProps) {
  const isBusy = busyAction !== null;
  const isOptionA = hasOptionAProtectedConstructs(unpatchedItems);
  const syncLabel = hasBufferEdits
    ? "Apply Script Edits"
    : canRegenerateFromScene
      ? "Sync Script from Scene"
      : canRegenerateFromScene === false
        ? "Review in Script"
        : "Apply / Sync Script";

  return (
    <AlertDialog
      open={open}
      onOpenChange={(nextOpen) => {
        if (!nextOpen && !isBusy) onCancel();
      }}
    >
      <AlertDialogContent
        aria-label="Resolve unpatched script drift before Compute"
        data-slot="script-unpatched-compute-dialog"
      >
        <AlertDialogHeader>
          <div
            style={{
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              gap: "var(--fm-space-2)",
            }}
          >
            <AlertDialogTitle>
              <ShieldAlert
                aria-hidden="true"
                size={16}
                style={{
                  display: "inline",
                  marginRight: "var(--fm-space-1-5)",
                  verticalAlign: "text-bottom",
                  color: "var(--fm-warning)",
                }}
              />
              Scene Ahead of Applied Script
            </AlertDialogTitle>
            <Badge variant="warning">409 script_scene_unpatched_conflict</Badge>
          </div>
          <AlertDialogDescription>
            {isOptionA
              ? "Compute was halted because recent UI edits could not be patched into Option-A-protected Python expressions. Update and apply your script to execute your custom Python code, or explicitly compute from the canonical SceneDocument fallback."
              : "Compute was halted because recent UI edits could not be patched automatically into the active script. Sync the script from the current scene, edit and apply your script, or explicitly compute from the canonical SceneDocument fallback."}
          </AlertDialogDescription>
        </AlertDialogHeader>

        {unpatchedItems.length > 0 ? (
          <ul
            data-slot="unpatched-items-list"
            style={{
              margin: "var(--fm-space-2) 0",
              padding: "var(--fm-space-2) var(--fm-space-4)",
              borderRadius: "var(--fm-radius-sm)",
              border: "1px solid var(--fm-border-subtle)",
              background: "var(--fm-bg-surface)",
              fontSize: "var(--fm-font-size-xs)",
              fontFamily: "var(--fm-font-mono)",
              display: "flex",
              flexDirection: "column",
              gap: "var(--fm-space-1)",
            }}
          >
            {unpatchedItems.map((item) => (
              <li key={`unpatched-${item.op_index}-${item.field_path}-${item.line ?? "na"}`}>
                {item.line !== null && item.line !== undefined ? `L${item.line} ` : ""}
                <strong>{item.field_path}</strong>: {item.reason}
              </li>
            ))}
          </ul>
        ) : null}

        {errorMessage ? (
          <div
            role="alert"
            data-slot="unpatched-compute-error"
            style={{
              margin: "var(--fm-space-2) 0",
              padding: "var(--fm-space-2) var(--fm-space-3)",
              borderRadius: "var(--fm-radius-sm)",
              border: "1px solid var(--fm-danger)",
              background: "var(--fm-danger-soft)",
              color: "var(--fm-danger)",
              fontSize: "var(--fm-font-size-xs)",
            }}
          >
            {errorMessage}
          </div>
        ) : null}

        <AlertDialogFooter
          style={{
            display: "flex",
            flexWrap: "wrap",
            justifyContent: "flex-end",
            gap: "var(--fm-space-2)",
          }}
        >
          <Button
            type="button"
            variant="ghost"
            size="sm"
            disabled={isBusy}
            data-compute-conflict-action="cancel"
            onClick={onCancel}
          >
            Cancel
          </Button>
          <Button
            type="button"
            variant="danger"
            size="sm"
            disabled={isBusy}
            data-compute-conflict-action="canonical_fallback"
            onClick={() => void onComputeCanonicalFallback()}
          >
            <Play aria-hidden="true" size={14} />
            <span>
              {busyAction === "fallback"
                ? "Starting Fallback..."
                : "Compute from Canonical Scene Fallback"}
            </span>
          </Button>
          <Button
            type="button"
            variant="primary"
            size="sm"
            disabled={isBusy}
            data-compute-conflict-action="sync_script"
            onClick={() => void onSyncScript()}
          >
            <span>
              {busyAction === "sync" ? "Syncing..." : syncLabel}
            </span>
          </Button>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}

// ============================================================================
// 4. Disk Write Policy Status Bar (all 4 policies)
// ============================================================================

export interface ScriptDiskWritePolicyBannerProps {
  readonly policy: DiskWritePolicy;
  readonly unsavedToDisk?: boolean;
  readonly disabledReason?: string | null;
  readonly busy?: boolean;
  readonly onPrimaryAction?: () => void;
}

export function ScriptDiskWritePolicyBanner({
  policy,
  unsavedToDisk = false,
  disabledReason = null,
  busy = false,
  onPrimaryAction,
}: ScriptDiskWritePolicyBannerProps) {
  const descriptor = describeDiskWritePolicy(policy);
  const Icon =
    policy === "export_copy_only"
      ? Copy
      : policy === "host_dialog_required"
        ? HardDrive
        : Save;

  return (
    <div
      data-slot="script-disk-write-policy-banner"
      data-disk-write-policy={policy}
      style={{
        display: "flex",
        flexWrap: "wrap",
        alignItems: "center",
        justifyContent: "space-between",
        gap: "var(--fm-space-2)",
        padding: "var(--fm-space-1-5) var(--fm-space-3)",
        borderBottom: "1px solid var(--fm-border-subtle)",
        background: "var(--fm-bg-surface)",
        fontSize: "var(--fm-font-size-xs)",
      }}
    >
      <div style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-2)" }}>
        <Badge variant={descriptor.badgeVariant}>{descriptor.badge}</Badge>
        <span style={{ color: "var(--fm-text-secondary)" }}>{descriptor.summary}</span>
        {unsavedToDisk ? <Badge variant="warning">Unsaved</Badge> : null}
      </div>
      {onPrimaryAction ? (
        <Button
          type="button"
          variant={descriptor.allowsDirectSessionSave ? "secondary" : "primary"}
          size="sm"
          disabled={busy || Boolean(disabledReason)}
          disabledReason={disabledReason}
          data-disk-policy-action={policy}
          onClick={onPrimaryAction}
        >
          <Icon aria-hidden="true" size={14} />
          <span>{descriptor.primaryActionLabel}</span>
        </Button>
      ) : null}
    </div>
  );
}

// ============================================================================
// 5. R3 Execute Consent Modal
// ============================================================================

export interface ScriptExecuteConsentDialogProps {
  readonly open: boolean;
  readonly scriptPath: string;
  readonly tuple: R3ScriptConsentTuple;
  readonly triggerReason?: string | null;
  readonly busy?: boolean;
  readonly onApprove: (tuple: R3ScriptConsentTuple) => void | Promise<void>;
  readonly onCancel: () => void;
}

export function ScriptExecuteConsentDialog({
  open,
  scriptPath,
  tuple,
  triggerReason,
  busy = false,
  onApprove,
  onCancel,
}: ScriptExecuteConsentDialogProps) {
  return (
    <AlertDialog
      open={open}
      onOpenChange={(nextOpen) => {
        if (!nextOpen && !busy) onCancel();
      }}
    >
      <AlertDialogContent
        aria-label="Authorize Python script execution"
        data-slot="script-execute-consent-dialog"
      >
        <AlertDialogHeader>
          <div
            style={{
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              gap: "var(--fm-space-2)",
            }}
          >
            <AlertDialogTitle>
              <ShieldCheck
                aria-hidden="true"
                size={16}
                style={{
                  display: "inline",
                  marginRight: "var(--fm-space-1-5)",
                  verticalAlign: "text-bottom",
                  color: "var(--fm-accent)",
                }}
              />
              Authorize Python Script Execution
            </AlertDialogTitle>
            <Badge variant="accent">R3 Consent</Badge>
          </div>
          <AlertDialogDescription>
            {triggerReason?.trim() ||
              "Applying this Python script executes it inside the Fullmag Python runtime. Confirm that you trust this bound file and its current contents."}
          </AlertDialogDescription>
        </AlertDialogHeader>

        <dl
          data-slot="r3-consent-tuple"
          style={{
            margin: "var(--fm-space-2) 0",
            padding: "var(--fm-space-2)",
            borderRadius: "var(--fm-radius-sm)",
            border: "1px solid var(--fm-border-subtle)",
            background: "var(--fm-bg-surface)",
            display: "grid",
            gridTemplateColumns: "auto 1fr",
            gap: "var(--fm-space-1) var(--fm-space-3)",
            fontSize: "var(--fm-font-size-xs)",
          }}
        >
          <dt style={{ color: "var(--fm-text-muted)" }}>Script</dt>
          <dd style={{ margin: 0, fontFamily: "var(--fm-font-mono)" }}>
            {basename(scriptPath) || scriptPath}
          </dd>
          <dt style={{ color: "var(--fm-text-muted)" }}>Binding ID</dt>
          <dd style={{ margin: 0, fontFamily: "var(--fm-font-mono)" }}>
            {tuple.scriptBindingId} (rev {tuple.bindingRevision})
          </dd>
          <dt style={{ color: "var(--fm-text-muted)" }}>SHA-256</dt>
          <dd style={{ margin: 0, fontFamily: "var(--fm-font-mono)" }}>
            {shortSha(tuple.scriptSha256)}
          </dd>
          <dt style={{ color: "var(--fm-text-muted)" }}>Session Scope</dt>
          <dd style={{ margin: 0, fontFamily: "var(--fm-font-mono)" }}>
            {tuple.sessionScope}
          </dd>
        </dl>

        <AlertDialogFooter
          style={{
            display: "flex",
            justifyContent: "flex-end",
            gap: "var(--fm-space-2)",
          }}
        >
          <Button
            type="button"
            variant="ghost"
            size="sm"
            disabled={busy}
            data-r3-action="cancel"
            onClick={onCancel}
          >
            Cancel
          </Button>
          <Button
            type="button"
            variant="primary"
            size="sm"
            disabled={busy}
            data-r3-action="approve"
            onClick={() => void onApprove(tuple)}
          >
            <Play aria-hidden="true" size={14} />
            <span>{busy ? "Executing..." : "Authorize & Apply Script"}</span>
          </Button>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}
