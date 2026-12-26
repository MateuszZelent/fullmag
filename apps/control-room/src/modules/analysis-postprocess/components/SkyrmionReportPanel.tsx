"use client";

import { ChevronRight, Orbit, Upload, X } from "lucide-react";
import { useCallback, useSyncExternalStore, useMemo, useRef, useState, type ChangeEvent, type JSX } from "react";

import { REPORT_PAGE_SIZE, readReport, subscribeReport, writeReport, type ReportState } from "@/kernel/persistence/skyrmionWorkspace";
import { ScientificEChart, type ResolvedChartThemePalette } from "@/shared/charts/ScientificEChart";
import { Button } from "@/shared/ui/Button";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/shared/ui/Tabs";

import {
  buildSkyrmionChartOption,
  buildSkyrmionPlotData,
  formatSkyrmionNumber,
  formatSkyrmionStatus,
  hasSkyrmionPosition,
  parseSkyrmionReport,
  SKYRMION_MAX_FILE_BYTES,
  SKYRMION_VIEWS,
  skyrmionDisplacement,
  skyrmionReference,
  type SkyrmionReport,
  type SkyrmionView,
} from "../skyrmionReportModel";

const SAMPLE_COLUMNS = [
  { id: "q", label: "Q" },
  { id: "x", label: "x (nm)" },
  { id: "y", label: "y (nm)" },
  { id: "dx", label: "Δx (nm)" },
  { id: "dy", label: "Δy (nm)" },
  { id: "vx", label: "vₓ (m/s)" },
  { id: "vy", label: "vᵧ (m/s)" },
  { id: "energy", label: "Energy (J)" },
  { id: "status", label: "Status" },
] as const;

type SampleColumnId = (typeof SAMPLE_COLUMNS)[number]["id"];

const VIEW_DESCRIPTIONS: Record<SkyrmionView, string> = {
  charge: "Signed topological charge over time.",
  trajectory: "Core position in the xy plane, in sample order. Axes use independent scales.",
  position: "Absolute x and y coordinates over time.",
  displacement: "Change in x and y from the first valid core position.",
  velocity: "Backward-difference velocity on valid tracking segments.",
  energy: "Whole-system magnetic energy at each saved frame.",
};

function SkyrmionPlot({
  report,
  view,
}: {
  readonly report: SkyrmionReport;
  readonly view: SkyrmionView;
}): JSX.Element {
  const plot = useMemo(() => buildSkyrmionPlotData(report, view), [report, view]);
  const hasData = useMemo(
    () => plot.series.some((series) => series.data.some(([x, y]) => x !== "-" && y !== "-")),
    [plot],
  );
  const optionBuilder = useCallback(
    (palette: ResolvedChartThemePalette) => buildSkyrmionChartOption(plot, palette),
    [plot],
  );
  const label = SKYRMION_VIEWS.find((item) => item.id === view)?.label ?? view;
  return (
    <figure className="flex min-w-0 flex-col gap-fm-2">
      <figcaption className="flex flex-wrap items-baseline justify-between gap-fm-2">
        <div>
          <h4 className="text-fm-sm font-semibold text-fm-primary">{label}</h4>
          <p className="text-fm-xs text-fm-secondary">{VIEW_DESCRIPTIONS[view]}</p>
        </div>
        {plot.gapCount > 0 ? (
          <span className="rounded-fm-pill border border-fm-subtle bg-fm-field px-fm-2 py-1 text-fm-2xs text-fm-secondary">
            {plot.gapCount.toLocaleString("en-US")} samples with gaps
          </span>
        ) : null}
      </figcaption>
      {hasData ? (
        <ScientificEChart
          ariaLabel={`${label}. ${VIEW_DESCRIPTIONS[view]} Data are available in the sample table.`}
          height={290}
          optionBuilder={optionBuilder}
        />
      ) : (
        <p className="rounded-fm-field border border-fm-subtle bg-fm-field p-fm-3 text-fm-xs text-fm-secondary">
          No valid values are available for this view.
        </p>
      )}
    </figure>
  );
}

