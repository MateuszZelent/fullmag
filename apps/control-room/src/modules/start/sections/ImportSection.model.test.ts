import { describe, expect, it } from "vitest";

import { inspectArchive, inspectSurface } from "./ImportSection.model";

describe("Import metadata previews", () => {
  it.each(["project", "workspace"] as const)("routes a session with a %s manifest", async (kind) => {
    const names = ["manifest/session.json", `manifest/${kind}.json`, "runs/r1/run_manifest.json"];
    const entries = names.map((name) => {
      const buffer = new ArrayBuffer(46 + name.length);
      const header = new DataView(buffer);
      header.setUint32(0, 0x02014b50, true);
      header.setUint16(28, name.length, true);
      new Uint8Array(buffer, 46).set(new TextEncoder().encode(name));
      return buffer;
    });
    const tail = new ArrayBuffer(22);
    const offset = new DataView(tail);
    offset.setUint32(0, 0x06054b50, true);
    offset.setUint16(10, entries.length, true);
    offset.setUint32(12, entries.reduce((sum, entry) => sum + entry.byteLength, 0), true);
    expect(await inspectArchive(new File([...entries, tail], "archive.fms"))).toEqual({ manifest: kind === "project" ? "project" : "session", runs: 1 });
    offset.setUint32(12, 150_000_000, true);
    expect(await inspectArchive(new File([...entries, tail], "oversized.fms"))).toBeNull();
    expect(await inspectArchive(new File(["broken"], "bad.fms"))).toBeNull();
  });

  it("reads binary triangle counts and computes unitless ASCII bounds without interpreting the scale", async () => {
    const binary = new ArrayBuffer(184);
    new DataView(binary).setUint32(80, 2, true);
    expect(await inspectSurface(new File([binary], "a.stl"))).toEqual({ triangles: 2 });
    const ascii = "solid s\nfacet normal 0 0 1\nouter loop\nvertex -10 0 0\nvertex 10 5 0\nvertex 0 5 0\nendloop\nendfacet\nendsolid s\n";
    expect(await inspectSurface(new File([ascii], "b.stl"))).toEqual({ triangles: 1, extents: [20, 5, 0] });
  });
});
