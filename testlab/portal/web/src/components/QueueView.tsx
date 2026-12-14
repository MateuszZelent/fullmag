import {
  ArrowLeft, Ban, CheckCircle2, ChevronLeft, ChevronRight, CircleDashed, CircleX,
  Clock3, ExternalLink, GitCommitHorizontal, RefreshCw, RotateCcw, Search,
} from "lucide-react";
import { lazy, Suspense, useEffect, useRef, useState } from "react";

import type { LabRunRecord, ScenarioMode } from "@testlab/contracts";
import { usePortalReadOnly } from "../hooks/usePortalReadOnly";
import type { RunQueue } from "../hooks/useRunQueue";
import {
  computeQueueVirtualWindow,
  QUEUE_MAX_DOM_ROWS,
  QUEUE_ROW_HEIGHT_PX,
  queueStatus,
  RUN_PAGE_SIZE,
} from "../model/runQueue";
import { shortSha } from "../model/v2Helpers";

const RunPipelineView = lazy(() => import("./RunPipelineView").then(m => ({ default: m.RunPipelineView })));
const dateTime = new Intl.DateTimeFormat("pl-PL", { day: "numeric", month: "short", hour: "2-digit", minute: "2-digit" });

export interface QueueViewProps {
  readonly queue: RunQueue;
  readonly total?: number;
  readonly search: string;
  readonly onSearch: (text: string) => void;
  readonly selectedRunId: string | null;
  readonly onSelectRun: (runId: string | null) => void;
  readonly onReturn?: () => void;
  readonly onCancelRun: (runId: string) => void;
  readonly onRerunRun: (runId: string) => void;
  readonly rerunBusy: boolean;
}

export function RunStatusBadge({ run }: { run: LabRunRecord }) {
  const { tone, label } = queueStatus(run);
  const Icon = tone === "ok" ? CheckCircle2 : tone === "danger" ? CircleX :
    tone === "warn" ? Clock3 : run.status === "cancelled" ? Ban : CircleDashed;
  return <span className="tl-run-state" data-tone={tone}><Icon size={15} aria-hidden="true" />{label}</span>;
}

export interface QueueScrollIdentity {
  readonly search: string;
  readonly mode?: ScenarioMode;
  readonly number: number;
  readonly selectedRunId: string | null;
  readonly appendingOlder: boolean;
}

export function shouldResetQueueScroll(
  prev: QueueScrollIdentity | null,
  next: QueueScrollIdentity,
): boolean {
  if (!prev) return false;
  if (
    prev.search !== next.search ||
    prev.mode !== next.mode ||
    prev.selectedRunId !== next.selectedRunId
  ) {
    return true;
  }
  if (prev.number !== next.number && !next.appendingOlder) {
    return true;
  }
  return false;
}