type ViewProps = { report: SkyrmionReport; state: ReportState; update: (changes: Partial<ReportState>) => void };
function SkyrmionSampleTable({ report, state, update }: ViewProps): JSX.Element {
  const { page } = state;
  const pageSize = REPORT_PAGE_SIZE;
  const pageCount = Math.ceil(report.samples.length / pageSize);
  const reference = useMemo(() => skyrmionReference(report), [report]);
  const first = page * pageSize;
  const samples = report.samples.slice(first, first + pageSize);
  return (
    <details open={state.expanded} onToggle={event => update({ expanded: event.currentTarget.open })} className="rounded-fm-field border border-fm-subtle bg-fm-field">
      <summary className="cursor-pointer rounded-fm-field px-fm-3 py-fm-2 text-fm-xs font-semibold text-fm-primary focus-visible:outline focus-visible:outline-2 focus-visible:outline-fm-accent">
        Sample data table ({report.samples.length.toLocaleString("en-US")})
      </summary>
      <div className="flex min-w-0 flex-col gap-fm-2 px-fm-3 pb-fm-3">
        <div
          aria-label="Skyrmion sample data, scroll horizontally for more columns"
          className="max-h-96 min-w-0 overflow-auto rounded-fm-sm border border-fm-subtle focus-visible:outline focus-visible:outline-2 focus-visible:outline-fm-accent"
          role="region"
          tabIndex={0}
        >
          <table className="w-full border-separate border-spacing-0 text-right text-fm-2xs tabular-nums text-fm-primary">
            <caption className="sr-only">Skyrmion samples in displayed units</caption>
            <thead>
              <tr>
                <th
                  className="sticky top-0 whitespace-nowrap border-b border-fm-subtle bg-fm-panel px-fm-2 py-fm-1 font-semibold text-fm-secondary"
                  scope="col"
                >
                  Time (ns)
                </th>
                {SAMPLE_COLUMNS.map(({ id, label }) => (
                  <th
                    className="sticky top-0 whitespace-nowrap border-b border-fm-subtle bg-fm-panel px-fm-2 py-fm-1 font-semibold text-fm-secondary"
                    key={id}
                    scope="col"
                  >
                    {label}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {samples.map((sample) => {
                const valid = hasSkyrmionPosition(sample);
                const displacement = skyrmionDisplacement(sample, reference);
                const cells: Record<SampleColumnId, string> = {
                  q: formatSkyrmionNumber(sample.q),
                  x: formatSkyrmionNumber(valid ? sample.x_m : null, 1e9),
                  y: formatSkyrmionNumber(valid ? sample.y_m : null, 1e9),
                  dx: formatSkyrmionNumber(displacement?.[0] ?? null),
                  dy: formatSkyrmionNumber(displacement?.[1] ?? null),
                  vx: formatSkyrmionNumber(sample.status === "ok" ? sample.vx_m_s : null),
                  vy: formatSkyrmionNumber(sample.status === "ok" ? sample.vy_m_s : null),
                  energy: formatSkyrmionNumber(sample.energy_J),
                  status: formatSkyrmionStatus(sample.status),
                };
                return (
                  <tr key={sample.time_s}>
                    <th className="whitespace-nowrap border-b border-fm-subtle px-fm-2 py-fm-1 font-medium" scope="row">
                      {formatSkyrmionNumber(sample.time_s, 1e9)}
                    </th>
                    {SAMPLE_COLUMNS.map(({ id }) => (
                      <td className="whitespace-nowrap border-b border-fm-subtle px-fm-2 py-fm-1" key={id}>
                        {cells[id]}
                      </td>
                    ))}
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
        {pageCount > 1 ? (
          <div className="flex flex-wrap items-center justify-between gap-fm-2">
            <span className="text-fm-2xs text-fm-secondary" role="status">
              Samples {first + 1}–{Math.min(first + pageSize, report.samples.length)} of {report.samples.length.toLocaleString("en-US")}
            </span>
            <div className="flex gap-fm-1">
              <Button disabled={page === 0} onClick={() => update({ page: Math.max(0, page - 1) })} size="sm" type="button" variant="secondary">
                Previous
              </Button>
              <Button disabled={page + 1 >= pageCount} onClick={() => update({ page: Math.min(pageCount - 1, page + 1) })} size="sm" type="button" variant="secondary">
                Next
              </Button>
            </div>
          </div>
        ) : null}
        <p className="text-fm-2xs text-fm-muted">
          A dash marks an unavailable value. Displacement uses the first valid position as its reference.
        </p>
      </div>
    </details>
  );
}

function SkyrmionReportView({ report, state, update }: ViewProps): JSX.Element {
  const { view } = state;
  const gapCount = useMemo(
    () => report.samples.reduce((count, sample) => count + (hasSkyrmionPosition(sample) ? 0 : 1), 0),
    [report],
  );
  return (
    <div className="flex min-w-0 flex-col gap-fm-3">
      <dl className="grid min-w-0 grid-cols-2 gap-fm-2 sm:grid-cols-3">
        <div className="min-w-0 rounded-fm-field border border-fm-subtle bg-fm-field p-fm-2">
          <dt className="text-fm-2xs text-fm-muted">Samples</dt>
          <dd className="text-fm-sm font-semibold tabular-nums text-fm-primary">{report.samples.length.toLocaleString("en-US")}</dd>
        </div>
        <div className="min-w-0 rounded-fm-field border border-fm-subtle bg-fm-field p-fm-2">
          <dt className="text-fm-2xs text-fm-muted">Layer</dt>
          <dd className="text-fm-sm font-semibold tabular-nums text-fm-primary">{report.layer}</dd>
        </div>
        <div className="min-w-0 rounded-fm-field border border-fm-subtle bg-fm-field p-fm-2">
          <dt className="text-fm-2xs text-fm-muted">Tracking gaps</dt>
          <dd className="text-fm-sm font-semibold tabular-nums text-fm-primary">{gapCount.toLocaleString("en-US")}</dd>
        </div>
      </dl>
      <p className="break-all text-fm-xs text-fm-secondary">
        <span className="font-semibold text-fm-primary">Source </span>{report.source}
      </p>
      {gapCount > 0 ? (
        <p className="rounded-fm-field border border-fm-subtle bg-fm-field px-fm-3 py-fm-2 text-fm-xs text-fm-secondary" role="status">
          Some samples have no valid core position. Plots leave gaps in the affected series.
        </p>
      ) : null}
      <Tabs value={view} onValueChange={(next) => {
        if (SKYRMION_VIEWS.some((item) => item.id === next)) update({ view: next as SkyrmionView });
      }}>
        <TabsList aria-label="Skyrmion plot" className="flex-wrap">
          {SKYRMION_VIEWS.map((item) => (
            <TabsTrigger key={item.id} value={item.id}>{item.label}</TabsTrigger>
          ))}
        </TabsList>
        {SKYRMION_VIEWS.map((item) => (
          <TabsContent className="pt-fm-3" key={item.id} value={item.id}>
            <SkyrmionPlot report={report} view={item.id} />
          </TabsContent>
        ))}
      </Tabs>
      <SkyrmionSampleTable state={state} update={update} report={report} />
    </div>
  );
}

export function SkyrmionReportPanel({ defaultOpen = false, sessionId }: { readonly defaultOpen?: boolean; sessionId?: string | null } = {}): JSX.Element {
  const [local, setLocal] = useState<ReportState>({ open: defaultOpen, loaded: null, view: "charge", expanded: false, page: 0 });
  const state = useSyncExternalStore(subscribeReport, () => sessionId ? readReport(sessionId) ?? local : local, () => local);
  const { open, loaded } = state;
  function update(changes: Partial<ReportState>) {
    if (sessionId) writeReport(sessionId, { ...(readReport(sessionId) ?? local), ...changes });
    else setLocal(previous => ({ ...previous, ...changes }));
  }
  const fileInput = useRef<HTMLInputElement | null>(null);
  const requestId = useRef(0);
  const [error, setError] = useState<string | null>(null);
  const [reading, setReading] = useState(false);

  async function handleFileChange(event: ChangeEvent<HTMLInputElement>): Promise<void> {
    const file = event.currentTarget.files?.[0];
    event.currentTarget.value = "";
    if (!file) return;
    const id = ++requestId.current;
    setError(null);
    if (file.size > SKYRMION_MAX_FILE_BYTES) {
      setReading(false);
      setError("The report exceeds the 32 MiB file limit.");
      return;
    }
    setReading(true);
    try {
      const report = parseSkyrmionReport(await file.text());
      if (id === requestId.current) update({ loaded: { report, filename: file.name, id }, page: 0 });
    } catch (cause) {
      if (id === requestId.current) {
        const message = cause instanceof Error ? cause.message : "The report could not be read.";
        setError(message);
      }
    } finally {
      if (id === requestId.current) setReading(false);
    }
  }

  return (
    <details
      className="group min-w-0 rounded-fm-section border border-fm-border bg-fm-panel"
      data-slot="skyrmion-report-panel"
      onToggle={(event) => update({ open: event.currentTarget.open })}
      open={open}
    >
      <summary className="flex cursor-pointer list-none items-center gap-fm-2 rounded-fm-section px-fm-4 py-fm-3 focus-visible:outline focus-visible:outline-2 focus-visible:outline-fm-accent [&::-webkit-details-marker]:hidden">
        <Orbit aria-hidden="true" className="shrink-0 text-fm-analyze-accent-text" size={18} />
        <span className="min-w-0 flex-1">
          <span className="block text-fm-sm font-semibold text-fm-primary">Skyrmion report</span>
          <span className="block text-fm-2xs text-fm-muted">Inspect topology and core motion from a JSON report</span>
        </span>
        <ChevronRight aria-hidden="true" className="shrink-0 text-fm-muted transition-transform group-open:rotate-90 motion-reduce:transition-none" size={16} />
      </summary>
      <div className="flex min-w-0 flex-col gap-fm-3 border-t border-fm-subtle p-fm-4">
        <div className="flex flex-wrap items-center gap-fm-2">
          <input
            accept=".json,application/json"
            aria-label="Select a skyrmion report JSON file"
            hidden
            onChange={(event) => void handleFileChange(event)}
            ref={fileInput}
            type="file"
          />
          <Button onClick={() => fileInput.current?.click()} size="sm" type="button" variant="primary">
            <Upload aria-hidden="true" size={13} />
            Open report
          </Button>
          {loaded ? (
            <Button
              onClick={() => {
                requestId.current += 1;
                update({ loaded: null, page: 0 });
                setError(null);
                setReading(false);
              }}
              size="sm"
              type="button"
              variant="secondary"
            >
              <X aria-hidden="true" size={13} />
              Close report
            </Button>
          ) : null}
          {reading ? <span className="text-fm-xs text-fm-secondary" role="status">Reading report…</span> : null}
        </div>
        {error ? (
          <p className="rounded-fm-field border border-fm-danger bg-fm-field px-fm-3 py-fm-2 text-fm-xs text-fm-danger-text" role="alert">
            {error}{loaded ? " The previous report remains open." : ""}
          </p>
        ) : null}
        {loaded ? (
          <>
            <p className="break-all text-fm-xs text-fm-secondary" role="status">{loaded.filename}</p>
            <SkyrmionReportView state={state} update={update} key={loaded.id} report={loaded.report} />
          </>
        ) : !reading ? (
          <p className="text-fm-xs text-fm-muted">
            Open a fullmag.skyrmion.v1 JSON file from the analysis script. Full workspace archives include the report data.
          </p>
        ) : null}
      </div>
    </details>
  );
}
