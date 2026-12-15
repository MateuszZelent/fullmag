"use client";

import { FolderOpen, Play, Trash2 } from "lucide-react";
import { useState } from "react";

import { Button } from "@/shared/ui/Button";
import { DisabledReason } from "@/shared/ui/DisabledReason";

import { continueLabels, resumeLabel, type ContinueResolution } from "../model/continueModel";
import type { RecentEntry } from "../model/types";
import { ProjectThumb } from "../ui/ProjectThumb";
import { StatusPill } from "../ui/StatusPill";
import { FilenameLabel } from "./filenameParts";

export interface ContinueCardProps {
  /** What this machine can do with the checkpoint, computed from live truth. */
  readonly resolution: ContinueResolution;
  readonly entry: RecentEntry;
  readonly busy: boolean;
  readonly onResume: (checkpointId: string) => void;
  readonly onOpen: () => void;
  /**
   * Deletes the named checkpoint in the open session's runtime. Without it no
   * Discard button is drawn. The card asks twice before calling it.
   */
  readonly onDiscard?: (checkpointId: string) => void;
}

/**
 * The interrupted run, offered first because resuming is the likeliest intent
 * on launch. Never a button that will fail: when this machine cannot resume the
 * checkpoint the primary action is removed and the reason takes the ETA's place;
 * when resuming needs the project to be open it stays visible but disabled,
 * with an accessible DisabledReason wrapper and visible explanation beside it.
 */
export function ContinueCard({
  resolution,
  entry,
  busy,
  onResume,
  onOpen,
  onDiscard,
}: ContinueCardProps) {
  const { session, resume, reason, status } = resolution;
  const labels = continueLabels(session);
  const resumeEnabled = resume.kind === "enabled";
  const { discard } = resolution;
  const [confirming, setConfirming] = useState<string | null>(null);
  const [previousBusy, setPreviousBusy] = useState(busy);
  if (previousBusy !== busy) {
    setPreviousBusy(busy);
    if (!busy) setConfirming(null);
  }
  const confirmingNow =
    discard.kind === "enabled" && confirming === discard.checkpointId ? discard : null;
  return (
    <section
      aria-labelledby="fm-continue-heading"
      className="fm-start-continue"
      data-continue-status={status}
    >
      <div className="fm-start-continue__inner">
        <ProjectThumb size="continue" src={entry.thumbnail} status={entry.status} />
        <div className="fm-start-continue__body">
          <h3 className="fm-start-continue__name" id="fm-continue-heading">
            <FilenameLabel value={entry.name} />
          </h3>
          <p className="fm-start-continue__path">
            <FilenameLabel value={entry.path} />
          </p>
          <div className="fm-start-continue__progress">
            <StatusPill label={labels.timeLabel} status="running" />
            <progress
              aria-label={`${entry.name} checkpoint progress: ${labels.valueText}`}
              className="fm-start-progress"
              max={100}
              value={labels.percent}
            />
            <span className="fm-start-continue__pct">{labels.percent}%</span>
            {resumeEnabled ? (
              labels.detail ? (
                <span className="fm-start-continue__detail">{labels.detail}</span>
              ) : null
            ) : (
              <span className="fm-start-continue__reason" id="fm-continue-reason">
                {reason ?? "This checkpoint cannot be resumed by this build."}
              </span>
            )}
          </div>
          <div className="fm-start-continue__actions">
            {resume.kind === "enabled" ? (
              <Button
                disabled={busy}
                onClick={() => onResume(resume.checkpointId)}
                type="button"
                variant="primary"
              >
                <Play aria-hidden="true" size={14} />
                {resumeLabel(status)}
              </Button>
            ) : resume.kind === "disabled" ? (
              <DisabledReason reason={resume.reason}>
                <Button
                  aria-describedby="fm-continue-reason"
                  disabled
                  type="button"
                  variant="primary"
                >
                  <Play aria-hidden="true" size={14} />
                  {resumeLabel(status)}
                </Button>
              </DisabledReason>
            ) : null}
            <Button disabled={busy} onClick={onOpen} type="button" variant="secondary">
              <FolderOpen aria-hidden="true" size={14} />
              Open project
            </Button>
            {onDiscard && discard.kind === "enabled" && !confirmingNow ? (
              <Button
                data-action="discard"
                disabled={busy}
                onClick={() => setConfirming(discard.checkpointId)}
                type="button"
                variant="ghost"
              >
                <Trash2 aria-hidden="true" size={14} />
                Discard checkpoint
              </Button>
            ) : null}
            {onDiscard && discard.kind === "disabled" ? (
              <DisabledReason reason={discard.reason}>
                <Button
                  aria-describedby="fm-continue-discard-reason"
                  data-action="discard"
                  disabled
                  type="button"
                  variant="ghost"
                >
                  <Trash2 aria-hidden="true" size={14} />
                  Discard checkpoint
                </Button>
              </DisabledReason>
            ) : null}
          </div>
          {onDiscard && discard.kind === "disabled" ? (
            <p className="fm-start-continue__reason" id="fm-continue-discard-reason">
              {discard.reason}
            </p>
          ) : null}
          {onDiscard && confirmingNow ? (
            <div className="fm-start-continue__confirm" role="group" aria-label="Confirm discard">
              <span id="fm-continue-discard-question">
                Discard the checkpoint at step {confirmingNow.step}? It cannot be restored afterwards.
              </span>
              <Button
                aria-describedby="fm-continue-discard-question"
                data-action="discard-confirm"
                disabled={busy}
                onClick={() => onDiscard(confirmingNow.checkpointId)}
                type="button"
                variant="danger"
              >
                <Trash2 aria-hidden="true" size={14} />
                {busy ? "Discarding…" : "Discard"}
              </Button>
              <Button
                data-action="discard-cancel"
                disabled={busy}
                onClick={() => setConfirming(null)}
                type="button"
                variant="secondary"
              >
                Keep
              </Button>
            </div>
          ) : null}
        </div>
      </div>
    </section>
  );
}
