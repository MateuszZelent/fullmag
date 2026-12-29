import {
  Check,
  CircuitBoard,
  Cpu,
  FolderGit2,
  HardDrive,
  Monitor,
  PackageCheck,
  RefreshCw,
  Server,
  ShieldCheck,
  Trash2,
} from "lucide-react";
import { useId, useMemo, useState } from "react";
import type {
  EnvironmentRecord,
  GpuDeviceDescriptor,
  NodeBuildInventorySnapshot,
  ProvisionerCheckoutInfo,
  ProvisionSlotRecord,
  RunnerNodeRecord,
  WorkerRegistrationRecord,
} from "@testlab/contracts";
import type { RemoteStatusResponse } from "../api/client";
import {
  buildRowReadinessInfo,
  buildUnifiedBuiltVersions,
  formatBytesCompact,
  type UnifiedBuiltVersionRow,
} from "../model/buildReadiness";
import { formatUtcDateTime, shortSha } from "../model/v2Helpers";
import { BuildReadinessPill } from "./BuildReadinessPill";
import { ConfirmDialog } from "./ConfirmDialog";

export interface EnvironmentsViewProps {
  readonly environments: readonly EnvironmentRecord[];
  readonly workers: readonly WorkerRegistrationRecord[];
  readonly workersReady: boolean;
  readonly nodes: readonly RunnerNodeRecord[];
  readonly provisionerAvailable: boolean;
  readonly provisionerReason?: string;
  readonly checkouts: readonly ProvisionerCheckoutInfo[];
  readonly provisionSlots?: readonly ProvisionSlotRecord[];
  readonly buildInventories?: readonly NodeBuildInventorySnapshot[];
  readonly remoteStatus?: RemoteStatusResponse | null;
  readonly activeTargetCommitSha?: string | null;
  readonly canAdmin?: boolean;
  readonly cleaningNodeId?: string | null;
  readonly evictingSlotKey?: string | null;
  readonly resettingHistory?: boolean;
  readonly selectedNode: string;
  readonly selectedCheckout: string | null;
  readonly selectedEnvironment: string;
  readonly onSelectCheckout: (checkoutId: string, nodeId: string) => void;
  readonly onSelectEnvironment: (envId: string) => void;
  readonly onSelectBuiltCommit?: (commitSha: string) => void;
  readonly onEvictSlot?: (slotId: string, nodeId: string) => void;
  readonly onCleanupBuildCache?: (nodeId: string) => void;
  readonly onResetExecutionHistory?: () => void;
  readonly onRefresh: () => void;
}

const states = {
  online: ["ok", "Online"],
  busy: ["solver", "W trakcie pracy"],
  offline: ["danger", "Offline"],
  degraded: ["warn", "Ograniczona dostępność"],
} as const;

const SLOT_STATE_LABELS: Record<ProvisionSlotRecord["state"], string> = {
  empty: "Wolny",
  preparing: "Budowanie / start",
  warm_idle: "Rozgrzany (gotowy)",
  promoting_frontend: "Dogrzewanie UI",
  leased: "Zajęty przez próbę",
  resetting: "Resetowanie",
  evicting: "Zwalnianie",
  quarantined_blocked: "Zablokowany",
};

const CLEANUP_STATUS_LABELS = {
  succeeded: "Zakończono pomyślnie",
  partial: "Częściowo (z ostrzeżeniami)",
  deferred_busy: "Odłożono (trwa równoległy build)",
  failed: "Błąd sprzątania",
} as const;

function Availability({ status }: { status: keyof typeof states }) {
  const [tone, label] = states[status];
  return <span className={"tl-pill tl-pill--" + tone}>{label}</span>;
}

function Devices({ devices }: { devices: readonly GpuDeviceDescriptor[] }) {
  return (
    <ul className="tl-hardware">
      {devices.map((gpu) => (
        <li key={gpu.uuid}>
          {gpu.model}
          {gpu.vram_total_mb
            ? " · " + (gpu.vram_total_mb / 1024).toLocaleString("pl-PL", { maximumFractionDigits: 1 }) + " GiB"
            : ""}
          <code>{gpu.uuid}</code>
        </li>
      ))}
    </ul>
  );
}

