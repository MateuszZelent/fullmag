"use client";

import { useEffect, useState } from "react";

import type { MicroLabQueueReply } from "@/kernel/api/apiTypes";
import { useKernel } from "@/kernel/KernelContext";

type Catalog = Extract<MicroLabQueueReply, { operation: "catalog" }>;
interface Selection {
  handle: string;
  generation: number;
  projects: Catalog["projects"];
  partitions: NonNullable<Catalog["partitions"]>;
  error?: string;
}

export function useEngineProjects(handle: string | null) {
  const { api } = useKernel();
  const [generation, setGeneration] = useState(0);
  const [selection, setSelection] = useState<Selection | null>(null);
  useEffect(() => {
    if (!handle) return;
    const controller = new AbortController();
    const { signal } = controller;
    void api.microLab.queue(handle, { operation: "catalog" }, signal).then(reply => {
      if (signal.aborted) return;
      if (reply.operation !== "catalog" || !Array.isArray(reply.projects)) {
        throw new Error("MicroLab did not return a project list.");
      }
      if (reply.temporary_engine_protocol !== 1) {
        throw new Error("MicroLab needs an update to run temporary Compute Engine jobs. You can still use Local.");
      }
      if (!reply.enabled || !reply.partitions?.length) {
        throw new Error("No PCSS partition is currently available for Fullmag.");
      }
      const verified = new Set(reply.temporary_engine_partitions);
      const partitions = reply.partitions.filter(p => verified.has(p));
      if (!partitions.length) {
        throw new Error("No PCSS image has passed Compute Engine verification yet. You can still use Local.");
      }
      setSelection({ handle, generation, projects: reply.projects, partitions });
    }).catch(error => {
      if (signal.aborted) return;
      setSelection({ handle, generation, projects: [], partitions: [],
        error: error instanceof Error ? error.message : "Could not load MicroLab projects." });
    });
    return () => controller.abort();
  }, [api.microLab, handle, generation]);
  const current = selection?.handle === handle && selection.generation === generation ? selection : null;
  return {
    loading: !!handle && !current,
    projects: current?.projects ?? [],
    partitions: current?.partitions ?? [],
    error: current?.error,
    retry: () => setGeneration(n => n + 1),
  };
}
