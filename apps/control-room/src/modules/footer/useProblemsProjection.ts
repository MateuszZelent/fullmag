"use client";

import { useMemo } from "react";

import {
  useGeometryDiagnosticsResource,
  useMeshBuildCurrent,
  useMeshBuildLatestSuccessful,
} from "@/kernel/resources/geometryLifecycleResources";
import {
  shouldLoadRuntimeCommandQueue,
  useCommandQueueResource,
} from "@/kernel/resources/studyRuntimeResources";
import { useSessionStatusSelector } from "@/kernel/resources/useSessionStatus";
import { useSimulationPreparation } from "@/kernel/resources/useSimulationPreparation";

import {
  buildProblemsProjection,
  type ProblemsProjectionModel,
} from "./operationsProblemsModel";

function resourceState(
  label: string,
  resource: { error: Error | null; status: string },
) {
  return { error: resource.error, label, status: resource.status };
}

export interface UseProblemsProjectionOptions {
  readonly enabled?: boolean;
  readonly includeGeometryDiagnostics?: boolean;
  readonly includeResourceGaps?: boolean;
}

export function useProblemsProjection(
  options: UseProblemsProjectionOptions = {},
): ProblemsProjectionModel {
  const enabled = options.enabled ?? true;
  const includeGeometryDiagnostics = options.includeGeometryDiagnostics ?? true;
  const includeResourceGaps = options.includeResourceGaps ?? true;

  const commandsRevision = useSessionStatusSelector(
    (resource) => resource.data?.resources?.commands_revision ?? null,
  );
  const commandQueue = useCommandQueueResource({
    enabled: shouldLoadRuntimeCommandQueue(
      enabled,
      commandsRevision === null
        ? null
        : { resources: { commands_revision: commandsRevision } },
    ),
  });
  const geometryDiagnostics = useGeometryDiagnosticsResource({
    enabled: enabled && includeGeometryDiagnostics,
  });
  const latestSuccessfulMesh = useMeshBuildLatestSuccessful({ enabled });
  const meshBuild = useMeshBuildCurrent({ enabled });
  const preparation = useSimulationPreparation({ enabled });

  const commandQueueData = commandQueue.data;
  const commandQueueError = commandQueue.error;
  const commandQueueStatus = commandQueue.status;
  const geometryDiagnosticsData = geometryDiagnostics.data;
  const geometryDiagnosticsError = geometryDiagnostics.error;
  const geometryDiagnosticsStatus = geometryDiagnostics.status;
  const latestSuccessfulMeshData = latestSuccessfulMesh.data;
  const latestSuccessfulMeshError = latestSuccessfulMesh.error;
  const latestSuccessfulMeshStatus = latestSuccessfulMesh.status;
  const meshBuildData = meshBuild.data;
  const meshBuildError = meshBuild.error;
  const meshBuildStatus = meshBuild.status;
  const preparationData = preparation.data;
  const preparationError = preparation.error;
  const preparationStatus = preparation.status;

  return useMemo(
    () =>
      buildProblemsProjection({
        commandQueue: commandQueueData,
        geometryDiagnostics: geometryDiagnosticsData,
        latestSuccessfulMesh: latestSuccessfulMeshData,
        meshBuild: meshBuildData,
        preparation: preparationData,
        resources: includeResourceGaps
          ? [
              resourceState("Commands", { error: commandQueueError, status: commandQueueStatus }),
              resourceState("Geometry diagnostics", {
                error: geometryDiagnosticsError,
                status: geometryDiagnosticsStatus,
              }),
              resourceState("Latest successful mesh", {
                error: latestSuccessfulMeshError,
                status: latestSuccessfulMeshStatus,
              }),
              resourceState("Mesh builds", { error: meshBuildError, status: meshBuildStatus }),
              resourceState("Preparation", { error: preparationError, status: preparationStatus }),
            ]
          : [],
      }),
    [
      commandQueueData,
      commandQueueError,
      commandQueueStatus,
      geometryDiagnosticsData,
      geometryDiagnosticsError,
      geometryDiagnosticsStatus,
      includeResourceGaps,
      latestSuccessfulMeshData,
      latestSuccessfulMeshError,
      latestSuccessfulMeshStatus,
      meshBuildData,
      meshBuildError,
      meshBuildStatus,
      preparationData,
      preparationError,
      preparationStatus,
    ],
  );
}