function Environment({
  env,
  selected,
  choose,
}: {
  env: EnvironmentRecord;
  selected: boolean;
  choose: () => void;
}) {
  const hardware = env.hardware_profile;
  return (
    <li className="tl-resource" data-selected={selected || undefined}>
      <div className="tl-resource-heading">
        <h3>{env.name}</h3>
        <Availability status={env.status} />
      </div>
      <code>{env.environment_id}</code>
      <div className="tl-resource-facts">
        <span>
          <Cpu size={15} aria-hidden="true" />
          {hardware.cpu_cores} CPU
        </span>
        <span>{hardware.ram_gib} GiB RAM</span>
        {hardware.gpu_available && (
          <span>
            <CircuitBoard size={15} aria-hidden="true" />
            {hardware.gpu_label || "GPU"}
          </span>
        )}
      </div>
      <p>
        {env.supported_modes
          .map((mode) => (mode === "ui" ? "Interfejs" : "Obliczenia bez interfejsu"))
          .join(" · ")}
      </p>
      <div className="tl-resource-actions">
        <details>
          <summary>Konfiguracja</summary>
          <dl>
            <dt>Cel</dt>
            <dd>
              <code>{env.target_key}</code>
            </dd>
            <dt>Profil</dt>
            <dd>
              <code>{env.default_profile}</code>
            </dd>
            <dt>Możliwości</dt>
            <dd>{env.capabilities.join(", ") || "Brak danych"}</dd>
          </dl>
        </details>
        <button
          type="button"
          className="fm-button fm-button--secondary"
          aria-pressed={selected}
          aria-label={"Wybierz środowisko " + env.name}
          onClick={choose}
          disabled={!selected && env.status === "offline"}
        >
          {selected && <Check size={15} aria-hidden="true" />}
          {selected ? "Wybrano" : "Wybierz"}
        </button>
      </div>
    </li>
  );
}

