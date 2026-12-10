import { CheckCircle2, Cpu, GitBranch, RefreshCw, Server } from "lucide-react";

import type {
  EnvironmentRecord,
  ProvisionerCheckoutInfo,
  RunnerNodeRecord,
  WorkerRegistrationRecord,
} from "@testlab/contracts";

export interface EnvironmentsViewProps {
  readonly environments: readonly EnvironmentRecord[];
  readonly workers: readonly WorkerRegistrationRecord[];
  readonly nodes?: readonly RunnerNodeRecord[];
  readonly provisionerAvailable: boolean;
  readonly provisionerReason?: string;
  readonly checkouts: readonly ProvisionerCheckoutInfo[];
  readonly selectedCheckout: string;
  readonly onSelectCheckout: (checkoutId: string, nodeId?: string | null) => void;
  readonly onSelectEnvironment: (envId: string) => void;
  readonly onRefresh: () => void;
}

export function EnvironmentsView(props: EnvironmentsViewProps) {
  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 14 }} data-testid="environments-view">
      {/* Fullmag Checkout Provisioner Panel */}
      <div className="tl-surface-card">
        <div className="tl-surface-card__header">
          <div>
            <h2 className="tl-surface-card__title">
              <GitBranch size={15} style={{ verticalAlign: "-2px", marginRight: 6 }} aria-hidden="true" />
              Checkouty Fullmag i automatyczne budowanie kontenerów (Docker DEV)
            </h2>
            <p className="tl-surface-card__subtitle">
              Hostowy provisioner uruchamia wyłącznie autoryzowany launcher Fullmaga (<code>scripts/docker_dev.py</code>) w przypisanej grupie Compose checkoutu (<code>fullmag-master</code> lub <code>fullmag-worktree-&lt;id&gt;</code>), bez udostępniania <code>docker.sock</code> skryptom testowym.
            </p>
          </div>
          <button
            type="button"
            className="fm-button fm-button--secondary"
            style={{ paddingInline: 10, fontSize: 12 }}
            onClick={props.onRefresh}
          >
            <RefreshCw size={12} aria-hidden="true" />
            <span>Odśwież</span>
          </button>
        </div>

        {props.nodes && props.nodes.length > 0 ? (
          <div style={{ marginBottom: 14 }}>
            <h4 className="tl-section-kicker">Stacje robocze provisionera ({props.nodes.length})</h4>
            <table className="tl-table">
              <thead>
                <tr>
                  <th scope="col">Stacja (node_id)</th>
                  <th scope="col">Status</th>
                  <th scope="col">GPU</th>
                  <th scope="col">Checkouty</th>
                  <th scope="col">Repozytorium</th>
                </tr>
              </thead>
              <tbody>
                {props.nodes.map((node) => (
                  <tr key={node.node_id}>
                    <td>
                      <strong>{node.display_name}</strong>
                      <div style={{ fontSize: 11, fontFamily: "var(--fm-font-mono)", color: "var(--fm-text-muted)" }}>
                        {node.node_id}
                      </div>
                    </td>
                    <td>
                      <span className={`tl-pill ${node.status === "online" ? "tl-pill--ok" : "tl-pill--warn"}`}>
                        {node.status}
                      </span>
                    </td>
                    <td>
                      {node.gpu_devices && node.gpu_devices.length > 0 ? (
                        <div style={{ display: "flex", flexDirection: "column", gap: 3 }}>
                          {node.gpu_devices.map((gpu) => (
                            <div key={gpu.uuid} style={{ fontSize: 11 }}>
                              <span className="tl-pill tl-pill--solver">
                                <Cpu size={11} aria-hidden="true" />
                                {gpu.model}
                                {gpu.vram_total_mb ? ` (${Math.round(gpu.vram_total_mb / 1024)} GiB)` : ""}
                              </span>{" "}
                              <code style={{ fontSize: 10, color: "var(--fm-text-muted)" }}>{gpu.uuid}</code>
                            </div>
                          ))}
                        </div>
                      ) : node.gpu_available ? (
                        <span className="tl-pill tl-pill--solver">
                          <Cpu size={11} aria-hidden="true" />
                          {node.gpu_label ?? "CUDA GPU"}
                        </span>
                      ) : (
                        <span className="tl-pill">CPU</span>
                      )}
                    </td>
                    <td>{node.checkouts.length}</td>
                    <td style={{ fontFamily: "var(--fm-font-mono)", fontSize: 11 }}>
                      {node.main_repo ?? "—"}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        ) : null}

        {!props.provisionerAvailable ? (
          <div className="tl-alert tl-alert--warn">
            <strong>Provisioner Fullmaga niepodłączony:</strong>{" "}
            {props.provisionerReason ?? "Uruchom hostowy mostek provisionera, aby budować checkouty Fullmaga z portalu."}
          </div>
        ) : props.checkouts.length === 0 ? (
          <p style={{ margin: 0, fontSize: 12, color: "var(--fm-text-muted)" }}>
            Brak wykrytych zarejestrowanych checkoutów Git.
          </p>
        ) : (
          <table className="tl-table">
            <thead>
              <tr>
                <th>Checkout</th>
                <th>Branch / Commit</th>
                <th>Grupa Compose</th>
                <th>Stan kontenera</th>
                <th>Wybór do RUN</th>
              </tr>
            </thead>
            <tbody>
              {props.checkouts.map((co) => {
                const selected = props.selectedCheckout === co.checkout_id;
                return (
                  <tr key={`${co.node_id ?? "local"}:${co.checkout_id}`}>
                    <td>
                      <strong>{co.label}</strong>
                      {co.node_id ? (
                        <span className="tl-pill tl-pill--mono" style={{ marginLeft: 6 }}>
                          {co.node_id}
                        </span>
                      ) : null}
                      {co.dirty ? (
                        <span className="tl-pill tl-pill--warn" style={{ marginLeft: 6 }}>
                          DIRTY
                        </span>
                      ) : null}
                      <div style={{ fontSize: 11, fontFamily: "var(--fm-font-mono)", color: "var(--fm-text-muted)" }}>
                        {co.path}
                      </div>
                    </td>
                    <td style={{ fontFamily: "var(--fm-font-mono)", fontSize: 11 }}>
                      {co.branch} · {co.commit_sha.slice(0, 10)}
                    </td>
                    <td><code>{co.compose_project}</code></td>
                    <td>
                      <span className={`tl-pill ${co.healthy ? "tl-pill--ok" : co.running ? "tl-pill--warn" : ""}`}>
                        {co.healthy
                          ? `Online (port ${co.frontend_port ?? "—"})`
                          : co.running
                            ? "Uruchomiony (niestabilny)"
                            : "Zatrzymany (zbuduje przy RUN)"}
                      </span>
                    </td>
                    <td>
                      <button
                        type="button"
                        className={`fm-button ${selected ? "fm-button--primary" : "fm-button--secondary"}`}
                        style={{ minHeight: 26, paddingInline: 10, fontSize: 11 }}
                        onClick={() => {
                          props.onSelectCheckout(co.checkout_id, co.node_id ?? null);
                          props.onSelectEnvironment("env-fullmag-ui");
                        }}
                      >
                        {selected ? <CheckCircle2 size={12} aria-hidden="true" /> : null}
                        <span>{selected ? "Wybrany" : "Użyj do RUN"}</span>
                      </button>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        )}
      </div>

      {/* Environments & Workers */}
      <div className="tl-surface-card">
        <h3 className="tl-surface-card__title" style={{ marginBottom: 10 }}>
          <Server size={14} style={{ verticalAlign: "-2px", marginRight: 6 }} aria-hidden="true" />
          Zarejestrowane środowiska ({props.environments.length})
        </h3>
        <table className="tl-table" style={{ marginBottom: 14 }}>
          <thead>
            <tr>
              <th>ID</th>
              <th>Nazwa</th>
              <th>Tryby</th>
              <th>Możliwości</th>
              <th>Zasoby</th>
            </tr>
          </thead>
          <tbody>
            {props.environments.map((env) => (
              <tr key={env.environment_id}>
                <td><code>{env.environment_id}</code></td>
                <td>{env.name}</td>
                <td>{env.supported_modes.join(", ")}</td>
                <td style={{ fontFamily: "var(--fm-font-mono)", fontSize: 11 }}>
                  {env.capabilities.join(", ")}
                </td>
                <td style={{ fontSize: 11 }}>
                  {env.hardware_profile.cpu_cores} CPU · {env.hardware_profile.ram_gib} GiB
                  {env.hardware_profile.gpu_available ? ` · GPU (${env.hardware_profile.gpu_label ?? "CUDA"})` : ""}
                </td>
              </tr>
            ))}
          </tbody>
        </table>

        <h4 className="tl-section-kicker">Wykonawcy ({props.workers.length})</h4>
        <table className="tl-table">
          <thead>
            <tr>
              <th>Worker ID</th>
              <th>Typ</th>
              <th>Host / Widoczne GPU</th>
              <th>Środowiska</th>
              <th>Status</th>
            </tr>
          </thead>
          <tbody>
            {props.workers.map((w) => (
              <tr key={w.worker_id}>
                <td><code>{w.worker_id}</code></td>
                <td><code>{w.worker_type}</code></td>
                <td style={{ fontSize: 11 }}>
                  <div className="tl-mono">{w.node_id ?? "—"}</div>
                  {w.gpu_devices && w.gpu_devices.length > 0 ? (
                    <div style={{ display: "flex", flexDirection: "column", gap: 2, marginTop: 2 }}>
                      {w.gpu_devices.map((gpu) => (
                        <div key={gpu.uuid} style={{ fontSize: 10, fontFamily: "var(--fm-font-mono)", color: "var(--fm-text-muted)" }}>
                          {gpu.model} · {gpu.uuid}
                        </div>
                      ))}
                    </div>
                  ) : w.gpu_devices && w.gpu_devices.length === 0 ? (
                    <div style={{ fontSize: 10, color: "var(--fm-text-muted)" }}>0 widocznych GPU</div>
                  ) : null}
                </td>
                <td style={{ fontFamily: "var(--fm-font-mono)", fontSize: 11 }}>
                  {w.environment_ids.join(", ") || "wszystkie"}
                </td>
                <td>
                  <span className={`tl-pill ${w.status === "online" || w.status === "busy" ? "tl-pill--ok" : "tl-pill--danger"}`}>
                    {w.status}
                  </span>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </div>
  );
}
