import { useCallback, useEffect, useRef, useState } from "react";

import type { LabRunRecord, ScenarioMode } from "@testlab/contracts";
import { testlabApi } from "../api/client";
import { createRunPageFeed, RUN_PAGE_SIZE, type RunCursor, type RunPage, type RunPageFilter } from "../model/runQueue";

const EMPTY: RunPage = { runs: [], next_cursor: null };
type Reply = { key: string; page: RunPage; nextCursor?: RunCursor; pending: boolean; error?: string };
type Subscription = { refresh: () => void; patch: (run: LabRunRecord) => void };

function usePage(active: boolean, { query, mode, cursor, scenarioId, versionId }: RunPageFilter) {
  const [reply, setReply] = useState<Reply>();
  const subscription = useRef<Subscription | null>(null);
  const key = JSON.stringify([query, mode, cursor?.token, scenarioId, versionId]);

  useEffect(() => {
    if (!active) {
      setReply(undefined);
      return;
    }
    const controller = new AbortController();
    const signal = controller.signal;
    const feed = createRunPageFeed({ query, mode, cursor, scenarioId, versionId });
    let timer: number | undefined;
    let refreshRequested = false;
    let error: string | undefined;
    const publish = () => setReply({
      key, pending: feed.pending, page: feed.page ?? EMPTY, nextCursor: feed.nextCursor, error,
    });

    // A burst of SSE events may change page membership. Coalesce invalidations
    // and finish an in-flight GET before deciding whether another one is needed.
    function schedule(delay: number) {
      if (timer !== undefined || signal.aborted) return;
      timer = window.setTimeout(async () => {
        timer = undefined;
        feed.begin();
        publish();
        try {
          const page = await testlabApi.listRunPage({
            limit: RUN_PAGE_SIZE, query, mode, cursor: cursor?.token, scenarioId, versionId, signal,
          });
          if (signal.aborted) return;
          const changed = feed.resolve(page);
          refreshRequested ||= changed;
          error = undefined;
        } catch (failure) {
          if (signal.aborted) return;
          feed.fail();
          error = failure instanceof Error ? failure.message : "Nie udało się odczytać kolejki.";
        }
        publish();
        if (refreshRequested) {
          refreshRequested = false;
          schedule(500);
        }
      }, delay);
    }

    subscription.current = {
      refresh() {
        if (feed.pending) refreshRequested = true;
        else schedule(0);
      },
      patch(run) {
        const previous = feed.page;
        const changed = feed.event(run);
        if (previous !== feed.page) publish();
        if (changed && !feed.pending) schedule(500);
      },
    };
    schedule(query ? 220 : 0);
    return () => {
      window.clearTimeout(timer);
      controller.abort();
      subscription.current = null;
    };
  }, [active, key, query, mode, cursor, scenarioId, versionId]);

  const patch = useCallback((run: LabRunRecord) => subscription.current?.patch(run), []);
  const refresh = useCallback(() => subscription.current?.refresh(), []);
  const current = active && reply?.key === key ? reply : null;
  return {
    data: current?.page ?? EMPTY, nextCursor: current?.nextCursor,
    pending: current?.pending ?? active, error: current?.error, patch, refresh,
  };
}

function usePagePosition(scope: string) {
  const [position, setPosition] = useState({ scope, cursors: [] as RunCursor[] });
  const cursors = position.scope === scope ? position.cursors : [];
  return {
    cursor: cursors.at(-1),
    number: cursors.length + 1,
    reset() { setPosition({ scope, cursors: [] }); },
    previous() { setPosition({ scope, cursors: cursors.slice(0, -1) }); },
    advance(cursor?: RunCursor) {
      if (cursor) setPosition({ scope, cursors: [...cursors, cursor] });
    },
  };
}

export function useStudyRuns(scenarioId: string | null, versionId: string | null) {
  const position = usePagePosition(JSON.stringify([scenarioId, versionId]));
  const page = usePage(!!scenarioId && !!versionId, {
    scenarioId: scenarioId ?? undefined, versionId: versionId ?? undefined, cursor: position.cursor,
  });
  return {
    runs: page.data.runs,
    error: page.error,
    pending: page.pending,
    refresh: page.refresh,
    onRunUpdated: page.patch,
    previous: position.previous,
    next: () => position.advance(page.nextCursor),
    hasNext: !!page.nextCursor,
    number: position.number,
  };
}

function latestRun(a: LabRunRecord | undefined | null, b: LabRunRecord | undefined | null) {
  return a && (!b || a.updated_at > b.updated_at) ? a : b ?? null;
}

export function useRunQueue(enabled: boolean, active: boolean, search: string, selectedId: string | null) {
  const [mode, setMode] = useState<ScenarioMode | undefined>();
  const query = search.trim();
  const position = usePagePosition(JSON.stringify([query, mode]));
  const [revision, setRevision] = useState(0);
  const recent = usePage(enabled, {});
  const browsing = active && !!(position.cursor || query || mode);
  const filtered = usePage(enabled && browsing, { query, mode, cursor: position.cursor });
  const page = browsing ? filtered : recent;
  const [pinned, setPinned] = useState<LabRunRecord | null>(null);
  const [failure, setFailure] = useState<{ id: string; message: string } | null>(null);
  const selectedInPage = selectedId ? latestRun(
    recent.data.runs.find(row => row.lab_run_id === selectedId),
    page.data.runs.find(row => row.lab_run_id === selectedId),
  ) : null;
  const selected = latestRun(pinned?.lab_run_id === selectedId ? pinned : null, selectedInPage);
  const missing = enabled && active && selectedId && !selected ? selectedId : null;
  useEffect(() => {
    if (!enabled) setPinned(null);
    setFailure(null);
    if (!missing) return;
    const controller = new AbortController();
    void testlabApi.getRun(missing, controller.signal).then(run => {
      if (!controller.signal.aborted) setPinned(old => latestRun(old?.lab_run_id === missing ? old : null, run));
    }).catch(error => {
      if (!controller.signal.aborted) setFailure({
        id: missing, message: error instanceof Error ? error.message : "Nie udało się odczytać uruchomienia.",
      });
    });
    return () => controller.abort();
  }, [enabled, missing, revision]);

  const selection = useRef<string | null>(null);
  selection.current = enabled && active ? selectedId : null;
  const refreshRecent = recent.refresh;
  const refreshFiltered = filtered.refresh;
  const refresh = useCallback(() => {
    refreshRecent();
    refreshFiltered();
    setRevision(n => n + 1);
  }, [refreshRecent, refreshFiltered]);
  const patchRecent = recent.patch;
  const patchFiltered = filtered.patch;
  const onRunUpdated = useCallback((run: LabRunRecord) => {
    patchRecent(run);
    patchFiltered(run);
    if (selection.current === run.lab_run_id) {
      setPinned(old => latestRun(old?.lab_run_id === run.lab_run_id ? old : null, run));
    }
  }, [patchRecent, patchFiltered]);

  return {
    ...page,
    recent: recent.data.runs,
    recentError: recent.error,
    selected,
    selectedError: missing && failure?.id === missing ? failure.message : null,
    refresh,
    onRunUpdated,
    mode,
    setMode(next?: ScenarioMode) { position.reset(); setMode(next); },
    reset: position.reset,
    number: position.number,
    previous: position.previous,
    next() { position.advance(page.nextCursor); },
  };
}

export type RunQueue = ReturnType<typeof useRunQueue>;
