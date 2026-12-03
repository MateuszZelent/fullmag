"use client";

import { AlertTriangle, FileCode2, Trash2 } from "lucide-react";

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

export type DeleteImpactSurfaceCategory =
  | "couplings"
  | "field_drives"
  | "planar_monitors"
  | "frozen_spins"
  | "transports"
  | "antennas"
  | "fdm_per_magnet"
  | "stage_assignments"
  | "loops"
  | "handle_references";

export interface DeleteImpactReference {
  readonly line: number;
  readonly category: DeleteImpactSurfaceCategory | string;
  readonly snippet: string;
  readonly removable: boolean;
  readonly blockingReason?: string | null;
}

export interface DeleteImpactPreview {
  readonly entityId: string;
  readonly entityLabel: string;
  readonly handleVar?: string | null;
  readonly primaryLine?: number | null;
  readonly references: readonly DeleteImpactReference[];
  readonly hasBlockingReferences?: boolean;
}

export interface DeleteScriptImpactDialogProps {
  readonly open: boolean;
  readonly preview: DeleteImpactPreview | null;
  readonly busy?: boolean;
  readonly onConfirmDelete: (preview: DeleteImpactPreview) => void | Promise<void>;
  readonly onKeepForManualEdit: (preview: DeleteImpactPreview) => void;
  readonly onCancel?: () => void;
}

const SURFACE_CATEGORY_LABELS: Readonly<Record<string, string>> = {
  couplings: "Couplings",
  drives: "Field drives",
  field_drives: "Field drives",
  monitors: "Planar monitors",
  planar_monitors: "Planar monitors",
  frozen_spins: "Frozen spins",
  transport_and_spin: "Transports & spin",
  transports: "Transports",
  antennas_and_leads: "Antennas & leads",
  antennas: "Antennas",
  per_magnet_mesh_or_fdm: "Per-magnet mesh / FDM",
  fdm_per_magnet: "FDM per_magnet",
  boundaries_and_mechanics: "Boundaries & mechanics",
  regions_and_handle_refs: "Regions & handle refs",
  stage_assignments: "Stage assignments",
  loops_and_helpers: "Loops & helpers",
  loops: "For loop",
  handle_references: "Handle reference",
};

function categoryLabel(category: string): string {
  return SURFACE_CATEGORY_LABELS[category] ?? category;
}

function DeleteImpactReferenceList({
  references,
}: {
  readonly references: readonly DeleteImpactReference[];
}) {
  return (
    <ul
      data-slot="delete-impact-reference-list"
      style={{
        margin: "var(--fm-space-2) 0",
        padding: "var(--fm-space-2)",
        listStyle: "none",
        borderRadius: "var(--fm-radius-sm)",
        border: "1px solid var(--fm-border-subtle)",
        background: "var(--fm-bg-surface)",
        display: "flex",
        flexDirection: "column",
        gap: "var(--fm-space-1-5)",
        maxHeight: "240px",
        overflowY: "auto",
        fontSize: "var(--fm-font-size-xs)",
      }}
    >
      {references.map((ref, idx) => (
        <li
          key={`ref-${ref.line}-${ref.category}-${ref.snippet}`}
          data-impact-category={ref.category}
          data-impact-removable={ref.removable ? "true" : "false"}
          style={{
            display: "flex",
            flexDirection: "column",
            gap: "2px",
            paddingBottom: "var(--fm-space-1)",
            borderBottom:
              idx < references.length - 1
                ? "1px solid var(--fm-border-subtle)"
                : "none",
          }}
        >
          <div
            style={{
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              gap: "var(--fm-space-2)",
            }}
          >
            <span style={{ fontFamily: "var(--fm-font-mono)", fontWeight: 600 }}>
              L{ref.line}
            </span>
            <div style={{ display: "flex", gap: "var(--fm-space-1)" }}>
              <Badge variant={ref.removable ? "secondary" : "danger"}>
                {categoryLabel(ref.category)}
              </Badge>
              {!ref.removable ? <Badge variant="danger">Blocking</Badge> : null}
            </div>
          </div>
          <code
            style={{
              fontFamily: "var(--fm-font-mono)",
              color: "var(--fm-text-secondary)",
              wordBreak: "break-word",
            }}
          >
            {ref.snippet}
          </code>
          {!ref.removable && ref.blockingReason ? (
            <span style={{ color: "var(--fm-danger)" }}>{ref.blockingReason}</span>
          ) : null}
        </li>
      ))}
    </ul>
  );
}

