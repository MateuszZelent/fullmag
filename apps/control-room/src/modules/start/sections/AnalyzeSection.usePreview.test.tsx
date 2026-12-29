import { renderToStaticMarkup } from "react-dom/server";
import { beforeEach, describe, expect, it, vi } from "vitest";

import type { TableColumnMeta, TableRowsResource } from "@/kernel/api/apiTypes";
import { ControlRoomApiError } from "@/kernel/api/ControlRoomApi";
import { useResource } from "@/kernel/resources/useResource";
import { fetchRunScopedTableRows, listRunScopedTables } from "@/shared/domain/analysis/trajectoryPostprocessingApi";

import { apiItem } from "../model/__fixtures__/workspaceApi";

import { useAnalyzePreview } from "./AnalyzeSection.usePreview";

vi.mock("@/kernel/KernelContext", () => ({ useKernel: () => ({ api: {} }) }));
vi.mock("@/kernel/resources/useResource", () => ({ useResource: vi.fn() }));
vi.mock("@/shared/domain/analysis/trajectoryPostprocessingApi", () => ({
  listRunScopedTables: vi.fn(),
  fetchRunScopedTableRows: vi.fn(),
}));

const result = apiItem({ id: "result-1", kind: "result", path: "/results/sweep.zarr", meta: { run_id: "run-1" } });
const time: TableColumnMeta = {
  column_id: "t", label: "Time", unit: "s", quantity_id: "time",
  dimension: "time", value_type: "float", scope: "global",
};
const column: TableColumnMeta = {
  ...time, column_id: "mx", label: "mx", quantity_id: "magnetization", unit: "1", dimension: "dimensionless",
};
const entry = {
  table_id: "signals", revision: 1, total_rows: 12_000, schema_revision: 1,
  columns: [time, column], rows_href: "", binary_rows_href: "", columns_href: "",
};
const rows: TableRowsResource = {
  ...entry, rows: [[0, 0.1]], returned_rows: 1, cursor_start: 1, cursor_end: 1, resync_required: false,
};

function Probe({ item }: { readonly item: typeof result }) {
  useAnalyzePreview(item);
  return null;
}

function read(item = result) {
  renderToStaticMarkup(<Probe item={item} />);
  const [resource] = vi.mocked(useResource).mock.calls.at(-1)!;
  const signal = new AbortController().signal;
  return { resource, signal, request: resource.load({ resourceKey: resource.resourceKey, signal }) };
}

describe("Saved table preview transport", () => {
  beforeEach(() => { vi.clearAllMocks(); });

  it("only requests a bounded projection from the selected folder and forwards cancellation to both reads", async () => {
    vi.mocked(listRunScopedTables).mockResolvedValueOnce({
      revision: 3, tables: [{ ...entry, table_id: "no-time", columns: [column] }, entry],
    });
    vi.mocked(fetchRunScopedTableRows).mockResolvedValueOnce(rows);
    const { request, signal, resource } = read();
    await expect(request).resolves.toMatchObject({ table: rows });
    expect(resource.revisionKey).toBe("workspace:item:result-1");
    expect(listRunScopedTables).toHaveBeenCalledTimes(1);
    expect(listRunScopedTables).toHaveBeenCalledWith(
      "run-1", { folder_path: result.path }, expect.objectContaining({ sessionless: true }), { signal },
    );
    expect(fetchRunScopedTableRows).toHaveBeenCalledWith(
      "run-1", "signals", { folder_path: result.path, columns: "t,mx", target_points: 384 },
      expect.objectContaining({ sessionless: true }), { signal },
    );
  });

  it("does not display stale rows after a resync request or an unexpected table ID", async () => {
    for (const patch of [{ resync_required: true }, { table_id: "unrelated" }]) {
      vi.mocked(listRunScopedTables).mockResolvedValueOnce({ revision: 1, tables: [entry] });
      vi.mocked(fetchRunScopedTableRows).mockResolvedValueOnce({ ...rows, ...patch });
      await expect(read().request).rejects.toThrow("saved table changed");
    }
  });

  it.each([
    { path: "/results/sweep.zarr", folder: "/results/sweep.zarr/artifacts", runId: "run-1" },
    { path: "C:\\data\\sweep.results\\", folder: "C:\\data\\sweep.results\\artifacts", runId: undefined },
  ])("reads the final-stage scalars.csv from $path with the same folder and run for both requests", async ({ path, folder, runId }) => {
    const item = { ...result, path, meta: { run_id: runId } };
    const columns = [
      { ...time, column_id: "time" }, { ...time, column_id: "solver_dt" }, column,
      { ...column, column_id: "my" }, { ...column, column_id: "mz" },
      { ...column, column_id: "E_total", unit: "J" },
    ];
    const saved = { ...entry, table_id: "default", columns };
    const preview = { ...rows, table_id: "default", columns: columns.filter((col) => col.column_id !== "solver_dt"),
      rows: [[1e-9, 0.1, 0.2, 0.3, 5e-18]] };
    vi.mocked(listRunScopedTables)
      .mockResolvedValueOnce({ revision: 0, tables: [] })
      .mockResolvedValueOnce({ revision: 2, tables: [saved] });
    vi.mocked(fetchRunScopedTableRows).mockResolvedValueOnce(preview);
    const { request, signal } = read(item);
    await expect(request).resolves.toMatchObject({ table: preview });
    const target = expect.objectContaining({ sessionless: true });
    const run = runId ?? item.id;
    expect(listRunScopedTables).toHaveBeenNthCalledWith(1, run, { folder_path: path }, target, { signal });
    expect(listRunScopedTables).toHaveBeenNthCalledWith(2, run, { folder_path: folder }, target, { signal });
    expect(fetchRunScopedTableRows).toHaveBeenCalledExactlyOnceWith(
      run, "default", { folder_path: folder, columns: "time,mx,my,mz,E_total", target_points: 384 }, target, { signal },
    );
  });

  it("keeps an empty preview when an optional artifacts directory is missing and propagates other failures", async () => {
    const missing = new ControlRoomApiError("Missing path", 400, null, "path_not_found");
    const denied = new ControlRoomApiError("Denied", 403, null, "path_unreadable");
    const empty = { revision: 0, tables: [] };
    vi.mocked(listRunScopedTables)
      .mockResolvedValueOnce(empty).mockRejectedValueOnce(missing)
      .mockResolvedValueOnce(empty).mockRejectedValueOnce(denied)
      .mockRejectedValueOnce(missing);
    await expect(read().request).resolves.toMatchObject({ table: null });
    await expect(read().request).rejects.toBe(denied);
    await expect(read().request).rejects.toBe(missing);
    expect(listRunScopedTables).toHaveBeenCalledTimes(5);
    expect(fetchRunScopedTableRows).not.toHaveBeenCalled();
  });

  it("does not nest artifacts a second time when the index points at a stage", async () => {
    vi.mocked(listRunScopedTables).mockResolvedValueOnce({ revision: 1, tables: [{ ...entry, columns: [column] }] });
    await expect(read({ ...result, path: "/data/run/artifacts/" }).request).resolves.toMatchObject({ table: null });
    expect(listRunScopedTables).toHaveBeenCalledTimes(1);
    expect(fetchRunScopedTableRows).not.toHaveBeenCalled();
  });
});
