"use client";

import { useRef } from "react";
import { useServerInsertedHTML } from "next/navigation";

import { THEME_BOOTSTRAP_SCRIPT } from "./themePreference";

/**
 * Emits the blocking pre-paint theme initialization script exclusively during SSR
 * via Next.js `useServerInsertedHTML`. Returning `null` from render keeps the
 * `<script>` tag out of React 19's client component tree so client-side
 * re-renders, Fast Refresh, and error recovery never trigger React 19's
 * "Encountered a script tag while rendering React component" error.
 */
export function ThemePrepaintScript() {
  const insertedRef = useRef(false);

  useServerInsertedHTML(() => {
    if (insertedRef.current) {
      return null;
    }
    insertedRef.current = true;
    return (
      <script
        id="fm-theme-prepaint"
        suppressHydrationWarning
        dangerouslySetInnerHTML={{ __html: THEME_BOOTSTRAP_SCRIPT }}
      />
    );
  });

  return null;
}
