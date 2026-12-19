"use client";

import { useEffect, useRef, useState } from "react";

import type { ModuleProps } from "@/kernel/types";
import { Button } from "@/shared/ui/Button";

import { suggestMagnetizationAngle, type AngleScanInput } from "../model/localMagnetizationAngle";
import type { Viewport3DMeshPart } from "../viewport3dDomainAdapter";
import type { Viewport3DFieldRenderModel, Viewport3DTopologyRenderModel } from "../viewport3dRenderModel";

type Bus = ModuleProps["kernel"]["bus"];

function ScanButton({ input, bus, objectId }: { input: AngleScanInput; bus: Bus; objectId: string }) {
  const operation = useRef<AbortController | null>(null);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");
  useEffect(() => () => operation.current?.abort(), []);
  async function run() {
    if (operation.current) {
      operation.current.abort();
      operation.current = null;
      setBusy(false);
      setMessage("Scan cancelled.");
      return;
    }
    const controller = new AbortController();
    operation.current = controller;
    setBusy(true);
    setMessage("Checking the selected part’s tetrahedra…");
    try {
      const edit = await suggestMagnetizationAngle(input, controller.signal);
      if (controller.signal.aborted) return;
      bus.emit("mesh:local-rule-edit", { ...edit, objectId });
      setMessage("Review the static point in Local size rules before Apply.");
    } catch (error) {
      if (!controller.signal.aborted) setMessage(error instanceof Error ? error.message : "Could not inspect the current field.");
    } finally {
      if (operation.current === controller && !controller.signal.aborted) {
        operation.current = null;
        setBusy(false);
      }
    }
  }
  return <>
    <Button size="sm" type="button" onClick={run}>{busy ? "Cancel angle scan" : "Refine largest m angle"}</Button>
    <span role="status">{message}</span>
  </>;
}

export function LocalGradientSuggestion({ objectId, bus, topology, fields, current }: {
  objectId: string;
  bus: Bus;
  topology: Viewport3DTopologyRenderModel<Viewport3DMeshPart> | null;
  fields: Viewport3DFieldRenderModel | null;
  current: boolean;
}) {
  const [chosen, setChosen] = useState("");
  const parts = topology?.magneticParts.filter((p) => p.part.object_id === objectId) ?? [];
  const part = parts.find((p) => p.part.id === chosen)?.part ?? parts[0]?.part;
  const buffer = part ? fields?.targetPasses.get(part.id)?.fieldBuffer : null;
  const field = buffer?.decodedFieldVector;
  const revision = buffer?.fieldRevision ?? field?.fieldGenerationId ?? field?.sourceRevision;
  const eligible = current && part && topology?.sectionCells && topology.meshGenerationId && topology.meshTopologyHash &&
    field && revision && field.quantityId === "m" && buffer?.capability === "full-vector-complete" &&
    !buffer.sampled && !fields?.analysisOverlayActive;
  return (
    <div className="mt-1 flex flex-wrap items-center gap-1">
      {parts.length > 1 && <label>Magnetic part <select value={part?.id ?? ""} onChange={(e) => setChosen(e.target.value)}>
        {parts.map(({ part: item }) => <option key={item.id} value={item.id}>{item.id}</option>)}
      </select></label>}
      {eligible && part && topology?.sectionCells && field && revision ? (
        <ScanButton
          key={JSON.stringify([objectId, part.id, buffer?.bufferId, topology.meshGenerationId, revision])}
          bus={bus}
          objectId={objectId}
          input={{
            field, fieldRevision: revision, partId: part.id,
            generationId: topology.meshGenerationId!, topologyHash: topology.meshTopologyHash!,
            elementStart: part.element_start, elementCount: part.element_count,
            cells: topology.sectionCells, positions: topology.positions,
          }}
        />
      ) : <span className="text-fm-muted">
        Angle refinement needs a current Tet4 mesh and full magnetization vectors for the selected part.
      </span>}
    </div>
  );
}
