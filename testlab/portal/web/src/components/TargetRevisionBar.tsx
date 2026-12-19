import {
  AlertTriangle,
  Cpu,
  FolderGit2,
  GitBranch,
  GitCommitHorizontal,
  PackageCheck,
  RefreshCw,
  Server,
  Zap,
} from "lucide-react";

import type {
  EnvironmentRecord,
  ExecutionLane,
  NodeBuildInventorySnapshot,
  ProvisionerCheckoutInfo,
  ProvisionSlotRecord,
  RunnerNodeRecord,
  ScenarioMode,
  TargetRefKind,
} from "@testlab/contracts";
import type { RemoteStatusResponse } from "../api/client";
import { usePortalReadOnly } from "../hooks/usePortalReadOnly";
import {
  buildUnifiedBuiltVersions,
  evaluateBuildReadiness,
  formatBytesCompact,
  resolveTargetCommitSha,
} from "../model/buildReadiness";
import {
  formatUtcDateTime,
  isValidCommitSha,
  shortSha,
  targetRevisionIssue,
  type TargetRevisionSelection,
} from "../model/v2Helpers";
import { BuildReadinessPill } from "./BuildReadinessPill";

export interface TargetRevisionBarProps {
  readonly value: TargetRevisionSelection;
  readonly onChange: (next: TargetRevisionSelection) => void;
  readonly remoteStatus: RemoteStatusResponse | null;
  readonly syncingRemote?: boolean;
  readonly onSyncRemote?: () => void;
  readonly nodes: readonly RunnerNodeRecord[];
  readonly checkouts: readonly ProvisionerCheckoutInfo[];
  readonly provisionSlots?: readonly ProvisionSlotRecord[];
  readonly buildInventories?: readonly NodeBuildInventorySnapshot[];
  readonly environments?: readonly EnvironmentRecord[];
  readonly selectedEnvironmentId?: string;
  readonly onSelectEnvironment?: (envId: string) => void;
  readonly filterMode?: ScenarioMode;
  readonly showLaneSelector?: boolean;
  readonly provisionMode?: "reuse_or_build" | "rebuild";
  readonly onSelectProvisionMode?: (mode: "reuse_or_build" | "rebuild") => void;
  readonly compact?: boolean;
  /** When true (physical studies with multi-variant campaign tab), hides legacy single-env / single-lane dropdowns. */
  readonly hideExecutionControls?: boolean;
}

const TARGET_MODES: readonly {
  readonly kind: TargetRefKind;
  readonly label: string;
}[] = [
  { kind: "latest_remote_master", label: "Najnowszy origin/master" },
  { kind: "branch", label: "Gałąź / PR" },
  { kind: "commit_sha", label: "Dokładny SHA" },
  { kind: "worktree", label: "Worktree (stacja)" },
];

