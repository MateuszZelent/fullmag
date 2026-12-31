import { useCallback } from "react";

import { ControlRoomApiError } from "@/kernel/api/ControlRoomApi";
import type { TableListResource, TableRowsResource } from "@/kernel/api/apiTypes";
import { useKernel } from "@/kernel/KernelContext";
import { useResource } from "@/kernel/resources/useResource";
import { browseWorkspaceDirectory, fetchRunScopedTableRows, listRunScopedTables } from "@/shared/domain/analysis/trajectoryPostprocessingApi";

import { workspaceItemDetailResourceKey } from "../model/useWorkspaceItems";
import { metaString, type ApiWorkspaceItem } from "../model/workspaceApiTypes";
import { choosePreviewColumns } from "./AnalyzeSection.model";

interface PreviewTable {
  readonly revision: string;
  readonly table: TableRowsResource | null;
}

const PREVIEW_POINTS = 384;

/**
 * Sessionless, folder-scoped reads only. Refresh with the selected workspace
 * item and keep its last response visible if a later refresh fails.
 */
export function useAnalyzePreview(item: ApiWorkspaceItem | undefined) {
  const { api } = useKernel();
  const id = item?.id ?? "";
  const path = item?.path ?? "";
  const run = (item && metaString(item, "run_id")) || id;
  const load = useCallback(async ({ signal }: { signal: AbortSignal }): Promise<PreviewTable> => {
    if (!id || !path.trim()) throw new Error("The result has no indexed folder.");
    const target = { api, sessionless: true };
    // Check the indexed root first. Only inspect the legacy final-stage
    // directory if the server actually lists it.
    const folders = [path];
    const revisions: number[] = [];
    for (const folder of folders) {
      signal.throwIfAborted();
      let catalog: TableListResource;
      try {
        catalog = await listRunScopedTables(run, { folder_path: folder }, target, { signal });
      } catch (error) {
        if (folder !== path && error instanceof ControlRoomApiError &&
          error.status === 400 && error.code === "path_not_found") break;
        throw error;
      }
      revisions.push(catalog.revision);
      for (const entry of catalog.tables) {
        if (!entry.total_rows) continue;
        const columns = choosePreviewColumns(entry.columns);
        if (!columns.length) continue;
        signal.throwIfAborted();
        const table = await fetchRunScopedTableRows(
          run,
          entry.table_id,
          {
            folder_path: folder,
            columns: columns.map((column) => column.column_id).join(","),
            target_points: PREVIEW_POINTS,
          },
          target,
          { signal },
        );
        if (table.resync_required || table.table_id !== entry.table_id) {
          throw new Error("The saved table changed. Refresh its preview.");
        }
        if (table.rows.length > PREVIEW_POINTS * 2) throw new Error("The table exceeds the preview limit. Open the full result.");
        return { revision: [...revisions, entry.table_id, table.schema_revision, table.revision].join(":"), table };
      }
      if (folder === path && !/(?:^|[\\/])artifacts[\\/]*$/i.test(path)) {
        const listing = await browseWorkspaceDirectory(path, target, { signal });
        const stage = listing.entries.find((entry) =>
          entry.name === "artifacts" && (entry.kind === "dir" || entry.kind === "run_dir" || entry.kind === "zarr")
        );
        if (stage) folders.push(stage.path);
      }
    }
    return { revision: revisions.join(":"), table: null };
  }, [api, id, path, run]);

  return useResource<PreviewTable>({
    enabled: Boolean(item),
    resourceKey: "workspace:analyze-preview:" + JSON.stringify([id, path, run, item?.modifiedAt, item?.sizeBytes]),
    revisionKey: workspaceItemDetailResourceKey(id),
    resolveRevision: (data) => data.revision,
    abortStaleInflight: true,
    notifyOnError: false,
    retryPolicy: null,
    load,
  });
}
