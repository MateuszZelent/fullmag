import { describe, expect, it } from "vitest";
import { ControlRoomApi } from "./ControlRoomApi";

const id = "0123456789abcdef0123456789abcdef";
const jobs = "/v2/analysis/postprocessing/fdm-bloch/jobs";
const headers = { "x-api-contract-version": "1.0.0" };
const input = { path: "/user-data/sample.zarr", route: "GXMYG" as const, count: 4, intervals: 2 };

function fieldBuffer() {
  const bytes = new ArrayBuffer(48 + 6 * 8);
  const view = new DataView(bytes);
  new Uint8Array(bytes).set(new TextEncoder().encode("FMVP"));
  view.setUint8(4, 2);
  view.setUint8(5, 1);
  view.setUint8(6, 6);
  view.setUint32(12, 6, true);
  for (const offset of [16, 20, 24]) view.setUint32(offset, 1, true);
  new Uint8Array(bytes, 28, 16).set(new TextEncoder().encode("k02m03"));
  new Float64Array(bytes, 48).set([0, 0, 0.9, 0.1, 0, -0.02]);
  return bytes;
}

describe("FDM Bloch analysis resources", () => {
  it("uses the sessionless job and binary field endpoints with no active run", async () => {
    const calls: string[] = [];
    const api = new ControlRoomApi({
      baseUrl: "http://localhost:3000",
      fetchImpl: async (target, init) => {
        const request = new Request(target, init);
        const path = new URL(request.url).pathname;
        calls.push(`${request.method} ${path}`);
        if (path.includes("/modes/")) {
          return new Response(fieldBuffer(), { headers: { ...headers, "content-type": "application/octet-stream" } });
        }
        if (path === jobs) expect(await request.json()).toEqual(input);
        return Response.json({
          job_id: id, message: "Bloch", state: path.endsWith("/cancel") ? "cancelled" : "running",
        }, { headers, status: path === jobs ? 202 : 200 });
      },
    }).analysis.postprocessing.fdmBloch;

    expect((await api.submit(input)).state).toBe("running");
    expect((await api.get(id)).job_id).toBe(id);
    expect((await api.cancel(id)).state).toBe("cancelled");
    const result = await api.mode(id, 2, 3);
    expect(result).toMatchObject({
      status: "ready", data: { quantityId: "k02m03", nComp: 6, grid: [1, 1, 1], formatVersion: 2 },
    });
    expect(calls).toEqual([
      `POST ${jobs}`, `GET ${jobs}/${id}`, `POST ${jobs}/${id}/cancel`, `GET ${jobs}/${id}/modes/2/3`,
    ]);
  });

  it("rejects a truncated field instead of returning partial mode data", async () => {
    const api = new ControlRoomApi({
      baseUrl: "http://localhost:3000",
      fetchImpl: async () => new Response(fieldBuffer().slice(0, -8), { headers }),
    });
    await expect(api.analysis.postprocessing.fdmBloch.mode(id, 2, 3)).rejects.toThrow(/FMVP/);
  });
});
