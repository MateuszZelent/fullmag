import { RotateCcw } from "lucide-react";
import { useCallback, useState } from "react";

import { testlabApi } from "../api/client";
import { planRunRetry, type RetryRequest } from "../model/runRetry";
import { useResultRequest } from "../model/useResultRequest";
import { PortalDialog } from "./PortalDialog";

export function RunRetryDialog(props: {
  runId: string;
  onDismiss: () => void;
  onRun: (request: RetryRequest) => void;
  onReview: (scenario: string, version: string) => void;
}) {
  const { runId, onDismiss } = props;
  const [revision, retry] = useState(0);
  const read = useCallback(async () => {
    const run = await testlabApi.getRun(runId);
    if (run.lab_run_id !== runId) throw new Error("Hub zwrócił inną próbę. Odśwież dane.");
    return run;
  }, [runId]);
  const { data: run, loading, error } = useResultRequest(read, revision);
  const plan = run && planRunRetry(run);
  const input = plan?.request;
  const spec = input?.requested_solver_spec;
  const solver = spec && [
    spec.engine === "mumax3" ? "MuMax3" : "Fullmag",
    spec.discretization?.toUpperCase(), spec.device.toUpperCase(),
    spec.precision === "double" ? "FP64" : spec.precision === "single" ? "FP32" : spec.precision,
  ].filter(Boolean).join(" · ");

  return (
    <PortalDialog label="Ponowić uruchomienie?" className="tl-run-retry" testId="retry-run-dialog" onDismiss={onDismiss}>
      <div className="tl-native-dialog__panel">
        <h2 className="tl-native-dialog__title">Ponowić uruchomienie?</h2>
        {loading && <p role="status">Sprawdzanie ustawień próby…</p>}
        {error && <div role="alert" className="tl-alert tl-alert--danger">{error}</div>}
        {plan?.reason && <div role="alert" className="tl-alert tl-alert--warn">{plan.reason}</div>}
        {input && (
          <>
            <p className="tl-native-dialog__body">
              Utworzysz osobną próbę. {run?.campaign_id
                ? "Wyniki dotychczasowej kampanii pozostaną bez zmian."
                : "Poprzedni wynik pozostanie w historii."}
            </p>
            <dl className="tl-run-retry__fields">
              <dt>Wersja</dt><dd>{input.version_id}</dd>
              <dt>Środowisko</dt><dd>{input.environment_id}</dd>
              {input.target_node_id && <><dt>Stacja</dt><dd>{input.target_node_id}</dd></>}
              <dt>Profil</dt><dd>{input.requested_profile}</dd>
              {solver && <><dt>Solver</dt><dd>{solver}</dd></>}
              {spec?.script_path && <><dt>Skrypt</dt><dd>{spec.script_path}</dd></>}
              {input.sweep_param_name && <><dt>{input.sweep_param_name}</dt><dd>{input.sweep_param_value}</dd></>}
              <dt>Rewizja</dt>
              <dd>{input.target_commit ? <code>{input.target_commit}</code> : "Bez przypiętej rewizji"}</dd>
            </dl>
          </>
        )}
        <div className="tl-native-dialog__actions">
          <button type="button" className="fm-button fm-button--secondary" data-initial-focus onClick={onDismiss}>
            Anuluj
          </button>
          {error && (
            <button type="button" className="fm-button fm-button--primary" onClick={() => retry(v => v + 1)}>
              Ponów odczyt
            </button>
          )}
          {plan?.reason && run && (
            <button type="button" className="fm-button fm-button--primary"
              onClick={() => props.onReview(run.scenario_id, run.version_id)}>Otwórz wersję</button>
          )}
          {input && (
            <button type="button" className="fm-button fm-button--primary" onClick={() => props.onRun(input)}>
              <RotateCcw size={15} aria-hidden="true" /> Uruchom ponownie
            </button>
          )}
        </div>
      </div>
    </PortalDialog>
  );
}