export function TargetRevisionBar(props: TargetRevisionBarProps) {
  const readOnly = usePortalReadOnly();
  const { value, onChange } = props;
  const masterRef = props.remoteStatus?.master ?? null;
  const branches = props.remoteStatus?.branches ?? [];
  const prs = props.remoteStatus?.prs ?? [];

  const filteredEnvs = (props.environments ?? []).filter((env) =>
    props.filterMode ? env.supported_modes.includes(props.filterMode) : true,
  );
  const selectedEnv = filteredEnvs.find((e) => e.environment_id === props.selectedEnvironmentId);
  const usesFullmagProvision = Boolean(
    selectedEnv?.capabilities.includes("fullmag-checkout-provision"),
  );

  const availableNodes = new Map(props.nodes.map(node => [node.node_id, node.display_name +
    (node.status !== "online" ? " · offline" : node.gpu_available ? " · GPU" : "")]));
  for (const checkout of props.checkouts) {
    const id = checkout.node_id ?? "";
    if (!availableNodes.has(id)) availableNodes.set(id, id || "Stacja lokalna");
  }
  const activeNodeId = value.nodeId;
  const nodeCheckouts = props.checkouts.filter(c => (c.node_id ?? "") === activeNodeId);
  const selectedCheckoutObj = nodeCheckouts.find(c => c.checkout_id === value.checkoutId);
  const issue = targetRevisionIssue(value, props.checkouts);
  const shaInvalid = value.kind === "commit_sha" && value.commitSha.trim().length > 0 && !isValidCommitSha(value.commitSha);
  const needsUi = props.filterMode === "ui";
  const resolvedTarget = resolveTargetCommitSha(value, props.remoteStatus, props.checkouts);
  const targetReadiness = evaluateBuildReadiness(
    resolvedTarget.commitSha,
    props.provisionSlots,
    props.buildInventories,
    { needsUi, nodeId: resolvedTarget.nodeId, dirty: resolvedTarget.dirty },
  );
  const readyBuilds = buildUnifiedBuiltVersions(
    props.provisionSlots,
    props.buildInventories,
    props.remoteStatus,
  ).filter((row) => row.readiness !== "cached_other_profile");

  const branchStatusSuffix = (commitSha: string): string => {
    const info = evaluateBuildReadiness(commitSha, props.provisionSlots, props.buildInventories, { needsUi });
    if (info.status === "warm_slot") return " · Rozgrzany";
    if (info.status === "cached_package") return " · W cache";
    if (info.status === "needs_build" || info.status === "cached_other_profile") return " · Wymaga buildu";
    return "";
  };

  return (
    <div
      className={`tl-revision-bar ${props.compact ? "tl-revision-bar--compact" : ""}`}
      data-testid="target-revision-bar"
    >
      <div className="tl-revision-bar__row">
        <span className="tl-revision-bar__label">Cel rewizji</span>
        <div
          className="tl-segmented"
          role="group"
          aria-label="Wybór źródła rewizji do testu"
        >
          {TARGET_MODES.map((mode) => (
            <button
              key={mode.kind}
              type="button"
              className="tl-segmented__btn"
              aria-pressed={value.kind === mode.kind}
              data-testid={`target-mode-${mode.kind}`}
              onClick={() => {
                if (mode.kind === "worktree") {
                  const first = selectedCheckoutObj ?? nodeCheckouts[0] ?? props.checkouts[0];
                  onChange({
                    ...value,
                    kind: "worktree",
                    nodeId: first?.node_id ?? "",
                    checkoutId: first?.checkout_id ?? "",
                  });
                } else {
                  onChange({ ...value, kind: mode.kind });
                }
              }}
            >
              {mode.label}
            </button>
          ))}
        </div>

        {!readOnly && props.onSyncRemote ? (
          <button
            type="button"
            className="fm-button fm-button--ghost"
            style={{ minHeight: 26, paddingInline: 8, fontSize: 11, marginLeft: "auto" }}
            disabled={props.syncingRemote}
            onClick={props.onSyncRemote}
            title="Synchronizuj gałęzie i PR z GitHubem"
            data-testid="revision-bar-sync-btn"
          >
            <RefreshCw
              size={12}
              className={props.syncingRemote ? "tl-spin" : undefined}
              aria-hidden="true"
            />
            <span>{props.syncingRemote ? "Synchronizacja…" : "Synchronizuj"}</span>
          </button>
        ) : null}
      </div>

      {/* Mode-specific controls */}
      <div className="tl-revision-bar__detail-row">
        {value.kind === "latest_remote_master" ? (
          <div className="tl-revision-summary" data-testid="target-master-summary">
            <GitBranch size={13} aria-hidden="true" />
            {masterRef ? (
              <>
                <span>
                  <code>origin/master</code> → <strong><code>{shortSha(masterRef.commit_sha)}</code></strong>
                </span>
                {masterRef.commit_date ? (
                  <span className="tl-revision-summary__muted">
                    ({formatUtcDateTime(masterRef.commit_date)})
                  </span>
                ) : null}
                {masterRef.commit_title ? (
                  <span className="tl-revision-summary__title" title={masterRef.commit_title}>
                    {masterRef.commit_title}
                  </span>
                ) : null}
              </>
            ) : (
              <span className="tl-revision-summary__muted">
                {readOnly ? "Brak danych o bieżącej rewizji origin/master." : (
                  <>Rozwiąże aktualny SHA zdalnego <code>origin/master</code> przy zleceniu. Wybierz „Synchronizuj”, aby odświeżyć podgląd.</>
                )}
              </span>
            )}
          </div>
        ) : value.kind === "branch" ? (
          <div className="tl-revision-inputs">
            <GitBranch size={13} aria-hidden="true" />
            {branches.length > 0 || prs.length > 0 ? (
              <select
                className="tl-select tl-input--mono"
                style={{ flex: "1 1 220px", maxWidth: 340 }}
                aria-label="Wybierz gałąź lub PR z GitHuba"
                data-testid="target-branch-select"
                value={
                  branches.some((b) => b.ref_name === value.refName) ||
                  prs.some((p) => p.ref_name === value.refName)
                    ? value.refName
                    : "__custom__"
                }
                onChange={(e) => {
                  onChange({ ...value, refName: e.target.value === "__custom__" ? "" : e.target.value });
                }}
              >
                {branches.length > 0 ? (
                  <optgroup label="Gałęzie zdalne">
                    {branches.map((b) => (
                      <option key={`b:${b.ref_name}`} value={b.ref_name}>
                        {b.ref_name} ({shortSha(b.commit_sha)}{branchStatusSuffix(b.commit_sha)})
                      </option>
                    ))}
                  </optgroup>
                ) : null}
                {prs.length > 0 ? (
                  <optgroup label="Otwarte Pull Requesty">
                    {prs.map((pr) => (
                      <option key={`pr:${pr.ref_name}`} value={pr.ref_name}>
                        PR #{pr.pr_number} · {pr.ref_name} ({shortSha(pr.commit_sha)}{branchStatusSuffix(pr.commit_sha)})
                      </option>
                    ))}
                  </optgroup>
                ) : null}
                <option value="__custom__">Inna nazwa gałęzi…</option>
              </select>
            ) : null}
            <input
              type="text"
              className="tl-input tl-input--mono"
              style={{ flex: "1 1 180px", maxWidth: 260 }}
              aria-label="Nazwa gałęzi zdalnej"
              placeholder="np. feat/fem-gpu-demag"
              value={value.refName}
              onChange={(e) => onChange({ ...value, refName: e.target.value })}
              data-testid="target-branch-input"
            />
          </div>
        ) : value.kind === "commit_sha" ? (
          <div className="tl-revision-inputs">
            <GitCommitHorizontal size={13} aria-hidden="true" />
            <input
              type="text"
              className="tl-input tl-input--mono"
              style={{
                flex: "1 1 320px",
                maxWidth: 400,
                borderColor: shaInvalid ? "var(--fm-danger)" : undefined,
              }}
              aria-label="Pełny 40-znakowy skrót commita Git (SHA)"
              aria-invalid={shaInvalid || undefined}
              placeholder="Pełny 40-znakowy SHA (np. 8e77f2f5c...)"
              value={value.commitSha}
              onChange={(e) => onChange({ ...value, commitSha: e.target.value })}
              data-testid="target-sha-input"
            />
            {shaInvalid ? (
              <span className="tl-pill tl-pill--danger">Wymagane 40 znaków hex (SHA-1)</span>
            ) : isValidCommitSha(value.commitSha) ? (
              <span className="tl-pill tl-pill--ok">Poprawny SHA</span>
            ) : null}
          </div>
        ) : (
          <div className="tl-revision-inputs">
            <Server size={13} aria-hidden="true" />
            <select
              className="tl-select tl-input--mono"
              style={{ flex: "0 1 210px" }}
              aria-label="Wybierz stację roboczą (node)"
              data-testid="target-node-select"
              value={activeNodeId}
              onChange={(e) => {
                const nextNode = e.target.value;
                const firstCo = props.checkouts.find(c => (c.node_id ?? "") === nextNode);
                onChange({
                  ...value,
                  nodeId: nextNode,
                  checkoutId: firstCo?.checkout_id ?? "",
                });
              }}
            >
              {!availableNodes.has(activeNodeId) && (
                <option value={activeNodeId}>{activeNodeId ? activeNodeId + " · niedostępna" : "Wybierz stację"}</option>
              )}
              {Array.from(availableNodes, ([id, label]) => <option key={id} value={id}>{label}</option>)}
            </select>

            <FolderGit2 size={13} aria-hidden="true" />
            <select
              className="tl-select tl-input--mono"
              style={{ flex: "1 1 220px", maxWidth: 320 }}
              aria-label="Wybierz lokalny checkout / worktree"
              data-testid="card-checkout-select"
              value={value.checkoutId}
              onChange={(e) => onChange({ ...value, checkoutId: e.target.value })}
            >
              {!selectedCheckoutObj && <option value={value.checkoutId}>{value.checkoutId
                ? value.checkoutId + " · niedostępna" : "Brak dostępnych kopii"}</option>}
              {nodeCheckouts.map(c => (
                <option key={c.checkout_id} value={c.checkout_id}>
                  {c.checkout_id} · {c.branch} ({shortSha(c.commit_sha)}{c.dirty ? " · lokalne zmiany" : ""})
                </option>
              ))}
            </select>

            {selectedCheckoutObj?.dirty ? (
              <span
                className="tl-pill tl-pill--warn"
                title="Worktree zawiera lokalne niezatwierdzone zmiany — wynik otrzyma etykietę DIRTY i nie trafi do wspólnego cache commitów."
                data-testid="target-worktree-dirty-badge"
              >
                <AlertTriangle size={11} aria-hidden="true" />
                Lokalne zmiany
              </span>
            ) : null}
          </div>
        )}
      </div>

      {issue && !shaInvalid && <p className="tl-field-error" role="status">{issue}</p>}

      {targetReadiness.status !== "unknown" && (
        <div className="tl-revision-readiness" data-testid="target-revision-readiness">
          <BuildReadinessPill readiness={targetReadiness} showEstimate />
          <span className="tl-revision-readiness__detail">{targetReadiness.detailLabel}</span>
        </div>
      )}

      {!readOnly && readyBuilds.length > 0 && (
        <div className="tl-ready-builds" data-testid="target-ready-builds-strip">
          <span className="tl-ready-builds__label">Gotowe buildy (1 klik):</span>
          <div className="tl-ready-builds__list" role="group" aria-label="Wybierz już zbudowaną wersję Fullmaga">
            {readyBuilds.slice(0, 5).map((item) => {
              const selected =
                value.kind === "commit_sha" &&
                value.commitSha.trim().toLowerCase() === item.commit_sha;
              const isWarm = item.readiness === "warm_slot";
              return (
                <button
                  key={item.key}
                  type="button"
                  className={`tl-ready-build-chip ${isWarm ? "tl-ready-build-chip--warm" : "tl-ready-build-chip--cached"}`}
                  aria-pressed={selected}
                  data-testid={`ready-build-chip-${shortSha(item.commit_sha)}`}
                  title={`${item.commit_sha}${item.commit_title ? ` — ${item.commit_title}` : ""}${item.size_bytes ? ` (${formatBytesCompact(item.size_bytes)})` : ""}`}
                  onClick={() =>
                    onChange({
                      ...value,
                      kind: "commit_sha",
                      commitSha: item.commit_sha,
                    })
                  }
                >
                  {isWarm ? <Zap size={12} aria-hidden="true" /> : <PackageCheck size={12} aria-hidden="true" />}
                  <code>{shortSha(item.commit_sha)}</code>
                  <span className="tl-ready-build-chip__meta">
                    {item.matched_refs[0] ? `${item.matched_refs[0]} · ` : ""}
                    {isWarm ? (item.frontend_ready ? "Rozgrzany (UI)" : "Rozgrzany") : "W cache"}
                  </span>
                </button>
              );
            })}
          </div>
        </div>
      )}

      {/* Execution environment, solver lane, provision mode & force_rerun */}
      {(!readOnly || !props.hideExecutionControls) && <div className="tl-revision-bar__exec-row">
        {!props.hideExecutionControls && props.environments && props.onSelectEnvironment ? (
          <label className="tl-inline-control">
            <span>Środowisko:</span>
            <select
              className="tl-select"
              aria-label="Wybierz środowisko uruchomienia"
              data-testid="card-env-select"
              value={props.selectedEnvironmentId ?? ""}
              onChange={(e) => props.onSelectEnvironment?.(e.target.value)}
            >
              {filteredEnvs.map((e) => (
                <option key={e.environment_id} value={e.environment_id}>
                  {e.name}
                </option>
              ))}
            </select>
          </label>
        ) : null}

        {!props.hideExecutionControls && props.showLaneSelector ? (
          <label className="tl-inline-control">
            <Cpu size={12} aria-hidden="true" />
            <span>Tor:</span>
            <select
              className="tl-select tl-input--mono"
              style={{ width: 132 }}
              aria-label="Wybierz tor obliczeniowy FDM/FEM CPU/GPU"
              data-testid="target-lane-select"
              value={value.requestedLane}
              onChange={(e) =>
                onChange({ ...value, requestedLane: e.target.value as ExecutionLane | "" })
              }
            >
              <option value="">Domyślny scenariusza</option>
              <option value="fdm_cpu">FDM CPU</option>
              <option value="fdm_gpu">FDM GPU</option>
              <option value="fem_cpu">FEM CPU</option>
              <option value="fem_gpu">FEM GPU</option>
              <option value="auto">Automatyczny</option>
            </select>
          </label>
        ) : null}

        {!readOnly && !props.hideExecutionControls && usesFullmagProvision && props.onSelectProvisionMode ? (
          <label className="tl-inline-control">
            <span>Kontener:</span>
            <select
              className="tl-select"
              style={{ width: 155 }}
              aria-label="Tryb przygotowania kontenera Fullmag"
              value={props.provisionMode ?? "reuse_or_build"}
              onChange={(e) =>
                props.onSelectProvisionMode?.(
                  e.target.value as "reuse_or_build" | "rebuild",
                )
              }
            >
              <option value="reuse_or_build">Użyj lub zbuduj</option>
              <option value="rebuild">Zawsze uruchom up</option>
            </select>
          </label>
        ) : null}

        {!readOnly && <label className="tl-inline-checkbox">
          <input
            type="checkbox"
            checked={value.forceRerun}
            onChange={(e) => onChange({ ...value, forceRerun: e.target.checked })}
            data-testid="target-force-rerun-checkbox"
          />
          <span>Wymuś ponowne wykonanie (pomiń cache)</span>
        </label>}
      </div>}
    </div>
  );
}
