import type { WoodpileParams } from "@/shared/domain/geometry/woodpile";

import type {
  AuthoringTransactionRequest,
  AuthoringTransactionResponse,
  CommandDetailResource,
  CommandResponse,
  ObjectGeometryPatchRequest,
  ObjectPatchRequest,
  RequestOptions,
  SceneResource,
  StructuredCommandRequest,
} from "../api/apiTypes";

type CreateObjectTransaction = Extract<
  AuthoringTransactionRequest,
  { kind: "create_object" }
>;
type CommitObjectTransformTransaction = Extract<
  AuthoringTransactionRequest,
  { kind: "commit_object_transform" }
>;
type DeleteObjectTransaction = Extract<
  AuthoringTransactionRequest,
  { kind: "delete_object" }
>;
type MeshBuildCommand = Extract<StructuredCommandRequest, { kind: "mesh_build" }>;

interface GeometryTransactionApi {
  model: {
    commitTransaction: (
      request: AuthoringTransactionRequest,
      options?: RequestOptions,
    ) => Promise<AuthoringTransactionResponse>;
  };
}

interface SimulationCommandApi {
  commands: {
    submit: (
      request: StructuredCommandRequest,
      options?: RequestOptions,
    ) => Promise<CommandResponse>;
  };
}

export type PrimitiveDraftKind = "Box" | "Cylinder" | "Sphere" | "Woodpile";

export interface PrimitiveDraft {
  woodpile?: WoodpileParams;
  cylinder?: {
    axis: [number, number, number];
    height: number;
    radius: number;
  };
  dimensions: [number, number, number] | null;
  errors: Readonly<Record<string, string>>;
  kind: PrimitiveDraftKind;
  translation: [number, number, number] | null;
}

type PrimitiveDraftListener = () => void;

class PrimitiveDraftOverlayStore {
  private listeners = new Set<PrimitiveDraftListener>();
  private snapshot: PrimitiveDraft | null = null;

  readonly getSnapshot = (): PrimitiveDraft | null => this.snapshot;
  readonly getServerSnapshot = (): null => null;
  readonly subscribe = (listener: PrimitiveDraftListener): (() => void) => {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  };

  publish(draft: PrimitiveDraft): void {
    this.snapshot = draft;
    this.emit();
  }

  clear(): void {
    if (this.snapshot === null) return;
    this.snapshot = null;
    this.emit();
  }

  private emit(): void {
    for (const listener of this.listeners) listener();
  }
}

/** Inspector-owned draft overlay; never stores a committed SceneDocument. */
export const primitiveDraftOverlayStore = new PrimitiveDraftOverlayStore();

export interface MeshCommandTerminalOptions {
  baseMeshRevision?: number | null;
  allowSameMeshRevision?: boolean;
  confirmSameMeshRevision?: (detail: CommandDetailResource, revision: number) => Promise<boolean>;
  pollDelaysMs?: readonly number[];
  isCurrentSessionScope?: () => boolean;
  requestOptions?: RequestOptions;
}

export type MeshCommandObservation =
  | "waiting"
  | "disconnected"
  | "publication-unconfirmed";

export type MeshCommandTerminalResult = {
  commandId: string;
  message?: string;
} & (
  | {
      detail: CommandDetailResource;
      observation?: never;
      status: "completed" | "failed";
    }
  | {
      detail: CommandDetailResource | null;
      observation?: never;
      status: "cancelled";
    }
  | {
      detail: CommandDetailResource | null;
      observation: MeshCommandObservation;
      status: "pending";
    }
);

const DEFAULT_MESH_COMMAND_POLL_DELAYS_MS: readonly number[] = [
  0,
  100,
  250,
  500,
  750,
  1000,
  1500,
  2000,
  2500,
  3000,
  4000,
  5000,
  ...Array.from({ length: 48 }, () => 5000),
];

function commandStatus(detail: CommandDetailResource): string {
  const lifecycle = detail.status?.toLowerCase();
  const outcome = detail.completion_status?.toLowerCase();
  // A cancelled mesh build is a completed command with a cancelled outcome.
  if (lifecycle === "completed" && (outcome === "cancelled" || outcome === "failed")) return outcome;
  return lifecycle || outcome || "";
}

function waitForMeshPoll(delay: number, signal?: AbortSignal): Promise<void> {
  if (signal?.aborted) return Promise.resolve();
  return new Promise<void>((resolve) => {
    const finish = () => {
      clearTimeout(timer);
      signal?.removeEventListener("abort", finish);
      resolve();
    };
    const timer = setTimeout(finish, delay);
    signal?.addEventListener("abort", finish, { once: true });
  });
}

function publishedMeshRevision(
  detail: CommandDetailResource,
): number | null {
  const invalidation = detail.resource_invalidations?.find((entry) => {
    const key = entry.resource_key;
    return (
      key === "meshing/shared-domain/manifest" ||
      key === "data/domain/topology" ||
      (key.startsWith("meshing/objects/") && key.endsWith("/topology"))
    );
  });
  return invalidation?.revision ?? null;
}