/**
 * 10-surface cross-reference Delete Impact preview dialog (ADR 0091, Review Focus #4).
 *
 * Displays exact affected lines and surface categories (`couplings`, `loops`,
 * `stage_assignments`, `antennas`, etc.) before structural deletion, disabling
 * automatic removal whenever unresolved blocking references exist and offering
 * an explicit two-button choice:
 *   - Delete object + N dependent statements (when safe)
 *   - Keep for manual edit
 */
export function DeleteScriptImpactDialog({
  open,
  preview,
  busy = false,
  onConfirmDelete,
  onKeepForManualEdit,
  onCancel,
}: DeleteScriptImpactDialogProps) {
  if (!preview) return null;

  const removableRefs = preview.references.filter((ref) => ref.removable);
  const blockingRefs = preview.references.filter((ref) => !ref.removable);
  const isBlocked =
    Boolean(preview.hasBlockingReferences) || blockingRefs.length > 0;
  const dependentCount = removableRefs.length;

  const deleteButtonLabel =
    dependentCount > 0
      ? `Delete object + ${dependentCount} dependent ${dependentCount === 1 ? "statement" : "statements"}`
      : "Delete object";

  const deleteDisabledReason = isBlocked
    ? blockingRefs[0]?.blockingReason?.trim() ||
      "Cannot auto-delete while unresolved blocking references exist in the Python script. Keep for manual edit."
    : undefined;

  return (
    <AlertDialog
      open={open}
      onOpenChange={(nextOpen) => {
        if (!nextOpen && !busy) {
          if (onCancel) {
            onCancel();
          } else {
            onKeepForManualEdit(preview);
          }
        }
      }}
    >
      <AlertDialogContent
        aria-label={`Script impact of deleting ${preview.entityLabel}`}
        data-slot="delete-script-impact-dialog"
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
              <AlertTriangle
                aria-hidden="true"
                size={16}
                style={{
                  display: "inline",
                  marginRight: "var(--fm-space-1-5)",
                  verticalAlign: "text-bottom",
                  color: isBlocked ? "var(--fm-danger)" : "var(--fm-warning)",
                }}
              />
              Delete {preview.entityLabel}
            </AlertDialogTitle>
            <Badge variant={isBlocked ? "danger" : "warning"}>
              {isBlocked
                ? `${blockingRefs.length} blocking ${blockingRefs.length === 1 ? "reference" : "references"}`
                : `${dependentCount} dependent ${dependentCount === 1 ? "statement" : "statements"}`}
            </Badge>
          </div>
          <AlertDialogDescription>
            {preview.handleVar ? (
              <>
                Handle <code>{preview.handleVar}</code>
                {preview.primaryLine ? ` (L${preview.primaryLine})` : ""} is referenced
                across the Python script below.
              </>
            ) : (
              <>
                This object
                {preview.primaryLine ? ` (L${preview.primaryLine})` : ""} is referenced
                across the Python script below.
              </>
            )}
          </AlertDialogDescription>
        </AlertDialogHeader>

        {isBlocked ? (
          <div
            role="alert"
            data-slot="delete-impact-blocking-warning"
            style={{
              padding: "var(--fm-space-2)",
              borderRadius: "var(--fm-radius-sm)",
              border: "1px solid var(--fm-danger)",
              background: "var(--fm-bg-surface)",
              fontSize: "var(--fm-font-size-xs)",
              color: "var(--fm-danger)",
              marginTop: "var(--fm-space-2)",
            }}
          >
            <strong>Automatic deletion blocked:</strong> One or more script
            references cannot be safely removed automatically (for example inside a
            dynamic loop or unresolved expression). Choose{" "}
            <em>Keep for manual edit</em> to update the script directly.
          </div>
        ) : null}

        <DeleteImpactReferenceList references={preview.references} />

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
            variant="secondary"
            size="sm"
            disabled={busy}
            data-delete-impact-action="keep_manual"
            onClick={() => onKeepForManualEdit(preview)}
          >
            <FileCode2 aria-hidden="true" size={14} />
            <span>Keep for manual edit</span>
          </Button>
          <Button
            type="button"
            variant="danger"
            size="sm"
            disabled={isBlocked || busy}
            disabledReason={deleteDisabledReason}
            data-delete-impact-action="confirm_delete"
            onClick={() => void onConfirmDelete(preview)}
          >
            <Trash2 aria-hidden="true" size={14} />
            <span>{busy ? "Deleting..." : deleteButtonLabel}</span>
          </Button>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}
