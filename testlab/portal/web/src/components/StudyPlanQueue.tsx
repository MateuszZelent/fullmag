import { ListChecks, Server } from "lucide-react";
import { useState } from "react";
import type { EnvironmentRecord, RenderVariantsResponse } from "@testlab/contracts";

import { classifyPlan, summarizePlanWorkers, targetLabel, workerLabel } from "../model/studyPlan";
import { formatPolishCount } from "../model/studyStudioModel";
import type { TargetRevisionApiFields } from "../model/v2Helpers";
import { PlanFeedback, type PlannerProps } from "./StudyPlanControls";

function JobList({
  plan,
  environments,
}: {
  plan: RenderVariantsResponse;
  environments?: readonly EnvironmentRecord[];
}) {
  const [limit, setLimit] = useState(25);
  return (
    <>
      <table className="tl-plan-jobs" aria-label="Lista zaplanowanych symulacji">
        <thead>
          <tr>
            <th scope="col">Wariant i punkt</th>
            <th scope="col">Skrypt</th>
            <th scope="col">Sugerowane wykonanie</th>
          </tr>
        </thead>
        <tbody>
          {plan.jobs.slice(0, limit).map(job => (
            <tr key={job.node_id}>
              <th scope="row">
                <strong>{job.job_index}. {job.label}</strong>
                <small>{job.spec.engine === "mumax3" ? "MuMax3 CUDA FP32"
                  : [job.spec.discretization?.toUpperCase().replace("_", " "), job.spec.device.toUpperCase(),
                      job.spec.precision === "single" ? "FP32" : "FP64"].filter(Boolean).join(" · ")}</small>
              </th>
              <td data-label="Skrypt">
                <code>{job.script_filename}</code>
                {job.script_source === "user_override" && <small className="tl-plan-manual">Własny skrypt</small>}
              </td>
              <td data-label="Wykonanie">
                {job.blocked ? (
                  <span className="tl-plan-issue">Zablokowano. {job.block_reason}</span>
                ) : (
                  <>
                    {workerLabel(job.target_environment_id, job.preferred_worker_hint, environments)}
                    {job.cache_policy && <details className="tl-plan-details"><summary>Ponowne użycie wyniku</summary>{job.cache_policy}</details>}
                  </>
                )}
              </td>
            </tr>
          ))}
        </tbody>
      </table>
      {plan.jobs.length > limit && (
        <button type="button" className="fm-button fm-button--secondary" onClick={() => setLimit(limit + 25)}>
          Pokaż więcej ({limit} z {plan.jobs.length})
        </button>
      )}
    </>
  );
}

export function StudyPlanQueue({
  prefix,
  planner,
  revision,
  environments,
}: PlannerProps & {
  revision: TargetRevisionApiFields;
  environments?: readonly EnvironmentRecord[];
}) {
  const { plan } = planner;
  const counts = plan && classifyPlan(plan);
  const workerPills = plan ? summarizePlanWorkers(plan.worker_summary, environments) : [];
  return (
    <section className="tl-plan-section" aria-labelledby={`${prefix}-queue-title`} data-testid={`${prefix}-campaign-queue-card`}>
      <div className="tl-plan-line tl-plan-line--spread">
        <h3 className="tl-plan-title" id={`${prefix}-queue-title`}><ListChecks size={16} aria-hidden="true" /> Plan kampanii</h3>
        <span className="tl-plan-target">
          Cel Fullmaga <code title={revision.target_commit ?? undefined}>{targetLabel(revision)}</code>
          {revision.force_rerun && " · wymuszone przeliczenie"}
        </span>
      </div>
      {planner.pending && <p className="tl-plan-wait" role="status">Przygotowywanie aktualnej kolejki…</p>}
      {!plan && prefix === "wizard" && <PlanFeedback planner={planner} />}
      {plan && counts && (
        <>
          <dl className="tl-plan-stats">
            <div><dt>Wybrane symulacje</dt><dd>{counts.total}</dd></div>
            <div><dt>Do uruchomienia</dt><dd>{counts.runnable}</dd></div>
            <div><dt>Wybrane i zablokowane</dt><dd>{counts.blocked}</dd></div>
            <div><dt>Niedostępne w katalogu</dt><dd>{counts.disabled.length}</dd></div>
          </dl>
          {counts.blocked > 0 && (
            <p className="tl-plan-issue">Zablokowane symulacje pozostaną oznaczone jako nieobsługiwane. Wykonają się tylko dostępne warianty.</p>
          )}
          {planner.sweep.points.length > 1 && planner.request.variants.some(v => v.enabled && v.override_script != null) && (
            <p className="tl-plan-manual">Warianty z własnym skryptem użyją tego samego kodu dla każdego punktu serii.</p>
          )}
          {workerPills.length > 0 && (
            <div>
              <h4 className="tl-plan-label">Sugerowany podział zadań</h4>
              <ul className="tl-plan-workers">
                {workerPills.map(group => (
                  <li key={group.key}>
                    <Server size={13} aria-hidden="true" />
                    <span>{group.label}</span>
                    <strong>{formatPolishCount(group.job_count, ["zadanie", "zadania", "zadań"])}</strong>
                  </li>
                ))}
              </ul>
            </div>
          )}
          <JobList plan={plan} environments={environments} />
        </>
      )}
    </section>
  );
}
