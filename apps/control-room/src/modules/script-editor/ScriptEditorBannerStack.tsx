"use client";

import { Button } from "@/shared/ui/Button";

import {
  ScriptDiskConflictBanner,
  ScriptDiskWritePolicyBanner,
  ScriptRunLockedBanner,
  ScriptUnpatchedDriftBanner,
} from "./ScriptConflictBanners";
import type {
  DiskWritePolicy,
  ScriptOrigin,
  ScriptSyncState,
  UnpatchableItem,
} from "./scriptEditorStore";

export interface ScriptEditorBannerStackProps {
  readonly scriptPath: string;
  readonly origin?: ScriptOrigin;
  readonly hasBufferEdits?: boolean;
  readonly syncState: ScriptSyncState;
  readonly diskConflict: boolean;
  readonly diskSha256: string | null;
  readonly appliedSourceSha256: string;
  readonly diskWritePolicy: DiskWritePolicy;
  readonly unsavedToDisk: boolean;
  readonly runLocked: boolean;
  readonly runLockedReason: string | null;
  readonly unpatchedItems: readonly UnpatchableItem[];
  readonly isSaving: boolean;
  readonly isResolvingConflict: boolean;
  readonly actionError: string | null;
  readonly onCompareDiskDiff: () => void;
  readonly onReloadFromDisk: () => void;
  readonly onKeepBuffer: () => void;
  readonly onReviewUnpatched: () => void;
  readonly onSyncUnpatched: () => void;
  readonly onSaveForPolicy: (target: "session_script" | "managed_copy") => void;
  readonly onDismissActionError: () => void;
}

/**
 * Inline conflict, run-lock, unpatched-drift, disk-policy, and action-error
 * banners rendered directly beneath the Script Editor toolbar.
 */
export function ScriptEditorBannerStack({
  scriptPath,
  origin,
  hasBufferEdits,
  syncState,
  diskConflict,
  diskSha256,
  appliedSourceSha256,
  diskWritePolicy,
  unsavedToDisk,
  runLocked,
  runLockedReason,
  unpatchedItems,
  isSaving,
  isResolvingConflict,
  actionError,
  onCompareDiskDiff,
  onReloadFromDisk,
  onKeepBuffer,
  onReviewUnpatched,
  onSyncUnpatched,
  onSaveForPolicy,
  onDismissActionError,
}: ScriptEditorBannerStackProps) {
  return (
    <>
      {diskConflict ? (
        <ScriptDiskConflictBanner
          scriptPath={scriptPath}
          diskSha256={diskSha256}
          bufferSha256={appliedSourceSha256}
          busy={isResolvingConflict}
          onCompareDiff={onCompareDiskDiff}
          onReloadFromDisk={onReloadFromDisk}
          onKeepBuffer={onKeepBuffer}
        />
      ) : null}

      {runLocked ? <ScriptRunLockedBanner reason={runLockedReason} /> : null}

      {syncState === "SCENE_AHEAD_UNPATCHED" ? (
        <ScriptUnpatchedDriftBanner
          unpatchedCount={Math.max(1, unpatchedItems.length)}
          unpatchedItems={unpatchedItems}
          canRegenerateFromScene={
            origin !== undefined ? origin !== "user_file" && !hasBufferEdits : undefined
          }
          hasBufferEdits={hasBufferEdits}
          onReviewInScript={onReviewUnpatched}
          onSyncScript={onSyncUnpatched}
        />
      ) : null}

      {diskWritePolicy === "export_copy_only" ||
      diskWritePolicy === "host_dialog_required" ? (
        <ScriptDiskWritePolicyBanner
          policy={diskWritePolicy}
          unsavedToDisk={unsavedToDisk}
          busy={isSaving}
          onPrimaryAction={() =>
            onSaveForPolicy(
              diskWritePolicy === "export_copy_only"
                ? "managed_copy"
                : "session_script",
            )
          }
        />
      ) : null}

      {actionError ? (
        <div
          role="alert"
          data-slot="script-action-error-banner"
          style={{
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: "var(--fm-space-2)",
            padding: "var(--fm-space-1-5) var(--fm-space-3)",
            borderBottom: "1px solid var(--fm-danger)",
            background: "var(--fm-bg-surface)",
            fontSize: "var(--fm-font-size-xs)",
            color: "var(--fm-danger)",
          }}
        >
          <span>{actionError}</span>
          <Button
            type="button"
            variant="ghost"
            size="sm"
            onClick={onDismissActionError}
          >
            Dismiss
          </Button>
        </div>
      ) : null}
    </>
  );
}
