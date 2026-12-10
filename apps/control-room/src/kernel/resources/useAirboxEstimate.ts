"use client";

import { useEffect, useRef, useState } from "react";
import type { MeshAirboxEstimateResource } from "../api/apiTypes";
import { useKernel } from "../KernelContext";

type EstimateState =
  | { status: "pending" }
  | { status: "ready"; result: MeshAirboxEstimateResource }
  | { status: "error"; message: string };

/** User-initiated calculation. A new revision never starts a pilot on its own. */
export function useAirboxEstimate(sessionScopeKey: string | undefined, revision: number | null) {
  const { api } = useKernel();
  const active = useRef<AbortController | null>(null);
  const [estimate, setEstimate] = useState<{
    scope: string;
    revision: number;
    value: EstimateState;
  } | null>(null);

  useEffect(() => () => {
    active.current?.abort();
    active.current = null;
  }, [sessionScopeKey, revision]);

  async function request() {
    if (!sessionScopeKey || revision === null || active.current) return;
    const controller = new AbortController();
    active.current = controller;
    const publish = (value: EstimateState) => {
      if (!controller.signal.aborted) setEstimate({ scope: sessionScopeKey, revision, value });
    };
    publish({ status: "pending" });
    try {
      const result = await api.meshing.estimateAirbox(
        { expected_scene_revision: revision },
        { sessionScopeKey, signal: controller.signal },
      );
      if (result.scene_revision !== revision) {
        throw new Error("The scene changed. Estimate the airbox again.");
      }
      publish({ status: "ready", result });
    } catch (error) {
      publish({ status: "error", message: error instanceof Error ? error.message : String(error) });
    } finally {
      if (active.current === controller) active.current = null;
    }
  }

  const state = estimate && estimate.scope === sessionScopeKey && estimate.revision === revision
    ? estimate.value
    : null;
  return { state, request };
}
