import type { Metadata } from "next";

import { WorkspaceBootstrapGate } from "./WorkspaceBootstrapGate";
import { WorkspaceStartupScript } from "./WorkspaceStartupScript";

export const metadata: Metadata = {
  title: "Workspace | Fullmag Control Room",
  description: "Interactive Fullmag workspace for geometry, solver, and viewport workflows.",
};

export default function WorkspacePage() {
  return (
    <>
      <WorkspaceStartupScript />
      <WorkspaceBootstrapGate />
    </>
  );
}
