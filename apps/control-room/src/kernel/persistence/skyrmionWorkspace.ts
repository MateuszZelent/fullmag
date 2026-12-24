import type { JsonObject } from "../api/apiTypes";
import { parseSkyrmionReport, SKYRMION_VIEWS, type SkyrmionView, type SkyrmionReport } from "@/shared/domain/analysis/skyrmionReport";

export const REPORT_PAGE_SIZE = 50;

export interface ReportState {
  open: boolean;
  view: SkyrmionView;
  page: number;
  expanded: boolean;
  loaded: { report: SkyrmionReport; filename: string; id: number } | null;
}

const states = new Map<string, ReportState>();
const listeners = new Set<() => void>();
export const subscribeReport = (fn: () => void) => {
  listeners.add(fn);
  return () => { listeners.delete(fn); };
};
export const readReport = (id: string) => states.get(id);
export function writeReport(id: string, value: ReportState | undefined) {
  if (value) states.set(id, value);
  else states.delete(id);
  listeners.forEach(fn => fn());
}

export function exportReport(id: string | null, includeResults: boolean): JsonObject {
  const state = id && states.get(id);
  if (!state) return {};
  const { open, view, page, expanded, loaded } = state;
  return { skyrmion: { open, view, page: includeResults ? page : 0, expanded,
    ...(includeResults && loaded ? { filename: loaded.filename, report: {
      ...loaded.report, samples: loaded.report.samples.map(sample => ({ ...sample })),
    } } : {}),
  } };
}

export function restoreReport(id: string, ui: unknown) {
  const raw = (ui as { skyrmion?: Partial<ReportState> & { report?: unknown; filename?: unknown } } | null)?.skyrmion;
  if (!raw || typeof raw !== "object") return writeReport(id, undefined);
  const view = SKYRMION_VIEWS.find(item => item.id === raw.view)?.id ?? "charge";
  let loaded: ReportState["loaded"] = null;
  if (raw.report && typeof raw.filename === "string") {
    try {
      loaded = { report: parseSkyrmionReport(JSON.stringify(raw.report)), filename: raw.filename, id: 0 };
    } catch { /* Invalid optional analysis must not block opening the model. */ }
  }
  const page = loaded && typeof raw.page === "number" && Number.isSafeInteger(raw.page) &&
    raw.page >= 0 && raw.page * REPORT_PAGE_SIZE < loaded.report.samples.length ? raw.page : 0;
  writeReport(id, { open: raw.open === true, expanded: raw.expanded === true, page, view, loaded });
}
