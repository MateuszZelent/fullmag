import { Cpu, Database, ListChecks, MonitorPlay } from "lucide-react";

import type { EnvironmentRecord, PortalStatusSnapshot } from "@testlab/contracts";
import type { PortalTheme } from "../hooks/useTheme";

export interface StatusBarProps {
  readonly connected: boolean;
  readonly status: PortalStatusSnapshot | null;
  readonly selectedEnvironment: EnvironmentRecord | null;
  readonly theme: PortalTheme;
  readonly onOpenRuns: () => void;
}

export function StatusBar({
  connected,
  status,
  selectedEnvironment,
  theme,
  onOpenRuns,
}: StatusBarProps) {
  const pending = status?.counts.queue_pending ?? 0;
  const running = status?.counts.queue_running ?? 0;
  const solverOnline = status?.workers.solver_headless.online ?? 0;
  const uiOnline = status?.workers.ui.online ?? 0;

  return (
    <section
      className="fm-slot"
      data-slot-id="status-bar"
      aria-label="Pasek stanu TestLab"
    >
      <footer className="fm-status-bar" data-testid="status-bar">
        <span
          className="fm-status-bar__dot"
          data-status={connected ? "ready" : "error"}
          aria-hidden="true"
        />
        <span className="fm-status-bar__item fm-status-bar__item--state">
          {connected ? "Portal połączony" : "Brak połączenia z portalem"}
        </span>

        <span className="fm-status-bar__sep" aria-hidden="true" />
        <span className="fm-status-bar__item">
          Środowisko: {selectedEnvironment?.name ?? "domyślne"}
        </span>

        <span className="fm-status-bar__sep" aria-hidden="true" />
        <span className="fm-status-bar__item" data-priority="low">
          <Database size={11} style={{ verticalAlign: "-1px", marginRight: 4 }} aria-hidden="true" />
          SQLite · testlab/v1
        </span>

        <span className="fm-status-bar__spacer" />

        <button
          type="button"
          className="fm-status-bar__engine fm-status-bar__engine--clickable"
          data-state={pending > 0 || running > 0 ? "active" : "resolved"}
          onClick={onOpenRuns}
          title="Otwórz trwałą kolejkę zadań"
        >
          <ListChecks size={11} aria-hidden="true" />
          <span className="fm-status-bar__engine-label">Kolejka</span>
          <span className="fm-status-bar__engine-detail">
            {pending} oczek. · {running} akt.
          </span>
        </button>

        <span
          className="fm-status-bar__axis"
          data-state={solverOnline > 0 ? "ready" : "stale"}
          title="Dostępność wykonawcy runner-solver (tryb solver_headless)"
        >
          <Cpu size={11} className="fm-status-bar__axis-icon" aria-hidden="true" />
          <span className="fm-status-bar__axis-text">
            runner-solver: {solverOnline > 0 ? `${solverOnline} online` : "standby (Etap 2)"}
          </span>
        </span>

        <span
          className="fm-status-bar__axis"
          data-state={uiOnline > 0 ? "ready" : "stale"}
          title="Dostępność wykonawcy runner-ui (tryb ui / Playwright)"
        >
          <MonitorPlay size={11} className="fm-status-bar__axis-icon" aria-hidden="true" />
          <span className="fm-status-bar__axis-text">
            runner-ui: {uiOnline > 0 ? `${uiOnline} online` : "standby (Etap 2)"}
          </span>
        </span>

        <span className="fm-status-bar__axis" data-priority="lowest">
          <span className="fm-status-bar__axis-text">
            {theme === "dark" ? "Mocha" : "Latte"}
          </span>
        </span>
      </footer>
    </section>
  );
}
