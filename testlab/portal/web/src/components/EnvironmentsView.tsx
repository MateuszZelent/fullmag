import { Check, CircuitBoard, Cpu, FolderGit2, Monitor, RefreshCw, Server } from "lucide-react";
import type {
  EnvironmentRecord,
  GpuDeviceDescriptor,
  ProvisionerCheckoutInfo,
  RunnerNodeRecord,
  WorkerRegistrationRecord,
} from "@testlab/contracts";

export interface EnvironmentsViewProps {
  readonly environments: readonly EnvironmentRecord[];
  readonly workers: readonly WorkerRegistrationRecord[];
  readonly workersReady: boolean;
  readonly nodes: readonly RunnerNodeRecord[];
  readonly provisionerAvailable: boolean;
  readonly provisionerReason?: string;
  readonly checkouts: readonly ProvisionerCheckoutInfo[];
  readonly selectedNode: string;
  readonly selectedCheckout: string | null;
  readonly selectedEnvironment: string;
  readonly onSelectCheckout: (checkoutId: string, nodeId: string) => void;
  readonly onSelectEnvironment: (envId: string) => void;
  readonly onRefresh: () => void;
}

const states = {
  online: ["ok", "Online"],
  busy: ["solver", "W trakcie pracy"],
  offline: ["danger", "Offline"],
  degraded: ["warn", "Ograniczona dostępność"],
} as const;

function Availability({ status }: { status: keyof typeof states }) {
  const [tone, label] = states[status];
  return <span className={"tl-pill tl-pill--" + tone}>{label}</span>;
}

function Devices({ devices }: { devices: readonly GpuDeviceDescriptor[] }) {
  return <ul className="tl-hardware">
    {devices.map(gpu => (
      <li key={gpu.uuid}>
        {gpu.model}{gpu.vram_total_mb ? " · " + (gpu.vram_total_mb / 1024).toLocaleString("pl-PL", { maximumFractionDigits: 1 }) + " GiB" : ""}
        <code>{gpu.uuid}</code>
      </li>
    ))}
  </ul>;
}

function Environment({ env, selected, choose }: { env: EnvironmentRecord; selected: boolean; choose: () => void }) {
  const hardware = env.hardware_profile;
  return (
    <li className="tl-resource" data-selected={selected || undefined}>
      <div className="tl-resource-heading">
        <h3>{env.name}</h3>
        <Availability status={env.status} />
      </div>
      <code>{env.environment_id}</code>
      <div className="tl-resource-facts">
        <span><Cpu size={15} aria-hidden="true" />{hardware.cpu_cores} CPU</span>
        <span>{hardware.ram_gib} GiB RAM</span>
        {hardware.gpu_available && <span><CircuitBoard size={15} aria-hidden="true" />{hardware.gpu_label || "GPU"}</span>}
      </div>
      <p>{env.supported_modes.map(mode => mode === "ui" ? "Interfejs" : "Obliczenia bez interfejsu").join(" · ")}</p>
      <div className="tl-resource-actions">
        <details>
          <summary>Konfiguracja</summary>
          <dl>
            <dt>Cel</dt><dd><code>{env.target_key}</code></dd>
            <dt>Profil</dt><dd><code>{env.default_profile}</code></dd>
            <dt>Możliwości</dt><dd>{env.capabilities.join(", ") || "Brak danych"}</dd>
          </dl>
        </details>
        <button type="button" className="fm-button fm-button--secondary"
          aria-pressed={selected} aria-label={"Wybierz środowisko " + env.name}
          onClick={choose} disabled={!selected && env.status === "offline"}>
          {selected && <Check size={15} aria-hidden="true" />}{selected ? "Wybrano" : "Wybierz"}
        </button>
      </div>
    </li>
  );
}

