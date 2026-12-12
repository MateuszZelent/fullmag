import type { LabRunRecord } from "@testlab/contracts";

export const RUN_PAGE_SIZE = 50;

export interface RunPage {
  readonly runs: readonly LabRunRecord[];
  readonly next_cursor: string | null;
}

// Keep the boundary of a page and its server-issued cursor in sync. A new
// entry triggers a refresh of the first page, never a local prepend + slice.
export function patchRunPage(page: RunPage, run: LabRunRecord): RunPage {
  const index = page.runs.findIndex(row => row.lab_run_id === run.lab_run_id);
  const old = page.runs[index];
  if (!old || old === run || old.updated_at > run.updated_at) return page;
  const runs = [...page.runs];
  runs[index] = run;
  return { ...page, runs };
}

export function queueStatus(run: Pick<LabRunRecord, "status" | "verdict">) {
  switch (run.verdict ?? run.status) {
    case "passed": return { tone: "ok", label: "Zaliczono" };
    case "failed": return { tone: "danger", label: "Nie zaliczono" };
    case "cancelled": return { tone: "neutral", label: "Anulowano" };
    case "incomplete": return { tone: "warn", label: "Niepełny wynik" };
    case "timed_out": return { tone: "danger", label: "Przekroczono czas" };
    case "infra_error": return { tone: "danger", label: "Błąd środowiska" };
    case "running": return { tone: "active", label: "W toku" };
    case "queued": return { tone: "warn", label: "W kolejce" };
    case "reconciling": return { tone: "warn", label: "Uzgadnianie" };
    default: return { tone: "neutral", label: "Bez oceny" };
  }
}