export function EnvironmentsView(props: EnvironmentsViewProps) {
  const {
    environments,
    workers,
    nodes,
    checkouts,
    provisionerAvailable,
    provisionSlots = [],
    buildInventories = [],
    remoteStatus = null,
    activeTargetCommitSha = null,
    canAdmin = false,
  } = props;

  const buildsCaptionId = useId();
  const [confirmCleanupNode, setConfirmCleanupNode] = useState<string | null>(null);
  const [confirmEvict, setConfirmEvict] = useState<{ slotId: string; nodeId: string } | null>(null);
  const [confirmResetHistory, setConfirmResetHistory] = useState(false);

  const builtRows: readonly UnifiedBuiltVersionRow[] = useMemo(
    () => buildUnifiedBuiltVersions(provisionSlots, buildInventories, remoteStatus),
    [provisionSlots, buildInventories, remoteStatus],
  );

  const primaryInventory = buildInventories[0] ?? null;
  const cleanupNodeId =
    primaryInventory?.node_id ??
    nodes.find((n) => n.status === "online")?.node_id ??
    provisionSlots[0]?.node_id ??
    null;

  const normalizedActiveSha = activeTargetCommitSha?.trim().toLowerCase() ?? null;

  return (
    <div className="tl-resources" data-testid="environments-view">
      <header className="tl-resources-head">
        <div>
          <h1>Środowiska</h1>
          <p>Wybierz środowisko, zbudowaną wersję Fullmaga lub lokalne źródła do kolejnego uruchomienia.</p>
        </div>
        <div className="tl-builds-row-actions">
          {canAdmin && props.onResetExecutionHistory ? (
            <button
              type="button"
              className="fm-button fm-button--secondary"
              disabled={Boolean(props.resettingHistory)}
              data-testid="reset-execution-history-btn"
              onClick={() => setConfirmResetHistory(true)}
            >
              <Trash2 size={14} aria-hidden="true" />
              {props.resettingHistory ? "Czyszczenie bazy…" : "Wyczyść historię bazy"}
            </button>
          ) : null}
          <button type="button" className="fm-button fm-button--secondary" onClick={props.onRefresh}>
            <RefreshCw size={15} aria-hidden="true" /> Odśwież
          </button>
        </div>
      </header>

      <section data-testid="built-versions-section">
        <div className="tl-builds-section-head">
          <h2>
            <PackageCheck size={17} aria-hidden="true" /> Zbudowane wersje Fullmaga i pamięć podręczna (
            {builtRows.length})
          </h2>
          {canAdmin && buildInventories.length === 0 && cleanupNodeId && props.onCleanupBuildCache ? (
            <button
              type="button"
              className="fm-button fm-button--secondary"
              disabled={props.cleaningNodeId === cleanupNodeId}
              data-testid="cleanup-build-cache-btn"
              onClick={() => setConfirmCleanupNode(cleanupNodeId)}
            >
              <Trash2 size={14} aria-hidden="true" />
              {props.cleaningNodeId === cleanupNodeId ? "Sprzątanie…" : "Posprzątaj cache teraz"}
            </button>
          ) : null}
        </div>

        {buildInventories.length > 0 && (
          <div className="tl-builds-metrics" data-testid="builds-storage-summary">
            {buildInventories.map((inv, invIndex) => {
              const pkgCount = inv.packages.length;
              const maxVersions = inv.max_built_versions || 3;
              const overQuota = pkgCount > maxVersions;
              const isCleaningThisNode = props.cleaningNodeId === inv.node_id;
              return (
                <div className="tl-builds-node-bar" key={inv.node_id}>
                  <div className="tl-builds-node-bar__facts">
                    <span className="tl-pill tl-pill--mono">Stacja: {inv.node_id}</span>
                    {inv.free_disk_bytes !== null && (
                      <span className="tl-builds-metric-chip">
                        <HardDrive size={13} aria-hidden="true" />
                        {formatBytesCompact(inv.free_disk_bytes)} wolne
                        {inv.disk_used_pct !== null ? ` (${inv.disk_used_pct}% zajęte)` : ""}
                      </span>
                    )}
                    <span
                      className={`tl-pill ${overQuota ? "tl-pill--warn" : "tl-pill--ok"}`}
                      data-testid="builds-retention-counter"
                    >
                      Pakiety w cache: {pkgCount} / {maxVersions} (max {maxVersions})
                    </span>
                    {inv.active_cuda_architectures && (
                      <span className="tl-pill tl-pill--mono">
                        CUDA stacji: {inv.active_cuda_architectures}
                      </span>
                    )}
                    {canAdmin && props.onCleanupBuildCache ? (
                      <button
                        type="button"
                        className="fm-button fm-button--secondary fm-button--sm"
                        style={{ marginLeft: "auto" }}
                        disabled={isCleaningThisNode}
                        data-testid={
                          invIndex === 0
                            ? "cleanup-build-cache-btn"
                            : `cleanup-build-cache-btn-${inv.node_id}`
                        }
                        onClick={() => setConfirmCleanupNode(inv.node_id)}
                      >
                        <Trash2 size={13} aria-hidden="true" />
                        {isCleaningThisNode
                          ? "Sprzątanie…"
                          : buildInventories.length > 1
                            ? `Posprzątaj cache (${inv.node_id})`
                            : "Posprzątaj cache teraz"}
                      </button>
                    ) : null}
                  </div>

                  {inv.shared_volumes.length > 0 && (
                    <div className="tl-builds-shared-vols" aria-label="Chronione współdzielone fragmenty buildów">
                      <span className="tl-builds-shared-vols__label">
                        <ShieldCheck size={13} aria-hidden="true" /> Chronione współdzielone cache:
                      </span>
                      {inv.shared_volumes.map((vol) => (
                        <span
                          key={vol.role}
                          className={`tl-pill ${vol.present ? "tl-pill--ok" : "tl-pill--warn"}`}
                          title={vol.volume_name}
                        >
                          {vol.role === "cargo"
                            ? "Cargo"
                            : vol.role === "pnpm"
                              ? "pnpm"
                              : `Packages (${vol.retained_entries ?? pkgCount}/${vol.max_entries ?? maxVersions})`}
                          {vol.present ? " · OK" : " · brak"}
                        </span>
                      ))}
                    </div>
                  )}

                  {inv.last_cleanup && (
                    <p className="tl-builds-cleanup-line" data-testid="builds-last-cleanup-summary">
                      Ostatnie sprzątanie ({inv.last_cleanup.trigger === "manual" ? "ręczne" : "automatyczne po buildzie"}
                      , {formatUtcDateTime(inv.last_cleanup.ran_at)}):{" "}
                      <strong>{CLEANUP_STATUS_LABELS[inv.last_cleanup.status]}</strong> · zachowano{" "}
                      {inv.last_cleanup.kept_built_versions}/{inv.last_cleanup.max_built_versions} wersji, usunięto{" "}
                      {inv.last_cleanup.evicted_package_keys.length} pakietów i{" "}
                      {inv.last_cleanup.removed_slot_images.length + inv.last_cleanup.removed_dev_tags.length} starych
                      obrazów.
                    </p>
                  )}
                </div>
              );
            })}
          </div>
        )}

        {builtRows.length === 0 ? (
          <p className="tl-builds-empty">
            Brak zbudowanych wersji Fullmaga na podłączonych stacjach. Pierwsze uruchomienie zbuduje wybrany commit i
            automatycznie zapisze go w pamięci podręcznej (limit: 3 wersje na dysku).
          </p>
        ) : (
          <div
            className="tl-table-region tl-builds-table-wrap"
            role="region"
            aria-labelledby={buildsCaptionId}
            tabIndex={0}
          >
            <table className="tl-table tl-builds-table" data-testid="built-versions-table">
              <caption id={buildsCaptionId} className="tl-sr-only">
                Lista zbudowanych wersji Fullmaga na stacjach roboczych
              </caption>
              <thead>
                <tr>
                  <th scope="col">Wersja (SHA)</th>
                  <th scope="col">Gotowość</th>
                  <th scope="col">Profil i rozmiar</th>
                  <th scope="col">Zbudowano</th>
                  <th scope="col">Stacja</th>
                  <th scope="col">Akcje</th>
                </tr>
              </thead>
              <tbody>
                {builtRows.map((row) => {
                  const readiness = buildRowReadinessInfo(row);
                  const isActiveTarget = normalizedActiveSha === row.commit_sha;
                  const evictKey = row.warm_idle_slot_id
                    ? `${row.node_id}:${row.warm_idle_slot_id}`
                    : null;
                  return (
                    <tr
                      key={row.key}
                      data-testid={`built-version-row-${shortSha(row.commit_sha)}`}
                      data-readiness={row.readiness}
                    >
                      <th scope="row" data-label="Wersja (SHA)">
                        <div className="tl-builds-ver-cell">
                          <div className="tl-builds-ver-cell__top">
                            <code>{shortSha(row.commit_sha)}</code>
                            {row.matched_refs.map((ref) => (
                              <span key={ref} className="tl-pill tl-pill--mono">
                                {ref}
                              </span>
                            ))}
                            {row.source_dirty && <span className="tl-pill tl-pill--warn">dirty</span>}
                          </div>
                          {row.commit_title && (
                            <span className="tl-builds-ver-cell__title" title={row.commit_title}>
                              {row.commit_title}
                            </span>
                          )}
                        </div>
                      </th>
                      <td data-label="Gotowość">
                        <div className="tl-builds-ready-cell">
                          <BuildReadinessPill readiness={readiness} compact showEstimate />
                          {row.slot_ids.length > 0 && (
                            <span className="tl-builds-submeta">
                              {row.slot_ids.join(", ")}
                              {row.frontend_ready ? " · UI gotowe" : " · bez UI"}
                            </span>
                          )}
                        </div>
                      </td>
                      <td data-label="Profil i rozmiar">
                        <div className="tl-builds-profile-cell">
                          <code>{row.cuda_architectures ?? row.build_mode ?? "—"}</code>
                          <span className="tl-builds-submeta">{formatBytesCompact(row.size_bytes)}</span>
                        </div>
                      </td>
                      <td data-label="Zbudowano">{formatUtcDateTime(row.built_at)}</td>
                      <td data-label="Stacja">
                        <code>{row.node_id}</code>
                      </td>
                      <td data-label="Akcje">
                        <div className="tl-builds-row-actions">
                          {props.onSelectBuiltCommit && (
                            <button
                              type="button"
                              className="fm-button fm-button--secondary"
                              aria-pressed={isActiveTarget}
                              aria-label={`Użyj wersji ${shortSha(row.commit_sha)} jako celu`}
                              data-testid={`use-built-sha-${shortSha(row.commit_sha)}`}
                              onClick={() => props.onSelectBuiltCommit?.(row.commit_sha)}
                            >
                              {isActiveTarget && <Check size={14} aria-hidden="true" />}
                              {isActiveTarget ? "Wybrany cel" : "Użyj jako cel"}
                            </button>
                          )}
                          {canAdmin && row.warm_idle_slot_id && props.onEvictSlot && (
                            <button
                              type="button"
                              className="fm-button fm-button--ghost"
                              disabled={props.evictingSlotKey === evictKey}
                              aria-label={`Zwolnij slot ${row.warm_idle_slot_id} na stacji ${row.node_id}`}
                              data-testid={`evict-slot-${row.warm_idle_slot_id}`}
                              onClick={() =>
                                setConfirmEvict({ slotId: row.warm_idle_slot_id!, nodeId: row.node_id })
                              }
                            >
                              <Trash2 size={13} aria-hidden="true" />
                              {props.evictingSlotKey === evictKey ? "Zwalnianie…" : "Zwolnij slot"}
                            </button>
                          )}
                        </div>
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        )}

        {(provisionSlots.length > 0 || buildInventories.some((i) => i.last_cleanup)) && (
          <details className="tl-builds-details">
            <summary>Szczegóły puli slotów ({provisionSlots.length}) i raport sprzątania</summary>
            {provisionSlots.length > 0 && (
              <div className="tl-builds-slot-list">
                {provisionSlots.map((slot) => (
                  <div className="tl-builds-slot-item" key={`${slot.node_id}:${slot.slot_id}`}>
                    <code>
                      {slot.node_id} / {slot.slot_id}
                    </code>
                    <span className="tl-pill">{SLOT_STATE_LABELS[slot.state]}</span>
                    {slot.current_commit_sha && <code>{shortSha(slot.current_commit_sha)}</code>}
                    <span>{slot.frontend_ready ? "UI gotowe" : "bez UI"}</span>
                    {slot.block_reason && <span className="tl-field-error">{slot.block_reason}</span>}
                  </div>
                ))}
              </div>
            )}
            {buildInventories.map((inv) =>
              inv.last_cleanup ? (
                <div className="tl-builds-cleanup-detail" key={`clean-${inv.node_id}`}>
                  <p>
                    <strong>{inv.node_id}</strong> — sprzątanie z {formatUtcDateTime(inv.last_cleanup.ran_at)} (
                    {CLEANUP_STATUS_LABELS[inv.last_cleanup.status]}):
                  </p>
                  {inv.last_cleanup.buildkit_summary && (
                    <pre className="tl-code-block">{inv.last_cleanup.buildkit_summary}</pre>
                  )}
                  {inv.last_cleanup.errors.length > 0 && (
                    <ul>
                      {inv.last_cleanup.errors.map((err, idx) => (
                        <li key={idx} className="tl-field-error">
                          {err}
                        </li>
                      ))}
                    </ul>
                  )}
                </div>
              ) : null,
            )}
          </details>
        )}
      </section>

      <section>
        <h2>
          <Server size={17} aria-hidden="true" /> Środowiska wykonawcze ({environments.length})
        </h2>
        {environments.length ? (
          <ul className="tl-resource-grid">
            {environments.map((env) => (
              <Environment
                key={env.environment_id}
                env={env}
                selected={props.selectedEnvironment === env.environment_id}
                choose={() => props.onSelectEnvironment(env.environment_id)}
              />
            ))}
          </ul>
        ) : (
          <p>Brak zarejestrowanych środowisk.</p>
        )}
      </section>

      <section>
        <h2>
          <FolderGit2 size={17} aria-hidden="true" /> Lokalne źródła Fullmaga ({checkouts.length})
        </h2>
        {!provisionerAvailable ? (
          <div className="tl-alert tl-alert--warn" role="status">
            <strong>Brak połączenia z usługą przygotowania źródeł.</strong>
            {props.provisionerReason && (
              <details>
                <summary>Szczegóły połączenia</summary>
                {props.provisionerReason}
              </details>
            )}
          </div>
        ) : !checkouts.length ? (
          <p>Stacje nie zgłosiły jeszcze żadnych kopii roboczych Git.</p>
        ) : (
          <ul className="tl-resource-grid">
            {checkouts.map((co) => {
              const node = co.node_id ?? "";
              const selected = props.selectedCheckout === co.checkout_id && props.selectedNode === node;
              return (
                <li
                  className="tl-resource"
                  data-selected={selected || undefined}
                  key={JSON.stringify([node, co.checkout_id])}
                >
                  <div className="tl-resource-heading">
                    <h3>{co.label}</h3>
                    <span className={"tl-pill " + (co.healthy ? "tl-pill--ok" : co.running ? "tl-pill--warn" : "")}>
                      {co.healthy ? "Gotowe" : co.running ? "Uruchomione bez potwierdzenia" : "Zatrzymane"}
                    </span>
                  </div>
                  <code>
                    {co.branch} · {co.commit_sha.slice(0, 10)}
                  </code>
                  {co.dirty && <span className="tl-pill tl-pill--warn">Lokalne zmiany</span>}
                  <dl>
                    <dt>Stacja</dt>
                    <dd>{node || "Lokalna"}</dd>
                    <dt>Ścieżka</dt>
                    <dd>
                      <code>{co.path}</code>
                    </dd>
                    <dt>Compose</dt>
                    <dd>
                      <code>{co.compose_project}</code>
                    </dd>
                    {co.frontend_port && (
                      <>
                        <dt>Port</dt>
                        <dd>{co.frontend_port}</dd>
                      </>
                    )}
                  </dl>
                  <button
                    type="button"
                    className="fm-button fm-button--secondary"
                    aria-pressed={selected}
                    aria-label={"Wybierz źródła " + co.label + " · " + (node || "lokalne")}
                    onClick={() => props.onSelectCheckout(co.checkout_id, node)}
                  >
                    {selected && <Check size={15} aria-hidden="true" />}
                    {selected ? "Wybrano" : "Wybierz źródła"}
                  </button>
                </li>
              );
            })}
          </ul>
        )}
      </section>

      <section>
        <h2>
          <Monitor size={17} aria-hidden="true" /> Stacje robocze ({nodes.length})
        </h2>
        {nodes.length ? (
          <ul className="tl-resource-grid">
            {nodes.map((node) => (
              <li className="tl-resource" key={node.node_id}>
                <div className="tl-resource-heading">
                  <h3>{node.display_name}</h3>
                  <Availability status={node.status} />
                </div>
                <code>{node.node_id}</code>
                <dl>
                  <dt>Repozytorium</dt>
                  <dd>
                    <code>{node.main_repo || "Brak danych"}</code>
                  </dd>
                  <dt>Kopie robocze</dt>
                  <dd>{node.checkouts.length}</dd>
                  <dt>GPU</dt>
                  <dd>
                    {node.gpu_devices?.length ? (
                      <Devices devices={node.gpu_devices} />
                    ) : node.gpu_available ? (
                      node.gpu_label || "Dostępne"
                    ) : (
                      "Brak"
                    )}
                  </dd>
                </dl>
              </li>
            ))}
          </ul>
        ) : (
          <p>Nie zgłosiła się jeszcze żadna stacja.</p>
        )}
      </section>

      <section>
        <h2>
          <Cpu size={17} aria-hidden="true" /> Wykonawcy {props.workersReady ? `(${workers.length})` : ""}
        </h2>
        {!props.workersReady ? (
          <p>Brak danych o wykonawcach.</p>
        ) : workers.length ? (
          <ul className="tl-resource-grid">
            {workers.map((worker) => (
              <li className="tl-resource" key={worker.worker_id}>
                <div className="tl-resource-heading">
                  <h3>{worker.worker_id}</h3>
                  <Availability status={worker.status} />
                </div>
                <code>{worker.worker_type}</code>
                <dl>
                  <dt>Stacja</dt>
                  <dd>{worker.node_id ?? "Brak danych"}</dd>
                  <dt>Środowiska</dt>
                  <dd>{worker.environment_ids.join(", ") || "Wszystkie"}</dd>
                  <dt>GPU</dt>
                  <dd>
                    {worker.gpu_devices?.length ? (
                      <Devices devices={worker.gpu_devices} />
                    ) : worker.gpu_devices ? (
                      "Brak widocznych GPU"
                    ) : (
                      "Brak danych"
                    )}
                  </dd>
                </dl>
              </li>
            ))}
          </ul>
        ) : (
          <p>Nie zarejestrowano wykonawców.</p>
        )}
      </section>

      <ConfirmDialog
        open={confirmCleanupNode !== null}
        title="Posprzątać pamięć podręczną buildów?"
        message={`Stacja '${confirmCleanupNode ?? ""}' przytnie magazyn zbudowanych wersji do maksymalnie 3 najnowszych pakietów, usunie stare tagi obrazów slotów i nadmiar BuildKit. Wspólne cache Cargo i pnpm pozostaną nienaruszone.`}
        confirmLabel="Posprzątaj teraz"
        onCancel={() => setConfirmCleanupNode(null)}
        onConfirm={() => {
          const target = confirmCleanupNode;
          setConfirmCleanupNode(null);
          if (target) props.onCleanupBuildCache?.(target);
        }}
      />

      <ConfirmDialog
        open={confirmEvict !== null}
        title={`Zwolnić rozgrzany slot ${confirmEvict?.slotId ?? ""}?`}
        message={`Kontenery slotu ${confirmEvict?.slotId ?? ""} na stacji '${confirmEvict?.nodeId ?? ""}' zostaną zatrzymane i usunięte bez naruszania zapisanego pakietu w pamięci podręcznej.`}
        confirmLabel="Zwolnij slot"
        destructive
        onCancel={() => setConfirmEvict(null)}
        onConfirm={() => {
          const target = confirmEvict;
          setConfirmEvict(null);
          if (target) props.onEvictSlot?.(target.slotId, target.nodeId);
        }}
      />

      <ConfirmDialog
        open={confirmResetHistory}
        title="Wyczyścić historię uruchomień i skompaktować bazę?"
        message="Usunie wszystkie zapisane uruchomienia, próby, logi, zdarzenia, stare diffy commitów, zadania provisionera i artefakty prób, a następnie wykona VACUUM bazy SQLite. Wszystkie scenariusze i ich wersje, konta użytkowników, tokeny API, środowiska i cache buildów pozostaną nienaruszone."
        confirmLabel="Wyczyść historię i skompaktuj"
        destructive
        onCancel={() => setConfirmResetHistory(false)}
        onConfirm={() => {
          setConfirmResetHistory(false);
          props.onResetExecutionHistory?.();
        }}
      />
    </div>
  );
}