export function QueueView(props: QueueViewProps) {
  const readOnly = usePortalReadOnly();
  const { queue, selectedRunId, onSelectRun, onSearch } = props;
  const { selected, pending, data, error, number } = queue;
  const visibleRuns = queue.allRuns ?? data.runs;
  const virtualized = visibleRuns.length > RUN_PAGE_SIZE;
  const filtered = Boolean(queue.mode || props.search);
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const prevScrollIdentityRef = useRef<QueueScrollIdentity | null>(null);
  const [scrollTop, setScrollTop] = useState(0);
  const [viewportHeight, setViewportHeight] = useState(680);
  const appendingOlder = Boolean(queue.appendingOlder);

  useEffect(() => {
    const currentIdentity: QueueScrollIdentity = {
      search: props.search,
      mode: queue.mode,
      number,
      selectedRunId,
      appendingOlder,
    };
    if (shouldResetQueueScroll(prevScrollIdentityRef.current, currentIdentity)) {
      setScrollTop(0);
      if (scrollRef.current) {
        scrollRef.current.scrollTop = 0;
      }
    }
    prevScrollIdentityRef.current = currentIdentity;
  }, [props.search, queue.mode, number, selectedRunId, appendingOlder]);

  useEffect(() => {
    if (!virtualized) return;
    const el = scrollRef.current;
    if (!el || typeof ResizeObserver === "undefined") return;
    const updateSize = () => {
      if (el.clientHeight > 0) setViewportHeight(el.clientHeight);
    };
    updateSize();
    const observer = new ResizeObserver(updateSize);
    observer.observe(el);
    return () => observer.disconnect();
  }, [selectedRunId, virtualized]);

  const virtualWindow = virtualized
    ? computeQueueVirtualWindow({
        totalCount: visibleRuns.length,
        scrollTop,
        viewportHeight,
        rowHeight: QUEUE_ROW_HEIGHT_PX,
        maxDomRows: QUEUE_MAX_DOM_ROWS,
      })
    : {
        startIndex: 0,
        endIndex: visibleRuns.length,
        topSpacerPx: 0,
        bottomSpacerPx: 0,
        visibleCount: visibleRuns.length,
      };
  const windowedRuns = virtualized
    ? visibleRuns.slice(virtualWindow.startIndex, virtualWindow.endIndex)
    : visibleRuns;
  if (selectedRunId) {
    return (
      <section className="tl-queue" data-testid="queue-view" aria-label="Szczegóły uruchomienia">
        <div className="tl-queue__nav">
          <button type="button" className="fm-button fm-button--secondary" onClick={() => onSelectRun(null)}>
            <ArrowLeft size={16} aria-hidden="true" /> Wszystkie uruchomienia
          </button>
          {props.onReturn && (
            <button type="button" className="fm-button fm-button--ghost" onClick={props.onReturn}>
              Wróć do kampanii
            </button>
          )}
        </div>
        {selected ? (
          <Suspense fallback={<p role="status">Otwieranie przebiegu…</p>}>
            <RunPipelineView
              key={selected.lab_run_id}
              run={selected}
              onCancelRun={props.onCancelRun}
              onRerun={run => props.onRerunRun(run.lab_run_id)}
              rerunBusy={props.rerunBusy}
              onRunUpdated={queue.onRunUpdated}
              onBackToStudy={props.onReturn}
            />
          </Suspense>
        ) : queue.selectedError ? (
          <div className="tl-alert tl-alert--danger" role="alert">
            Nie udało się otworzyć uruchomienia {selectedRunId}. {queue.selectedError}
            <button type="button" className="fm-button fm-button--secondary" onClick={queue.refresh}>Spróbuj ponownie</button>
          </div>
        ) : <p role="status">Pobieranie uruchomienia…</p>}
      </section>
    );
  }
  return (
    <section className="tl-queue" data-testid="queue-view" aria-label="Kolejka i historia">
      <div className="tl-queue__nav">
        <h1>Uruchomienia {props.total != null && <span className="tl-count">{props.total}</span>}</h1>
        <button type="button" className="fm-button fm-button--secondary" onClick={queue.refresh} disabled={pending}>
          <RefreshCw size={15} aria-hidden="true" /> Odśwież
        </button>
      </div>
      <div className="tl-queue__filters">
        <label className="tl-search">
          <Search size={16} aria-hidden="true" />
          <input type="search" maxLength={200} aria-label="Szukaj w historii uruchomień"
            placeholder="Scenariusz, ID, środowisko lub commit…"
            value={props.search}
            onChange={event => { queue.reset(); onSearch(event.target.value); }} />
        </label>
        <select className="tl-select" aria-label="Tryb uruchomienia" value={queue.mode ?? ""}
          onChange={event => queue.setMode((event.target.value || undefined) as ScenarioMode | undefined)}>
          <option value="">Wszystkie tryby</option>
          <option value="solver_headless">Solvery i testy bez UI</option>
          <option value="ui">Interfejs</option>
        </select>
        <nav className="tl-pager" aria-label="Strony uruchomień">
          <button type="button" className="fm-button fm-button--ghost" aria-label="Nowsze uruchomienia"
            onClick={queue.previous} disabled={pending || number === 1}><ChevronLeft size={18} aria-hidden="true" /></button>
          <span role="status">{pending ? "Pobieranie…" : "Strona " + number}</span>
          <button type="button" className="fm-button fm-button--ghost" aria-label="Starsze uruchomienia"
            onClick={queue.next} disabled={pending || !data.next_cursor}><ChevronRight size={18} aria-hidden="true" /></button>
        </nav>
      </div>
      {error && <div className="tl-alert tl-alert--danger" role="alert">
        Nie udało się pobrać strony. {error} {visibleRuns.length > 0 && "Wyświetlono ostatnio pobrane dane."}
        <button type="button" className="fm-button fm-button--secondary" onClick={queue.refresh}>Spróbuj ponownie</button>
      </div>}
      {!visibleRuns.length && !error && !pending ? (
        <div className="tl-empty-state">
          <h2>{filtered || number > 1 ? "Brak pasujących uruchomień" : "Kolejka jest pusta"}</h2>
          {filtered || number > 1 ?
            <button type="button" className="fm-button fm-button--secondary" onClick={() => { onSearch(""); queue.setMode(); }}>
              Pokaż wszystkie uruchomienia
            </button> :
            <p>{readOnly ? "Tutaj pojawią się przebiegi i wyniki testów." :
              "Wybierz scenariusz w katalogu i uruchom test. Tutaj pojawią się jego przebieg i wyniki."}</p>}
        </div>
      ) : null}
      {visibleRuns.length > 0 && (
        <>
          <div
            ref={scrollRef}
            className="tl-queue__viewport"
            style={virtualized ? { maxHeight: "72vh", overflowY: "auto" } : undefined}
            onScroll={virtualized ? (event) => setScrollTop(event.currentTarget.scrollTop) : undefined}
          >
            <ol className="tl-run-list" aria-busy={pending}>
              {virtualWindow.topSpacerPx > 0 && (
                <li aria-hidden="true" style={{ height: virtualWindow.topSpacerPx, listStyle: "none" }} />
              )}
              {windowedRuns.map(run => {
                const attempt = run.attempts.at(-1);
                const cancelable = run.status === "queued" || run.status === "running";
                const sha = run.executed_commit_sha ?? run.target_commit;
                const issue = run.github_issue_number && run.github_issue_url?.startsWith("https://github.com/")
                  ? run.github_issue_url : null;
                return (
                  <li key={run.lab_run_id} className="tl-run-row" data-testid="queue-row">
                    <button type="button" className="tl-run-row__open" onClick={() => onSelectRun(run.lab_run_id)}>
                      <span className="tl-run-row__title">
                        <strong>{run.scenario_id}</strong>
                        <span><code>{run.version_id.split("@").at(-1)}</code> · <code>{run.lab_run_id}</code></span>
                      </span>
                      <span className="tl-run-row__target">
                        <span>{run.environment_id}</span>
                        <span title={sha ?? undefined}>
                          <GitCommitHorizontal size={14} aria-hidden="true" /> {shortSha(sha)}
                          {run.target_checkout && " · " + run.target_checkout}
                          {run.target_dirty && " · zmiany lokalne"}
                        </span>
                      </span>
                      <span className="tl-run-row__state">
                        <RunStatusBadge run={run} />
                        <time dateTime={run.created_at} title={run.created_at}>{dateTime.format(new Date(run.created_at))}</time>
                      </span>
                      {attempt?.wait_reason && <span className="tl-run-row__wait">{attempt.wait_reason}</span>}
                    </button>
                    {(!readOnly || issue) && <span className="tl-run-row__actions">
                      {issue && (
                        <a href={issue} target="_blank" rel="noreferrer" aria-label={`Zgłoszenie GitHub ${run.github_issue_number}`}>
                          #{run.github_issue_number} <ExternalLink size={12} aria-hidden="true" />
                        </a>
                      )}
                      {!readOnly && (cancelable ? (
                        <button type="button" className="fm-button fm-button--ghost" disabled={!!run.cancel_requested_at}
                          aria-label={`Anuluj uruchomienie ${run.lab_run_id}`} onClick={() => props.onCancelRun(run.lab_run_id)}>
                          <Ban size={15} aria-hidden="true" /> {run.cancel_requested_at ? "Anulowanie…" : "Anuluj"}
                        </button>
                      ) : run.status !== "reconciling" && (
                        <button type="button" className="fm-button fm-button--ghost" disabled={props.rerunBusy}
                          aria-label={`Ponów uruchomienie ${run.lab_run_id}`} onClick={() => props.onRerunRun(run.lab_run_id)}>
                          <RotateCcw size={15} aria-hidden="true" /> Ponów
                        </button>
                      ))}
                    </span>}
                  </li>
                );
              })}
              {virtualWindow.bottomSpacerPx > 0 && (
                <li aria-hidden="true" style={{ height: virtualWindow.bottomSpacerPx, listStyle: "none" }} />
              )}
            </ol>
          </div>
          {data.next_cursor && (
            <div style={{ display: "flex", justifyContent: "center", marginTop: 10 }}>
              <button
                type="button"
                className="fm-button fm-button--secondary"
                disabled={pending}
                onClick={queue.loadOlder}
                data-testid="queue-load-older-btn"
              >
                {pending ? "Pobieranie…" : "Załaduj starsze"}
              </button>
            </div>
          )}
        </>
      )}
    </section>
  );
}
