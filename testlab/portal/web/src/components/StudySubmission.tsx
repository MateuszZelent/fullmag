import { AlertTriangle, ArrowRight, RefreshCw } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import type { ComparisonCampaignRecord, CreateCampaignInput } from "@testlab/contracts";

import { usePortalReadOnly } from "../hooks/usePortalReadOnly";
import { testlabApi, type SavedScenario } from "../api/client";
import { createSubmissionKey } from "../model/draftFormModel";

export interface StudyChangeEvents {
  readonly onDirtyChange?: (dirty: boolean) => void;
  readonly onBusyChange?: (busy: boolean) => void;
}

interface PreparedSubmission {
  readonly scenarioId: string;
  readonly saved: SavedScenario | null;
  readonly campaign?: CreateCampaignInput;
}

type Completion = (saved: SavedScenario | null, campaign: ComparisonCampaignRecord | null) => void;

export function useStudySubmission(events: StudyChangeEvents, dirty: boolean, onComplete: Completion) {
  const readOnly = usePortalReadOnly();
  const [action, setAction] = useState<"save" | "launch" | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [partial, setPartial] = useState<PreparedSubmission | null>(null);
  const [versionKey] = useState(createSubmissionKey);
  const [campaignKey, resetCampaignKey] = useState(createSubmissionKey);
  const locked = useRef(false);
  const message = useRef<HTMLDivElement>(null);
  const { onDirtyChange, onBusyChange } = events;
  // Keep the recovery action mounted when the user briefly visits another tab.
  useEffect(() => onDirtyChange?.(dirty || Boolean(partial)), [dirty, partial, onDirtyChange]);
  useEffect(() => {
    if (error) message.current?.focus();
  }, [error]);

  function finish(saved: SavedScenario | null, campaign: ComparisonCampaignRecord | null) {
    setPartial(null);
    resetCampaignKey(createSubmissionKey);
    onDirtyChange?.(false);
    onComplete(saved, campaign);
  }

  async function submit(
    kind: "save" | "launch",
    prepare: (key: typeof versionKey) => Promise<PreparedSubmission>,
  ) {
    if (readOnly || locked.current) return;
    locked.current = true;
    setError(null);
    setAction(kind);
    onBusyChange?.(true);
    let prepared: PreparedSubmission | undefined;
    let launched: ComparisonCampaignRecord | null = null;
    try {
      prepared = await prepare(versionKey);
      if (prepared.campaign) {
        launched = await testlabApi.createStudyCampaign(prepared.scenarioId, {
          ...prepared.campaign, idempotency_key: campaignKey(prepared.campaign),
        });
      }
    } catch (reason) {
      // Saving and enqueueing are separate commits. Retrying must never create a second version.
      if (prepared?.saved && prepared.campaign) setPartial(prepared);
      setError(reason instanceof Error ? reason.message : String(reason));
      return;
    } finally {
      locked.current = false;
      setAction(null);
      onBusyChange?.(false);
    }
    finish(prepared.saved, launched);
  }

  const feedback = error && <div ref={message} className="tl-alert tl-alert--danger" tabIndex={-1} role="alert">{error}</div>;
  const recovery = partial?.saved && (
    <section className="tl-surface-card tl-plan-section" aria-label="Zapisano badanie" aria-busy={Boolean(action)}>
      <h3 className="tl-plan-title"><AlertTriangle size={16} aria-hidden="true" /> Zapisano wersję {partial.saved.version.version_id}</h3>
      <p className="tl-plan-help">Hub nie potwierdził uruchomienia kampanii „{partial.campaign?.title}”.
        {!readOnly && "Możesz ponowić start dla tej samej wersji i tych samych ustawień."}</p>
      {feedback}
      <div className="tl-plan-line">
        <button type="button" className="fm-button fm-button--secondary" disabled={Boolean(action)}
          onClick={() => finish(partial.saved, null)}>
          Otwórz zapisaną wersję <ArrowRight size={14} aria-hidden="true" />
        </button>
        <button type="button" className="fm-button fm-button--primary" disabled={readOnly || Boolean(action)}
          onClick={() => void submit("launch", async () => partial)}>
          <RefreshCw size={14} aria-hidden="true" /> {action ? "Uruchamianie…" : "Ponów start kampanii"}
        </button>
      </div>
    </section>
  );

  return { submit, action, busy: Boolean(action), recovery, feedback, clearError: () => setError(null) };
}
