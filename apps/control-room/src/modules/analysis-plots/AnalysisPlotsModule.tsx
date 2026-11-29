"use client";

import type { ModuleProps } from "@/kernel/types";

import { AnalysisPlotsView } from "./AnalysisPlotsView";

export { AnalysisPlotsView } from "./AnalysisPlotsView";

export default function AnalysisPlotsModule({ kernel }: ModuleProps) {
  return <AnalysisPlotsView kernel={kernel} />;
}
