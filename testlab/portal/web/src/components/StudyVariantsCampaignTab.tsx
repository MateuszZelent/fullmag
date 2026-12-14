import { Play, RefreshCw, Save } from "lucide-react";
import { useEffect, useMemo, useState } from "react";
import type {
  ComparisonCampaignRecord, EnvironmentRecord, ProvisionerCheckoutInfo, RenderVariantsResponse, ScenarioDetailRecord,
  ScenarioDraftInput, ScenarioVersionRecord,
} from "@testlab/contracts";

import { usePortalReadOnly } from "../hooks/usePortalReadOnly";
import { testlabApi } from "../api/client";
import { buildTargetRevisionPayload, targetRevisionIssue, type TargetRevisionSelection } from "../model/v2Helpers";
import { mergeStudyVariantsWithDefaults } from "../model/v3Helpers";
import {
  definitionAssertionsForVersion, definitionRequiresOracle, type StudyLiveScriptDraft,
} from "../model/studyDefinitionDraft";
import { campaignSettings, preserveCompanions, targetLabel, variantEditConflict } from "../model/studyPlan";
import { formatPolishCount } from "../model/studyStudioModel";
import { ConfirmDialog } from "./ConfirmDialog";
import { NumericDraftInput } from "./NumericDraftInput";
import { StudyPlanControls } from "./StudyPlanControls";
export { NumericDraftInput };
import { StudyPlanQueue } from "./StudyPlanQueue";
import { StudyPlanScripts } from "./StudyPlanScripts";
import { useStudySubmission, type StudyChangeEvents } from "./StudySubmission";
import { planSettings, useStudyPlanner } from "./useStudyPlanner";

export interface StudyVariantsCampaignTabProps extends StudyChangeEvents {
  readonly keepEditor: boolean;
  readonly scenario: ScenarioDetailRecord;
  readonly version: ScenarioVersionRecord;
  readonly liveDraft?: StudyLiveScriptDraft | null;
  readonly targetRevision: TargetRevisionSelection;
  readonly checkouts: readonly ProvisionerCheckoutInfo[];
  readonly environments?: readonly EnvironmentRecord[];
  readonly onCampaignLaunched: (campaign: ComparisonCampaignRecord) => void;
  readonly onVersionCreated: (updated: ScenarioDetailRecord, newVersionId: string) => void;
  readonly onOpenDefinition: () => void;
  readonly onOpenResults: () => void;
}

export function StudyVariantsCampaignTab(props: StudyVariantsCampaignTabProps) {
  const readOnly = usePortalReadOnly();
  if (readOnly && !props.keepEditor) {
    const variants = props.version.default_variants ?? [];
    return (
      <section className="tl-surface-card tl-plan-section" data-testid="saved-study-variants">
        <div className="tl-surface-card__header">
          <h3 className="tl-plan-title">Zapisane warianty wersji v{props.version.version_number}</h3>
          <button type="button" className="fm-button fm-button--secondary" onClick={props.onOpenResults}>
            Wyniki
          </button>
        </div>
        {!variants.length && <p className="tl-surface-card__subtitle">W tej wersji nie zapisano wariantów.</p>}
        {variants.map(({ variant_id, label, enabled, spec, override_script, auto_generated_script }) => (
          <details key={variant_id} className="tl-plan-details">
            <summary>{label || variant_id} · {enabled ? "włączony" : "wyłączony"}</summary>
            <pre className="tl-code-block" tabIndex={0}>{JSON.stringify(spec, null, 2)}</pre>
            {(override_script || auto_generated_script) && (
              <>
                <p className="tl-plan-label">{override_script ? "Skrypt użytkownika" : "Wygenerowany skrypt"}</p>
                <pre className="tl-code-block" tabIndex={0}>{override_script || auto_generated_script}</pre>
              </>
            )}
          </details>
        ))}
      </section>
    );
  }
  return <VersionCampaign key={props.version.version_id} {...props} />;
}

