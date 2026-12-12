import { useCallback, useEffect, useRef, useState } from "react";

import type { LabRunRecord, ScenarioMode } from "@testlab/contracts";
import { testlabApi } from "../api/client";
import { patchRunPage, RUN_PAGE_SIZE, type RunPage } from "../model/runQueue";

const EMPTY: RunPage = { runs: [], next_cursor: null };
type Reply = { key: string; page: RunPage; error?: string };

function usePage(active: boolean, query: string, mode: ScenarioMode | undefined, cursor: string | null, revision: number) {
  const [reply, setReply] = useState<Reply>();
  const [pending, setPending] = useState(false);
  const key = JSON.stringify([query, mode, cursor]);
  useEffect(() => {
    if (!active) {
      setReply(undefined);
      setPending(false);
      return;
    }
    const controller = new AbortController();
    const signal = controller.signal;
    setPending(true);
    const timer = window.setTimeout(() => {
      void testlabApi.listRunPage({ limit: RUN_PAGE_SIZE, query, mode, cursor, signal })
        .then(page => {
          if (!signal.aborted) setReply({ key, page });
        })
        .catch(error => {
          if (signal.aborted) return;
          setReply(old => ({
            key, page: old?.key === key ? old.page : EMPTY,
            error: error instanceof Error ? error.message : "Nie udało się odczytać kolejki.",
          }));
        })
        .finally(() => { if (!signal.aborted) setPending(false); });
    }, query ? 220 : 0);
    return () => {
      window.clearTimeout(timer);
      controller.abort();
    };
  }, [active, key, query, mode, cursor, revision]);

  const patch = useCallback((run: LabRunRecord) => {
    setReply(old => {
      if (!old) return old;
      const page = patchRunPage(old.page, run);
      return page === old.page ? old : { ...old, page };
    });
  }, []);
  const current = reply?.key === key ? reply : null;
  return { data: current?.page ?? EMPTY, pending: pending || (active && !current), error: current?.error, patch };
}

export function useRunQueue(enabled: boolean, active: boolean, search: string, selectedId: string | null) {
  const [mode, setMode] = useState<ScenarioMode | undefined>();
  const query = search.trim();
  const scope = JSON.stringify([query, mode]);
  const [position, setPosition] = useState({ scope, cursors: [] as string[] });
  const cursors = position.scope === scope ? position.cursors : [];
  const cursor = cursors.at(-1) ?? null;
  const [revision, setRevision] = useState(0);
  const [headRevision, setHeadRevision] = useState(0);
  const refresh = useCallback(() => setRevision(n => n + 1), []);
  const recent = usePage(enabled, "", undefined, null, revision + headRevision);
  const browsing = active && !!(cursor || query || mode);
  const filtered = usePage(enabled && browsing, query, mode, cursor, revision + (cursor ? 0 : headRevision));
  const page = browsing ? filtered : recent;
  const selectedInPage = selectedId
    ? page.data.runs.find(row => row.lab_run_id === selectedId) ??
      recent.data.runs.find(row => row.lab_run_id === selectedId)
    : null;
  const [pinned, setPinned] = useState<LabRunRecord | null>(null);
  const [failure, setFailure] = useState<{ id: string; message: string } | null>(null);
  const selected = pinned && pinned.lab_run_id === selectedId &&
    (!selectedInPage || pinned.updated_at > selectedInPage.updated_at) ? pinned : selectedInPage ?? null;
  const missing = enabled && active && selectedId && !selected ? selectedId : null;
  useEffect(() => {
    if (!enabled) setPinned(null);
    setFailure(null);
    if (!missing) return;
    const controller = new AbortController();
    void testlabApi.getRun(missing, controller.signal).then(run => {
      if (!controller.signal.aborted) setPinned(run);
    }).catch(error => {
      if (!controller.signal.aborted) setFailure({
        id: missing, message: error instanceof Error ? error.message : "Nie udało się odczytać uruchomienia.",
      });
    });
    return () => controller.abort();
  }, [enabled, missing, revision]);

  const observing = useRef(enabled);
  observing.current = enabled;
  const latest = useRef(recent.data);
  latest.current = recent.data;
  const timer = useRef<number | null>(null);
  useEffect(() => () => {
    if (timer.current !== null) window.clearTimeout(timer.current);
    timer.current = null;
  }, [enabled]);
  const patchRecent = recent.patch;
  const patchFiltered = filtered.patch;
  const onRunUpdated = useCallback((run: LabRunRecord) => {
    if (!observing.current) return;
    patchRecent(run);
    patchFiltered(run);
    setPinned(old => old?.lab_run_id === run.lab_run_id && old.updated_at <= run.updated_at ? run : old);
    const head = latest.current.runs;
    if (timer.current === null && !head.some(row => row.lab_run_id === run.lab_run_id) &&
        (head.length < RUN_PAGE_SIZE || run.created_at >= head[head.length - 1]!.created_at)) {
      timer.current = window.setTimeout(() => {
        timer.current = null;
        setHeadRevision(n => n + 1);
      }, 500);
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
    setMode(next?: ScenarioMode) { setPosition({ scope, cursors: [] }); setMode(next); },
    reset() { setPosition({ scope, cursors: [] }); },
    number: cursors.length + 1,
    previous() { setPosition({ scope, cursors: cursors.slice(0, -1) }); },
    next() {
      const next = page.data.next_cursor;
      if (next) setPosition({ scope, cursors: [...cursors, next] });
    },
  };
}

export type RunQueue = ReturnType<typeof useRunQueue>;
