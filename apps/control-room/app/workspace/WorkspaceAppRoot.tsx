"use client";

import { KernelProvider } from "@/kernel/KernelProvider";
import { WorkspaceShell } from "@/kernel/layout/WorkspaceShell";

export default function WorkspaceAppRoot() {
  return (
    <KernelProvider>
      <WorkspaceShell />
    </KernelProvider>
  );
}