/**
 * Await the authoritative HTTP command resource. A 202/accepted response is
 * only submission acknowledgement and can never be reported as completion.
 */
export async function awaitMeshCommandTerminal(
  api: {
    detail: (
      commandId: string,
      options?: RequestOptions,
    ) => Promise<CommandDetailResource>;
  },
  commandId: string,
  options: MeshCommandTerminalOptions = {},
): Promise<MeshCommandTerminalResult> {
  const schedule = (options.pollDelaysMs ?? DEFAULT_MESH_COMMAND_POLL_DELAYS_MS).values();
  let lastDetail: CommandDetailResource | null = null;

  // A long build can outlive the initial polling schedule. Only a live,
  // session-owned observer may continue. Explicit budgets (including a
  // single reconciliation read) and disconnected observations stay finite.
  for (;;) {
    const scheduled = schedule.next();
    if (scheduled.done && (
      options.pollDelaysMs !== undefined ||
      !options.isCurrentSessionScope ||
      !lastDetail ||
      !["queued", "accepted", "dispatched", "running"].includes(commandStatus(lastDetail))
    )) break;
    const delay = scheduled.done ? 10_000 : scheduled.value;
    const signal = options.requestOptions?.signal;
    if (delay > 0) await waitForMeshPoll(delay, signal);
    if (signal?.aborted || options.isCurrentSessionScope?.() === false) break;
    let detail: CommandDetailResource;
    try {
      detail = options.requestOptions
        ? await api.detail(commandId, options.requestOptions)
        : await api.detail(commandId);
    } catch (error) {
      const statusCode =
        error && typeof error === "object" && "status" in error
          ? (error as { status?: unknown }).status
          : null;
      if (statusCode === 404) {
        return {
          commandId,
          detail: lastDetail,
          message: "Mesh command is no longer available. Its outcome is unconfirmed; check command history before starting another build.",
          observation: "publication-unconfirmed",
          status: "pending",
        };
      }
      return {
        commandId,
        detail: lastDetail,
        message: error instanceof Error
          ? `Mesh command observation disconnected: ${error.message}. The build outcome has not been confirmed yet.`
          : "Mesh command observation disconnected. The build outcome has not been confirmed yet.",
        observation: "disconnected",
        status: "pending",
      };
    }
    if (signal?.aborted || options.isCurrentSessionScope?.() === false) break;
    if (detail.command_id !== commandId) {
      return {
        commandId,
        detail: lastDetail,
        message: "The command resource identity does not match this mesh build.",
        observation: "publication-unconfirmed",
        status: "pending",
      };
    }
    lastDetail = detail;
    const status = commandStatus(detail);
    if (status === "failed" || status === "rejected") {
      return {
        commandId,
        detail,
        message: detail.error ?? detail.reason ?? "Mesh build failed.",
        status: "failed",
      };
    }
    if (status === "cancelled") {
      return {
        commandId,
        detail,
        message: detail.error ?? detail.reason ?? "Mesh build was cancelled.",
        status: "cancelled",
      };
    }
    if (status !== "completed") continue;

    const meshRevision = publishedMeshRevision(detail);
    const baseMeshRevision = options.baseMeshRevision ?? null;
    if (
      meshRevision == null ||
      (baseMeshRevision != null && (meshRevision < baseMeshRevision ||
        (meshRevision === baseMeshRevision && !options.allowSameMeshRevision &&
          !(await options.confirmSameMeshRevision?.(detail, meshRevision)))))
    ) {
      return {
        commandId,
        detail,
        message:
          "Mesh command completion is unconfirmed: no new mesh revision was published.",
        observation: "publication-unconfirmed",
        status: "pending",
      };
    }
    if (signal?.aborted || options.isCurrentSessionScope?.() === false) break;
    return { commandId, detail, status: "completed" };
  }

  return {
    commandId,
    detail: lastDetail,
    message: "Mesh build is still pending. Observation paused; resume to check the same command.",
    observation: "waiting",
    status: "pending",
  };
}

function commitTransaction(
  api: GeometryTransactionApi,
  request: AuthoringTransactionRequest,
  options?: RequestOptions,
): Promise<AuthoringTransactionResponse> {
  return options === undefined
    ? api.model.commitTransaction(request)
    : api.model.commitTransaction(request, options);
}

export function createObjectTransaction(
  api: GeometryTransactionApi,
  request: Omit<CreateObjectTransaction, "kind">,
  options?: RequestOptions,
): Promise<AuthoringTransactionResponse> {
  return commitTransaction(
    api,
    {
      ...request,
      kind: "create_object",
    },
    options,
  );
}

export function patchObjectGeometryTransaction(
  api: GeometryTransactionApi,
  objectId: string,
  request: ObjectGeometryPatchRequest,
  options?: RequestOptions,
): Promise<AuthoringTransactionResponse> {
  return commitTransaction(
    api,
    {
      ...request,
      kind: "patch_object_geometry",
      object_id: objectId,
    },
    options,
  );
}

