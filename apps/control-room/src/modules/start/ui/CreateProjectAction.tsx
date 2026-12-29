"use client";

import { useEffect, useId, useState } from "react";

import { Button } from "@/shared/ui/Button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/shared/ui/Dialog";

import {
  consentCopy,
  projectCreateState,
  scriptHashPrefix,
  type ProjectCreator,
  type ScriptProjectSource,
} from "../model/scriptProject";
import type { StudyTemplate } from "../model/templates";
import type { ComputeProbeState, SolverKind } from "../model/types";
import { TemplateConfigureDialog } from "./TemplateConfigureDialog";

export interface CreateProjectActionProps {
  /** The script to turn into a project; null when none is available. */
  readonly source: ScriptProjectSource | null;
  /** Null where the project document service is missing. */
  readonly creator: ProjectCreator | null;
  /** When provided, exposes FDM/FEM template switching and solver estimates in the setup dialog. */
  readonly template?: StudyTemplate | null;
  /** Initial discretization when configuring a template. */
  readonly initialSolver?: SolverKind;
  /** Optional compute probe state for displaying solver-specific estimates in the setup dialog. */
  readonly compute?: ComputeProbeState;
  readonly label?: string;
  readonly variant?: "primary" | "secondary";
  readonly preview?: boolean;
  readonly size?: "sm" | "md";
  readonly className?: string;
  /** Extra reason that keeps the action off (for example a running save). */
  readonly disabled?: boolean;
}

/**
 * "Create project" / "Use template" action for a template or Python script.
 * Clicking opens the project configuration & consent dialog (or lightweight
 * preview consent when `preview` is true): nothing runs until the person confirms.
 */
export function CreateProjectAction({
  source,
  creator,
  template = null,
  initialSolver,
  compute = null,
  label = "Create project…",
  variant = "primary",
  preview = false,
  size = "md",
  className,
  disabled = false,
}: CreateProjectActionProps) {
  const state = projectCreateState(source, creator);
  const descriptionId = useId();
  const [open, setOpen] = useState(false);
  const [openKey, setOpenKey] = useState(0);
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  const [hash, setHash] = useState<string | null>(null);

  const text = source?.text ?? null;
  useEffect(() => {
    if (!preview || !open || text === null) return;
    let cancelled = false;
    void scriptHashPrefix(text).then((prefix) => {
      if (!cancelled) setHash(prefix);
    });
    return () => {
      cancelled = true;
    };
  }, [preview, open, text]);

  const confirmPreview = async () => {
    if (!source || !creator) return;
    setBusy(true);
    setFailure(null);
    try {
      const outcome = await creator(source);
      if (outcome.kind === "failed") {
        setFailure(outcome.message);
        return;
      }
      setOpen(false);
    } catch (error) {
      setFailure(error instanceof Error ? error.message : String(error));
    } finally {
      setBusy(false);
    }
  };

  const projectCopy = preview && source ? consentCopy(source, hash) : null;
  const copy = projectCopy
    ? {
        ...projectCopy,
        title: "Run this script to open a model preview?",
        body: "Fullmag evaluates the Python script to read its model. Only continue if you trust it. The preview has no solver.",
        confirmLabel: "Run script and open preview",
      }
    : null;

  return (
    <>
      <Button
        className={className}
        disabled={!state.available || disabled}
        onClick={() => {
          setFailure(null);
          setHash(null);
          setOpenKey((current) => current + 1);
          setOpen(true);
        }}
        size={size}
        title={state.reason ?? undefined}
        type="button"
        variant={variant}
      >
        {label}
      </Button>
      {preview ? (
        <Dialog
          onOpenChange={(next) => {
            if (!busy) setOpen(next);
          }}
          open={open && copy !== null}
        >
          {copy ? (
            <DialogContent aria-describedby={descriptionId}>
              <DialogHeader>
                <DialogTitle>{copy.title}</DialogTitle>
                <DialogDescription id={descriptionId}>{copy.body}</DialogDescription>
              </DialogHeader>
              <div className="fm-dialog__body">
                <dl className="fm-start-kv__grid">
                  {copy.facts.map((fact) => (
                    <div className="fm-start-kv__row" key={fact.label}>
                      <dt>{fact.label}</dt>
                      <dd>{fact.value}</dd>
                    </div>
                  ))}
                </dl>
                <div aria-live="polite" role="status">
                  {failure ? (
                    <p className="fm-start-notice fm-start-notice--warning" role="alert">
                      {failure}
                    </p>
                  ) : null}
                </div>
              </div>
              <DialogFooter>
                <Button disabled={busy} onClick={() => setOpen(false)} type="button" variant="ghost">
                  Cancel
                </Button>
                <Button disabled={busy} onClick={() => void confirmPreview()} type="button" variant="primary">
                  {busy ? "Running the script…" : copy.confirmLabel}
                </Button>
              </DialogFooter>
            </DialogContent>
          ) : null}
        </Dialog>
      ) : open ? (
        <TemplateConfigureDialog
          compute={compute}
          creator={creator}
          initialSolver={initialSolver}
          key={openKey}
          onOpenChange={setOpen}
          open={open}
          source={source}
          template={template}
        />
      ) : null}
    </>
  );
}
