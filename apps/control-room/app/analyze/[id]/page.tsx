import type { Metadata } from "next";

import WorkspacePage from "../../workspace/page";

export const metadata: Metadata = {
  title: "Analyze Studio | Fullmag Control Room",
  description: "Independent Analyze Studio postprocessing session.",
};

/**
 * Serves `/analyze/<id>` directly in Next.js dev & production so reloading an
 * open Analyze Studio tab address resolves back to that tab without a 404.
 */
export default function AnalyzeSessionTabPage() {
  return <WorkspacePage />;
}
