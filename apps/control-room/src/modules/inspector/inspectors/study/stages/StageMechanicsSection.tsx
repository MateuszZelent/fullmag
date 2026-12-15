"use client";

import { Waves } from "lucide-react";

import type { JsonObject } from "@/kernel/api/apiTypes";

import {
  MECHANICAL_MODE_LABELS, mechanicsMode, spectralFieldsFor, type MechanicalStage,
} from "../../../panels/stageMechanics";
import type { InspectorSectionSpec } from "../../../template";
import { StageMechanicsEditor } from "./StageMechanicsEditor";

type Fields = { preservedMechanics?: JsonObject };

function mechanicsSummary(values: JsonObject, kind: MechanicalStage): string {
  const spectral = kind === "eigenmodes" || kind === "frequency_response";
  if (spectral) return values[spectralFieldsFor(values, kind).enabled] === true ? "Coupled" : "Off";
  return MECHANICAL_MODE_LABELS[mechanicsMode(values)] ?? "Imported";
}

export function stageMechanicsSection<T extends Fields>(
  kind: MechanicalStage,
  backend?: string,
): InspectorSectionSpec<T> {
  return {
    id: "mechanics", title: "Mechanics", icon: Waves, modeTabId: "setup", defaultOpen: false,
    summary: ({ preservedMechanics: values = {} }) => mechanicsSummary(values, kind),
    rows: [{
      type: "custom", wide: true, label: "Mechanics",
      render: (ctx) => <StageMechanicsEditor kind={kind} backend={backend}
        values={ctx.draft.preservedMechanics ?? {}}
        onChange={(next) => ctx.setField("preservedMechanics", next)} />,
    }],
  };
}
