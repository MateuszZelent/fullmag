import { Cpu, MonitorPlay } from "lucide-react";
import type { PortalStatusSnapshot } from "@testlab/contracts";

interface StatusBarProps {
  connected: boolean | null;
  status: PortalStatusSnapshot | null;
  onOpenRuns: () => void;
}

export function StatusBar({ connected, status, onOpenRuns }: StatusBarProps) {
  const running = status?.counts.queue_running;
  const solver = status?.workers.solver_headless.online;
  const ui = status?.workers.ui.online;
  return (
    <div className="tl-hub-status" data-testid="status-bar">
      <button type="button" onClick={onOpenRuns} title="Otwórz uruchomienia" className="tl-task-count">
        W toku <strong>{running ?? "—"}</strong>
      </button>
      <span className="tl-worker-count" title="Dostępni wykonawcy solverów">
        <Cpu size={15} aria-hidden="true" />Solver <strong>{solver ?? "—"}</strong>
      </span>
      <span className="tl-worker-count" title="Dostępni wykonawcy Playwright">
        <MonitorPlay size={15} aria-hidden="true" />UI <strong>{ui ?? "—"}</strong>
      </span>
      <span role="status" className="tl-hub-connection" data-connected={Boolean(connected && status)}>
        {connected === false ? "Rozłączono" : connected && status ? "Hub online" : "Łączenie…"}
      </span>
    </div>
  );
}
