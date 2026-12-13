import { useEffect, useState } from "react";

/**
 * The memoized request identifies one set of filters. A refresh may keep that
 * response on screen, but changing the study, attempt or filters never can.
 */
export function useResultRequest<T>(
  request: () => Promise<T>,
  revision: string | number,
  enabled = true,
) {
  const [response, setResponse] = useState<{
    request: () => Promise<T>;
    revision: string | number;
    data: T | null;
    error: string | null;
  } | null>(null);
  const sameRequest = response?.request === request;
  const current = sameRequest && response.revision === revision;

  useEffect(() => {
    if (!enabled || current) return;
    let active = true;
    void request().then(
      data => {
        if (active) setResponse({ request, revision, data, error: null });
      },
      reason => {
        if (!active) return;
        const error = reason instanceof Error ? reason.message : "Nie udało się pobrać danych.";
        setResponse(previous => ({ request, revision, data: previous?.data ?? null, error }));
      },
    );
    return () => { active = false; };
  }, [request, revision, enabled, current]);

  return {
    data: sameRequest && !response.error ? response.data : null,
    // Keep select options available after an error, never the outdated measurements.
    lastSuccess: response?.data ?? null,
    error: current ? response.error : null,
    loading: enabled && !current,
  };
}
