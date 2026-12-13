import { describe, expect, it } from "vitest";

import { buildMeshPolicyNode, meshRootStatus } from "./meshExplorerNodes";
import { buildObjectExplorerNode } from "./objectExplorerNodes";

describe("meshExplorerNodes & objectExplorerNodes staleness (B1-7c, B4-1)", () => {
  it("marks Realized Size Fields ready (not stale) when count is 0 on a current mesh (B1-7c)", () => {
    const meshNode = buildMeshPolicyNode({
      meshName: "shared-domain-mesh",
      meshRevision: 4,
      sourceSceneRevision: 10,
      manifestSourceSceneRevision: 10,
      partCount: 2,
      realizedSizeFieldCount: 0,
    });
    const sizeFields = meshNode.children?.find((c) => c.id === "model:mesh:size-fields");
    expect(meshNode.status).toBe("mesh-ready");
    expect(sizeFields?.status).toBe("ready");
  });

  it("propagates shared-domain staleness to model:mesh, Build History, and magnetic object Mesh nodes (B4-1)", () => {
    const staleMesh = {
      meshName: "shared-domain-mesh",
      meshRevision: 4,
      sourceSceneRevision: 12,
      manifestSourceSceneRevision: 10,
      partCount: 2,
      realizedSizeFieldCount: 1,
    };
    expect(meshRootStatus(staleMesh)).toBe("mesh-stale");
    const meshNode = buildMeshPolicyNode(staleMesh);
    expect(meshNode.status).toBe("mesh-stale");
    expect(meshNode.children?.find((c) => c.id === "model:mesh:shared-domain")?.status).toBe(
      "mesh-stale",
    );
    expect(meshNode.children?.find((c) => c.id === "model:mesh:builds")?.status).toBe(
      "mesh-stale",
    );

    const objNode = buildObjectExplorerNode(
      {
        id: "film",
        label: "Film",
        geometryKind: "Box",
        meshStatus: "mesh-ready",
      } as never,
      {},
      null,
      "stale",
    );
    expect(objNode.status).toBe("mesh-stale");
    const objMeshChild = objNode.children?.find((c) => c.id === "model:object:film:mesh");
    expect(objMeshChild?.status).toBe("mesh-stale");
    expect(objMeshChild?.badge).toBe("mesh build required");
  });
});