function VersionCampaign(props: StudyVariantsCampaignTabProps) {
  const { scenario, version } = props;
  const { version_id: versionId, entrypoint } = version;
  const hasMx3 = version.source_kind === "mx3" || Boolean(version.package_files?.includes("reference.mx3"));
  const [sources, setSources] = useState<{ study: string; reference: string | null } | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [loadAttempt, setLoadAttempt] = useState(0);
  const [title, setTitle] = useState("");
  useEffect(() => {
    let current = true;
    setLoadError(null);
    async function read(path: string) {
      try {
        const { content } = await testlabApi.readVersionFile(versionId, path);
        if (typeof content !== "string") throw new Error("Brak treści pliku w odpowiedzi Hubu.");
        return content;
      } catch (reason) {
        throw new Error(`Nie udało się odczytać ${path}. ${reason instanceof Error ? reason.message : String(reason)}`);
      }
    }
    void Promise.all([read(entrypoint), hasMx3 ? read("reference.mx3") : null])
      .then(([study, reference]) => { if (current) setSources({ study, reference }); })
      .catch(reason => { if (current) setLoadError(reason instanceof Error ? reason.message : String(reason)); });
    return () => { current = false; };
  }, [versionId, entrypoint, hasMx3, loadAttempt]);

  const live = props.liveDraft?.versionId === versionId ? props.liveDraft : null;
  const studyPy = live?.studyPy ?? sources?.study ?? "";
  const reference = live?.mx3Source ?? sources?.reference ?? null;
  const requiresOracle = definitionRequiresOracle(versionId, version.manifest.assertions, live);
  const criteria = useMemo(() => {
    try {
      return { assertions: definitionAssertionsForVersion(versionId, version.manifest.assertions, live), issue: null };
    } catch (reason) {
      return { assertions: null, issue: reason instanceof Error ? reason.message : String(reason) };
    }
  }, [versionId, version.manifest.assertions, live]);

  const revision = buildTargetRevisionPayload(props.targetRevision, props.checkouts);
  const targetIssue = targetRevisionIssue(props.targetRevision, props.checkouts);
  const planner = useStudyPlanner({
    initial: () => planSettings(mergeStudyVariantsWithDefaults(version.default_variants), hasMx3),
    active: Boolean(sources), studyPy, reference, requiresOracle, scenarioId: scenario.scenario_id,
  });
  const [accepted, setAccepted] = useState({ settings: planner.settings, title: "" });
  const [resetOpen, setResetOpen] = useState(false);
  const dirty = planner.settings !== accepted.settings || title !== accepted.title;
  const submission = useStudySubmission(props, dirty, (saved, campaign) => {
    setAccepted({ settings: planner.settings, title });
    if (saved) props.onVersionCreated(saved.scenario, saved.version.version_id);
    if (campaign) props.onCampaignLaunched(campaign);
  });

  async function saveVersion(plan: RenderVariantsResponse, key: (input: object) => string) {
    if (!criteria.assertions) throw new Error(criteria.issue ?? "Sprawdź kryteria w definicji badania.");
    const changedJob = variantEditConflict(plan.jobs, live);
    if (changedJob) throw new Error(`Uzgodnij zmiany pliku ${changedJob.script_filename} przed zapisem.`);
    const files = await preserveCompanions(version.package_files ?? [], entrypoint, live?.extraFiles ?? {},
      async path => (await testlabApi.readVersionFile(versionId, path)).content);
    for (const [path, dirtyFile] of Object.entries(live?.dirtyFiles ?? {})) {
      if (!dirtyFile || !path.startsWith("variants/")) continue;
      const content = live?.extraFiles?.[path];
      if (content == null) throw new Error(`Brakuje zmian pliku ${path}. Wróć do definicji badania.`);
      files[path] = content;
    }
    if (reference?.trim()) files["reference.mx3"] = reference;
    for (const job of plan.jobs) {
      if (!job.blocked && job.script_filename && ![entrypoint, "scenario.yaml", "reference.mx3"].includes(job.script_filename)) {
        files[job.script_filename] = job.effective_script;
      }
    }
    const variants = planner.request.variants;
    const input: Omit<ScenarioDraftInput, "scenario_id"> = {
      title: version.manifest.title, goal: version.goal, mode: version.mode,
      ...(version.mode === "ui" && version.ui_scope ? { ui_scope: version.ui_scope } : {}),
      target: version.target, profile: version.profile, timeout_s: version.timeout_s,
      inputs: version.manifest.inputs, steps: version.manifest.steps, assertions: criteria.assertions,
      entrypoint_source: studyPy || undefined, package_files: files,
      source_kind: reference?.trim() ? "mx3" : (version.source_kind ?? "fullmag_python"),
      study_family: version.study_family ?? null, default_variants: variants,
      fidelity_diagnostics: live?.translation?.diagnostics ?? version.fidelity_diagnostics,
      test_level: version.test_level, purposes: version.purposes,
      product_area: variants.some(v => v.enabled && v.spec.discretization === "fem") ? "fem" : version.product_area,
      evidence_tier: version.evidence_tier, execution_adapter: version.execution_adapter,
      requested_lane: version.requested_lane, watch_paths: version.watch_paths, repo_suite_key: version.repo_suite_key,
    };
    return testlabApi.createScenarioVersion(scenario.scenario_id, input, key(input));
  }

  function submit(launch: boolean) {
    void submission.submit(launch ? "launch" : "save", async key => {
      const fresh = await planner.recheck();
      if (launch && !fresh.runnable_simulations) throw new Error("Wybierz przynajmniej jeden dostępny wariant.");
      const saved = !launch || live?.dirty ? await saveVersion(fresh, key) : null;
      const count = formatPolishCount(fresh.runnable_simulations, ["symulacja", "symulacje", "symulacji"]);
      return {
        saved, scenarioId: scenario.scenario_id,
        campaign: launch ? {
          ...campaignSettings(planner.request, revision),
          version_id: saved?.version.version_id ?? versionId,
          title: title.trim() || `Seria · ${count} (${targetLabel(revision)})`,
        } : undefined,
      };
    });
  }

  if (submission.recovery) return submission.recovery;

  const conflict = variantEditConflict(planner.plan?.jobs ?? [], live);
  const editedScript = conflict && live?.extraFiles?.[conflict.script_filename];
  const canSave = Boolean(planner.plan && criteria.assertions) && !submission.busy && !conflict;
  const runnable = planner.plan?.runnable_simulations;
  return (
    <div className="tl-variants-workspace" data-testid="study-variants-campaign-tab" aria-busy={submission.busy}>
      {resetOpen && (
        <ConfirmDialog open destructive title="Odrzucić zmiany planu?"
          message="Przywrócimy poprzednie warianty, parametry i nazwę kampanii. Zmiany w sekcji Skrypty pozostaną zachowane."
          confirmLabel="Odrzuć zmiany planu" onCancel={() => setResetOpen(false)}
          onConfirm={() => {
            planner.reset(accepted.settings);
            setTitle(accepted.title);
            setResetOpen(false);
          }} />
      )}
      {dirty && (
        <div className="tl-plan-line tl-plan-line--spread">
          <span className="tl-plan-help">Zmieniono ustawienia kampanii.</span>
          <button type="button" className="fm-button fm-button--secondary" disabled={submission.busy}
            onClick={() => setResetOpen(true)} data-testid="study-reset-plan-btn">Odrzuć zmiany planu</button>
        </div>
      )}
      {loadError ? (
        <div className="tl-alert tl-alert--danger tl-plan-line" role="alert">
          <span>{loadError}</span>
          <button type="button" className="fm-button fm-button--secondary" onClick={() => setLoadAttempt(n => n + 1)}>
            <RefreshCw size={14} aria-hidden="true" /> Ponów odczyt
          </button>
        </div>
      ) : !sources ? <p className="tl-plan-wait" role="status">Wczytywanie źródeł wersji {version.version_number}…</p> : (
        <>
          {(live?.dirty || criteria.issue) && (
            <div className="tl-fidelity-banner tl-fidelity-banner--warn tl-plan-line tl-plan-line--spread" role="status">
              <span>{criteria.issue ?? "Start kampanii zapisze również bieżące zmiany z definicji badania jako nową wersję."}</span>
              <button type="button" className="fm-button fm-button--secondary" disabled={submission.busy} onClick={props.onOpenDefinition}>
                Wróć do definicji
              </button>
            </div>
          )}
          <div className="tl-surface-card" inert={submission.busy}>
            <StudyPlanControls prefix="study" planner={planner} />
          </div>
          <div className="tl-surface-card" inert={submission.busy}>
            {conflict && (
              <div className="tl-fidelity-banner tl-fidelity-banner--warn tl-plan-section" role="status">
                <span>Plik <code>{conflict.script_filename}</code> ma niezapisane zmiany w definicji badania.
                  Zapisz je w definicji lub przenieś kod do wariantu przed startem.</span>
                <div className="tl-plan-line">
                  <button type="button" className="fm-button fm-button--secondary" onClick={props.onOpenDefinition}>Wróć do definicji</button>
                  {conflict.spec.engine === "fullmag" && editedScript?.trim() && conflict.script_source !== "user_override" && (
                    <button type="button" className="fm-button fm-button--secondary"
                      onClick={() => planner.patchVariant(conflict.variant_id, { override_script: editedScript })}>
                      Użyj kodu z definicji we wszystkich punktach wariantu
                    </button>
                  )}
                </div>
              </div>
            )}
            <StudyPlanScripts prefix="study" planner={planner} entrypoint={entrypoint} />
          </div>
          <div className="tl-surface-card tl-plan-section">
            <StudyPlanQueue prefix="study" planner={planner} revision={revision} environments={props.environments} />
            <label className="tl-field" htmlFor="st-camp-title">
              <span className="tl-label">Nazwa kampanii (opcjonalna)</span>
              <input id="st-camp-title" className="tl-input" value={title} disabled={submission.busy}
                placeholder="Automatycznie na podstawie planu i rewizji" onChange={event => setTitle(event.target.value)} />
            </label>
            {targetIssue && <p className="tl-plan-issue">{targetIssue}</p>}
            {submission.feedback}
            <div className="tl-plan-actions">
              <p className="tl-plan-help">
                Zapis wersji utrwala definicję, warianty i skrypty. Nazwa kampanii oraz wybór serii dotyczą uruchomienia.
              </p>
              <div className="tl-plan-line">
                <button type="button" className="fm-button fm-button--secondary" disabled={!canSave}
                  onClick={() => submit(false)} data-testid="study-save-variants-version-btn">
                  <Save size={15} aria-hidden="true" /> {submission.action === "save" ? "Zapisywanie…" : "Zapisz nową wersję"}
                </button>
                <button type="button" className="fm-button fm-button--primary"
                  disabled={!canSave || !runnable || Boolean(targetIssue)} onClick={() => submit(true)} data-testid="study-launch-campaign-btn">
                  <Play size={15} aria-hidden="true" /> {submission.action === "launch" ? "Uruchamianie…"
                    : runnable ? `Uruchom ${formatPolishCount(runnable, ["symulację", "symulacje", "symulacji"])}` : "Uruchom kampanię"}
                </button>
              </div>
            </div>
          </div>
        </>
      )}
    </div>
  );
}