export function patchObjectTransaction(
  api: {
    model: {
      patchObject: (
        objectId: string,
        request: ObjectPatchRequest,
        options?: RequestOptions,
      ) => Promise<SceneResource>;
    };
  },
  objectId: string,
  request: ObjectPatchRequest,
  options?: RequestOptions,
): Promise<SceneResource> {
  return api.model.patchObject(objectId, request, options);
}

export function commitObjectTransformTransaction(
  api: GeometryTransactionApi,
  objectId: string,
  request: Omit<CommitObjectTransformTransaction, "kind" | "object_id">,
  options?: RequestOptions,
): Promise<AuthoringTransactionResponse> {
  return commitTransaction(
    api,
    {
      ...request,
      kind: "commit_object_transform",
      object_id: objectId,
    },
    options,
  );
}

export function deleteObjectTransaction(
  api: GeometryTransactionApi,
  objectId: string,
  request: Omit<DeleteObjectTransaction, "kind" | "object_id"> = {},
  options?: RequestOptions,
): Promise<AuthoringTransactionResponse> {
  return commitTransaction(
    api,
    {
      ...request,
      kind: "delete_object",
      object_id: objectId,
    },
    options,
  );
}

export type BooleanCombineOp =
  | "union"
  | "subtract"
  | "intersect"
  | "xor"
  | "imprint_regions";

export type BooleanOperandOp = "union" | "subtract" | "intersect" | "xor";

export type BooleanRegionMergePolicy =
  | "keep_target_only"
  | "promote_tools_to_regions";

export interface BooleanCombineObjectsRequest {
  base_revision: number;
  op: BooleanCombineOp;
  target_object_id: string;
  tool_object_ids: readonly string[];
  keep_tools?: boolean;
  region_merge_policy?: BooleanRegionMergePolicy;
}

export interface UpdateBooleanOperandsRequest {
  base_revision: number;
  object_id: string;
  op?: BooleanOperandOp;
  reorder_operand_ids?: readonly string[];
  toggle_operand?: { operand_id: string; enabled: boolean };
  remove_operand_id?: string;
  add_operand?: {
    label: string;
    geometry: Record<string, unknown>;
    transform?: Record<string, unknown>;
  };
}

export interface SeparateObjectRequest {
  base_revision: number;
  object_id: string;
  mode: "extract_operand" | "split_by_plane";
  operand_id?: string;
  keep_in_boolean?: boolean;
  plane_origin_m?: readonly [number, number, number];
  plane_normal?: readonly [number, number, number];
}

export interface DuplicateObjectsRequest {
  base_revision: number;
  object_ids: readonly string[];
  offset_m?: readonly [number, number, number];
  copy_regions?: boolean;
}

export interface ApplyArray3DRequest {
  base_revision: number;
  object_id: string;
  target_operand_id?: string;
  axes: import("./array3dModel").Array3DAxes;
  merge_overlapping?: boolean;
  realization: import("./array3dModel").ArrayRealizationMode;
}

export function booleanCombineObjectsTransaction(
  api: GeometryTransactionApi,
  request: BooleanCombineObjectsRequest,
  options?: RequestOptions,
): Promise<AuthoringTransactionResponse> {
  return commitTransaction(
    api,
    {
      ...request,
      kind: "boolean_combine_objects",
    } as unknown as AuthoringTransactionRequest,
    options,
  );
}

export function updateBooleanOperandsTransaction(
  api: GeometryTransactionApi,
  request: UpdateBooleanOperandsRequest,
  options?: RequestOptions,
): Promise<AuthoringTransactionResponse> {
  return commitTransaction(
    api,
    {
      ...request,
      kind: "update_boolean_operands",
    } as unknown as AuthoringTransactionRequest,
    options,
  );
}

export function separateObjectTransaction(
  api: GeometryTransactionApi,
  request: SeparateObjectRequest,
  options?: RequestOptions,
): Promise<AuthoringTransactionResponse> {
  return commitTransaction(
    api,
    {
      ...request,
      kind: "separate_object",
    } as unknown as AuthoringTransactionRequest,
    options,
  );
}

export function duplicateObjectsTransaction(
  api: GeometryTransactionApi,
  request: DuplicateObjectsRequest,
  options?: RequestOptions,
): Promise<AuthoringTransactionResponse> {
  return commitTransaction(
    api,
    {
      ...request,
      kind: "duplicate_objects",
    } as unknown as AuthoringTransactionRequest,
    options,
  );
}

export function applyArray3DTransaction(
  api: GeometryTransactionApi,
  request: ApplyArray3DRequest,
  options?: RequestOptions,
): Promise<AuthoringTransactionResponse> {
  return commitTransaction(
    api,
    {
      ...request,
      kind: "apply_array_3d",
    } as unknown as AuthoringTransactionRequest,
    options,
  );
}

export function submitObjectMeshBuild(
  api: SimulationCommandApi,
  objectId: string,
  reason?: string,
  options?: RequestOptions,
): Promise<CommandResponse> {
  const command: MeshBuildCommand = {
    kind: "mesh_build",
    mesh_target: { kind: "object_mesh", object_id: objectId },
    ...(reason ? { mesh_reason: reason } : {}),
  };
  return options === undefined
    ? api.commands.submit(command)
    : api.commands.submit(command, options);
}
