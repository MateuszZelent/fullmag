import type { LabRunRecord, ScenarioMode } from "@testlab/contracts";

export const RUN_PAGE_SIZE = 50;
export const QUEUE_ROW_HEIGHT_PX = 68;
export const QUEUE_OVERSCAN_ROWS = 8;
export const QUEUE_MAX_DOM_ROWS = 40;

export interface QueueVirtualWindow {
  readonly startIndex: number;
  readonly endIndex: number;
  readonly topSpacerPx: number;
  readonly bottomSpacerPx: number;
  readonly visibleCount: number;
}

export function computeQueueVirtualWindow(params: {
  readonly totalCount: number;
  readonly scrollTop: number;
  readonly viewportHeight: number;
  readonly rowHeight?: number;
  readonly overscan?: number;
  readonly maxDomRows?: number;
}): QueueVirtualWindow {
  const total = Math.max(0, Math.floor(params.totalCount));
  const rowHeight = Math.max(24, Math.floor(params.rowHeight ?? QUEUE_ROW_HEIGHT_PX));
  if (total === 0) {
    return {
      startIndex: 0,
      endIndex: 0,
      topSpacerPx: 0,
      bottomSpacerPx: 0,
      visibleCount: 0,
    };
  }
  const overscan = Math.max(2, Math.floor(params.overscan ?? QUEUE_OVERSCAN_ROWS));
  const maxDomRows = Math.max(12, Math.floor(params.maxDomRows ?? QUEUE_MAX_DOM_ROWS));
  if (total <= maxDomRows) {
    return {
      startIndex: 0,
      endIndex: total,
      topSpacerPx: 0,
      bottomSpacerPx: 0,
      visibleCount: total,
    };
  }
  const viewportHeight = Math.max(rowHeight, Math.floor(params.viewportHeight || 680));
  const desiredWindow = Math.min(
    total,
    maxDomRows,
    Math.ceil(viewportHeight / rowHeight) + overscan * 2,
  );
  const clampedScrollTop = Math.max(0, params.scrollTop || 0);
  const firstVisible = Math.floor(clampedScrollTop / rowHeight);
  let startIndex = Math.max(0, firstVisible - Math.floor(overscan));
  let endIndex = Math.min(total, startIndex + desiredWindow);
  if (endIndex - startIndex < desiredWindow) {
    startIndex = Math.max(0, endIndex - desiredWindow);
  }
  const visibleCount = endIndex - startIndex;
  return {
    startIndex,
    endIndex,
    topSpacerPx: startIndex * rowHeight,
    bottomSpacerPx: Math.max(0, (total - endIndex) * rowHeight),
    visibleCount,
  };
}

export interface RunPage {
  readonly runs: readonly LabRunRecord[];
  readonly next_cursor: string | null;
}

type RunOrder = Pick<LabRunRecord, "created_at" | "lab_run_id">;
export type RunCursor = RunOrder & { readonly token: string };
export interface RunPageFilter {
  readonly query?: string;
  readonly mode?: ScenarioMode;
  readonly scenarioId?: string;
  readonly versionId?: string;
  readonly cursor?: RunCursor;
}

// Match the keyset order used by listRunsPage without decoding the opaque cursor.
function olderThan(run: RunOrder, boundary: RunOrder) {
  return run.created_at === boundary.created_at
    ? run.lab_run_id < boundary.lab_run_id
    : run.created_at < boundary.created_at;
}

// Insertion would move the server-issued boundary. Only patch existing rows.
export function patchRunPage(page: RunPage, run: LabRunRecord): RunPage {
  const index = page.runs.findIndex(row => row.lab_run_id === run.lab_run_id);
  const old = page.runs[index];
  if (!old || old === run || old.updated_at > run.updated_at) return page;
  const runs = [...page.runs];
  runs[index] = run;
  return { ...page, runs };
}

// One feed per filter and cursor. Only hold extra records during a request,
// when an SSE update can precede a response that was read before the event.
export function createRunPageFeed(filter: RunPageFilter) {
  const query = filter.query?.trim().toLowerCase();
  let page: RunPage | undefined;
  let nextCursor: RunCursor | undefined;
  let updates: Map<string, LabRunRecord> | undefined;

  function inScope(run: LabRunRecord) {
    return (!filter.mode || run.mode === filter.mode) &&
      (!filter.scenarioId || run.scenario_id === filter.scenarioId) &&
      (!filter.versionId || run.version_id === filter.versionId) &&
      (!filter.cursor || olderThan(run, filter.cursor));
  }

  // Return true when only the server can determine the new boundary.
  function apply(run: LabRunRecord): boolean {
    if (!page) return false;
    const old = page.runs.find(row => row.lab_run_id === run.lab_run_id);
    if (old && old.updated_at > run.updated_at) return false;
    // Both commit columns can change when a worker reports its checkout.
    const matches = !query || [
      run.lab_run_id, run.scenario_id, run.version_id, run.environment_id,
      run.target_commit, run.executed_commit_sha,
    ].some(value => value?.toLowerCase().includes(query));
    if (!matches) {
      if (!old) return false;
      page = { ...page, runs: page.runs.filter(row => row !== old) };
      return true;
    }
    if (!old) return !nextCursor || !olderThan(run, nextCursor);
    page = patchRunPage(page, run);
    return false;
  }

  return {
    get page() { return page; },
    get nextCursor() { return nextCursor; },
    get pending() { return !!updates; },
    begin() { updates = new Map(); },
    fail() { updates = undefined; },
    event(run: LabRunRecord): boolean {
      if (!inScope(run)) return false;
      const latest = updates?.get(run.lab_run_id);
      if (latest && latest.updated_at > run.updated_at) return false;
      updates?.set(run.lab_run_id, run);
      return apply(run);
    },
    resolve(response: RunPage): boolean {
      if (!response.runs.every(inScope)) {
        throw new Error("Hub zwrócił uruchomienia spoza wybranego zakresu.");
      }
      // Capture the original boundary before replaying a change of SHA that
      // can remove the last visible row from these search results.
      const last = response.runs.at(-1);
      nextCursor = response.next_cursor && last
        ? { token: response.next_cursor, created_at: last.created_at, lab_run_id: last.lab_run_id }
        : undefined;
      const previous = page;
      page = response;
      if (previous) {
        for (const row of previous.runs) {
          const incoming = response.runs.find(item => item.lab_run_id === row.lab_run_id);
          if (incoming && row.updated_at > incoming.updated_at) page = patchRunPage(page, row);
        }
      }
      let refresh = false;
      if (updates) {
        for (const run of updates.values()) {
          if (apply(run)) refresh = true;
        }
      }
      updates = undefined;
      return refresh;
    },
  };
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
