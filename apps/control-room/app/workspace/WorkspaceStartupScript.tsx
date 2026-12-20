"use client";

import { useServerInsertedHTML } from "next/navigation";
import { useRef } from "react";

// The app chunk may take several seconds to download. Begin as soon as the
// server-rendered canvas exists, independently of Next's hydration schedule.
// Keep the prepaint module on the same player protocol as the bundled client.
const BOOTSTRAP = `import("/brand/session-assembly.mjs?player=2")
  .then(({ startBeforeHydration }) => startBeforeHydration("fullmag.home.appearance.v1"))
  .catch(() => { /* The bundled player takes over during hydration. */ });`;

export function WorkspaceStartupScript() {
  const inserted = useRef(false);
  useServerInsertedHTML(() => {
    if (inserted.current) return null;
    inserted.current = true;
    return <script id="fm-startup-prepaint" dangerouslySetInnerHTML={{ __html: BOOTSTRAP }} />;
  });
  return null;
}
