import type { LabRunRecord } from "@testlab/contracts";

/** Build a new, independent run. Resolved hardware and campaign membership belong to the old one. */
export function planRunRetry(run: LabRunRecord) {
  const block = (reason: string) => ({ request: null, reason });
  if (run.status !== "completed" && run.status !== "cancelled") {
    return block("Ta próba jeszcze się nie zakończyła.");
  }
  if (run.target_dirty || run.executed_worktree_state === "dirty") {
    return block("Próba zawierała lokalne zmiany. Wybierz aktualne źródła w ustawieniach badania.");
  }
  if (!run.requested_profile || !run.environment_id || !run.scenario_id || !run.version_id) {
    return block("Brakuje wersji, środowiska lub profilu. Sprawdź ustawienia w badaniu.");
  }
  const commit = run.executed_commit_sha ?? run.requested_commit_sha ?? run.target_commit;
  if (run.commit_mismatch || [run.executed_commit_sha, run.requested_commit_sha, run.target_commit]
    .some(sha => sha && sha !== commit)) {
    return block("Użyty kod różnił się od zleconego. Wybierz rewizję w badaniu.");
  }
  const spec = run.requested_solver_spec ?? run.attempts.at(-1)?.requested_solver_spec ?? null;
  if ((commit && !/^[a-f0-9]{40}$/i.test(commit)) ||
      (!commit && (run.target_checkout || run.requested_target_kind || run.requested_ref))) {
    return block("Nie ma pełnego identyfikatora rewizji. Wybierz źródła w badaniu.");
  }
  if ((!spec && (run.campaign_id || run.campaign_node_id || run.sweep_param_name || run.sweep_param_value)) ||
      (spec?.script_path && !spec.effective_script_sha256)) {
    return block("Nie można odtworzyć pełnej konfiguracji wariantu. Sprawdź plan kampanii w badaniu.");
  }
  return {
    reason: null,
    request: {
      scenario_id: run.scenario_id,
      version_id: run.version_id,
      environment_id: run.environment_id,
      requested_profile: run.requested_profile,
      requested_lane: run.requested_lane ?? null,
      requested_solver_spec: spec,
      sweep_param_name: run.sweep_param_name ?? spec?.sweep_param_name ?? null,
      sweep_param_value: run.sweep_param_value ?? spec?.sweep_param_value ?? null,
      target_node_id: run.requested_node_id ?? null,
      target_ref_kind: commit ? "commit_sha" as const : null,
      target_ref: null,
      target_checkout: null,
      target_commit: commit ?? null,
      target_dirty: false,
      provision_mode: run.provision_mode,
      force_rerun: true,
    },
  };
}

export type RetryRequest = NonNullable<ReturnType<typeof planRunRetry>["request"]>;
