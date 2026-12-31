"use client";

import { useEffect, useRef, useState } from "react";
import type { MeshAirboxEstimateResource } from "../api/apiTypes";
import { ControlRoomApiError } from "../api/ControlRoomApi";
import { useKernel } from "../KernelContext";
import { publishCommittedSceneResource } from "./geometryLifecycleResources";

type EstimateState =
  | { status: "pending" }
  | { status: "ready"; result: MeshAirboxEstimateResource }
  | { status: "error"; message: string };

function isRevisionConflictError(error: unknown): boolean {
  if (error instanceof ControlRoomApiError) {
    return (
      error.status === 409 ||
      error.code === "revision_conflict" ||
      error.code === "scene_revision_conflict" ||
      error.code === "revision_mismatch"
    );
  }
  return (
    error !== null &&
    typeof error === "object" &&
    "status" in error &&
    (error as { status?: unknown }).status === 409
  );
}

function readSceneRevision(scene: unknown): number | null {
  if (!scene || typeof scene !== "object") return null;
  const rec = scene as Record<string, unknown>;
  if (typeof rec.revision === "number" && Number.isFinite(rec.revision)) {
    return rec.revision;
  }
  if (typeof rec.scene_revision === "number" && Number.isFinite(rec.scene_revision)) {
    return rec.scene_revision;
  }
  return null;
}

/** User-initiated calculation. A new revision never starts a pilot on its own. */
export function useAirboxEstimate(
  sessionScopeKey: string | undefined,
  revision: number | null,
  includeMeshProposal = false,
) {
  const { api, resources } = useKernel();
  const active = useRef<AbortController | null>(null);
  const activeRevisions = useRef<{ scope: string; requested: number; effective: number } | null>(null);
  const [estimate, setEstimate] = useState<{
    scope: string;
    revision: number;
    requestedRevision: number;
    value: EstimateState;
  } | null>(null);

  useEffect(() => {
    const tracked = activeRevisions.current;
    if (
      tracked &&
      tracked.scope === sessionScopeKey &&
      revision !== null &&
      (tracked.requested === revision || tracked.effective === revision)
    ) {
      return;
    }
    active.current?.abort();
    active.current = null;
    activeRevisions.current = null;
  }, [sessionScopeKey, revision]);

  useEffect(() => () => {
    active.current?.abort();
    active.current = null;
    activeRevisions.current = null;
  }, []);

  function dismiss() {
    active.current?.abort();
    active.current = null;
    activeRevisions.current = null;
    setEstimate(null);
  }

  async function request() {
    if (!sessionScopeKey || revision === null || active.current) return;
    const controller = new AbortController();
    active.current = controller;
    activeRevisions.current = { scope: sessionScopeKey, requested: revision, effective: revision };
    const publish = (effectiveRevision: number, value: EstimateState) => {
      if (!controller.signal.aborted) {
        setEstimate({
          scope: sessionScopeKey,
          revision: effectiveRevision,
          requestedRevision: revision,
          value,
        });
      }
    };
    publish(revision, { status: "pending" });
    try {
      let effectiveRevision = revision;
      let result: MeshAirboxEstimateResource;
      try {
        result = await api.meshing.estimateAirbox(
          {
            expected_scene_revision: effectiveRevision,
            ...(includeMeshProposal && { include_mesh_proposal: true }),
          },
          { sessionScopeKey, signal: controller.signal },
        );
      } catch (firstError) {
        if (
          controller.signal.aborted ||
          !isRevisionConflictError(firstError) ||
          typeof api.model?.scene !== "function"
        ) {
          throw firstError;
        }
        // MO-8: resync authoritative scene revision and retry once cleanly on 409.
        const freshScene = await api.model.scene({
          sessionScopeKey,
          signal: controller.signal,
        });
        const freshRevision = readSceneRevision(freshScene);
        if (freshRevision === null) {
          throw firstError;
        }
        effectiveRevision = freshRevision;
        activeRevisions.current = { scope: sessionScopeKey, requested: revision, effective: freshRevision };
        if (resources && typeof resources.getRevision === "function") {
          publishCommittedSceneResource(
            resources,
            freshScene,
            freshRevision,
            undefined,
            true,
            sessionScopeKey,
            api.resourceCacheScope,
          );
        }
        result = await api.meshing.estimateAirbox(
          {
            expected_scene_revision: freshRevision,
            ...(includeMeshProposal && { include_mesh_proposal: true }),
          },
          { sessionScopeKey, signal: controller.signal },
        );
      }
      if (result.scene_revision !== effectiveRevision) {
        throw new Error("The scene changed. Estimate the airbox again.");
      }
      if (includeMeshProposal && !result.mesh_proposal) {
        throw new Error("The pilot did not return mesh targets. Run the preview again.");
      }
      publish(effectiveRevision, { status: "ready", result });
    } catch (error) {
      publish(revision, {
        status: "error",
        message: error instanceof Error ? error.message : String(error),
      });
    } finally {
      if (active.current === controller) {
        active.current = null;
        activeRevisions.current = null;
      }
    }
  }

  const state =
    estimate &&
    estimate.scope === sessionScopeKey &&
    (estimate.revision === revision || estimate.requestedRevision === revision)
      ? estimate.value
      : null;
  return { state, request, dismiss };
}