export function EnvironmentsView(props: EnvironmentsViewProps) {
  const { environments, workers, nodes, checkouts, provisionerAvailable } = props;
  return (
    <div className="tl-resources" data-testid="environments-view">
      <header className="tl-resources-head">
        <div>
          <h1>Środowiska</h1>
          <p>Wybierz środowisko i źródła do kolejnego uruchomienia.</p>
        </div>
        <button type="button" className="fm-button fm-button--secondary" onClick={props.onRefresh}>
          <RefreshCw size={15} aria-hidden="true" /> Odśwież
        </button>
      </header>

      <section>
        <h2><Server size={17} aria-hidden="true" /> Środowiska wykonawcze ({environments.length})</h2>
        {environments.length ? (
          <ul className="tl-resource-grid">
            {environments.map(env => (
              <Environment key={env.environment_id} env={env} selected={props.selectedEnvironment === env.environment_id}
                choose={() => props.onSelectEnvironment(env.environment_id)} />
            ))}
          </ul>
        ) : <p>Brak zarejestrowanych środowisk.</p>}
      </section>

      <section>
        <h2><FolderGit2 size={17} aria-hidden="true" /> Lokalne źródła Fullmaga ({checkouts.length})</h2>
        {!provisionerAvailable ? (
          <div className="tl-alert tl-alert--warn" role="status">
            <strong>Brak połączenia z usługą przygotowania źródeł.</strong>
            {props.provisionerReason && <details><summary>Szczegóły połączenia</summary>{props.provisionerReason}</details>}
          </div>
        ) : !checkouts.length ? <p>Stacje nie zgłosiły jeszcze żadnych kopii roboczych Git.</p> : (
          <ul className="tl-resource-grid">
            {checkouts.map(co => {
              const node = co.node_id ?? "";
              const selected = props.selectedCheckout === co.checkout_id && props.selectedNode === node;
              return (
                <li className="tl-resource" data-selected={selected || undefined} key={JSON.stringify([node, co.checkout_id])}>
                  <div className="tl-resource-heading">
                    <h3>{co.label}</h3>
                    <span className={"tl-pill " + (co.healthy ? "tl-pill--ok" : co.running ? "tl-pill--warn" : "")}>
                      {co.healthy ? "Gotowe" : co.running ? "Uruchomione bez potwierdzenia" : "Zatrzymane"}
                    </span>
                  </div>
                  <code>{co.branch} · {co.commit_sha.slice(0, 10)}</code>
                  {co.dirty && <span className="tl-pill tl-pill--warn">Lokalne zmiany</span>}
                  <dl>
                    <dt>Stacja</dt><dd>{node || "Lokalna"}</dd>
                    <dt>Ścieżka</dt><dd><code>{co.path}</code></dd>
                    <dt>Compose</dt><dd><code>{co.compose_project}</code></dd>
                    {co.frontend_port && <><dt>Port</dt><dd>{co.frontend_port}</dd></>}
                  </dl>
                  <button type="button" className="fm-button fm-button--secondary" aria-pressed={selected}
                    aria-label={"Wybierz źródła " + co.label + " · " + (node || "lokalne")}
                    onClick={() => props.onSelectCheckout(co.checkout_id, node)}>
                    {selected && <Check size={15} aria-hidden="true" />}{selected ? "Wybrano" : "Wybierz źródła"}
                  </button>
                </li>
              );
            })}
          </ul>
        )}
      </section>

      <section>
        <h2><Monitor size={17} aria-hidden="true" /> Stacje robocze ({nodes.length})</h2>
        {nodes.length ? <ul className="tl-resource-grid">
          {nodes.map(node => (
            <li className="tl-resource" key={node.node_id}>
              <div className="tl-resource-heading">
                <h3>{node.display_name}</h3><Availability status={node.status} />
              </div>
              <code>{node.node_id}</code>
              <dl>
                <dt>Repozytorium</dt><dd><code>{node.main_repo || "Brak danych"}</code></dd>
                <dt>Kopie robocze</dt><dd>{node.checkouts.length}</dd>
                <dt>GPU</dt><dd>{node.gpu_devices?.length ? <Devices devices={node.gpu_devices} />
                  : node.gpu_available ? node.gpu_label || "Dostępne" : "Brak"}</dd>
              </dl>
            </li>
          ))}
        </ul> : <p>Nie zgłosiła się jeszcze żadna stacja.</p>}
      </section>

      <section>
        <h2><Cpu size={17} aria-hidden="true" /> Wykonawcy {props.workersReady ? `(${workers.length})` : ""}</h2>
        {!props.workersReady ? <p>Brak danych o wykonawcach.</p> : workers.length ? <ul className="tl-resource-grid">
          {workers.map(worker => (
            <li className="tl-resource" key={worker.worker_id}>
              <div className="tl-resource-heading">
                <h3>{worker.worker_id}</h3><Availability status={worker.status} />
              </div>
              <code>{worker.worker_type}</code>
              <dl>
                <dt>Stacja</dt><dd>{worker.node_id ?? "Brak danych"}</dd>
                <dt>Środowiska</dt><dd>{worker.environment_ids.join(", ") || "Wszystkie"}</dd>
                <dt>GPU</dt><dd>{worker.gpu_devices?.length ? <Devices devices={worker.gpu_devices} />
                  : worker.gpu_devices ? "Brak widocznych GPU" : "Brak danych"}</dd>
              </dl>
            </li>
          ))}
        </ul> : <p>Nie zarejestrowano wykonawców.</p>}
      </section>
    </div>
  );
}
