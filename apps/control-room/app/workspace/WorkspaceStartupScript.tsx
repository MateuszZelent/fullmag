"use client";

import { useServerInsertedHTML } from "next/navigation";
import { useRef } from "react";
import { INSTANCE_TAB_FRAME_NAME } from "@/kernel/layout/instanceTabs";

// Minimal critical CSS so the splash cover renders fullscreen on the very first
// HTML chunk before the full application stylesheet finishes downloading.
const CRITICAL_SPLASH_CSS = `dialog.fm-assembly{position:fixed;inset:0;z-index:220;box-sizing:border-box;width:100%;height:100dvh;max-width:none;max-height:none;margin:0;border:none;display:grid;grid-template-rows:minmax(10rem,min(52dvh,36rem)) auto auto auto;align-content:safe center;justify-items:center;padding:clamp(12px,2.6vh,32px) 16px;gap:clamp(12px,2.5vh,28px);color:var(--fm-text-primary,#cdd6f4);background:var(--fm-bg-app,#0d0d16)}html[data-theme="light"] dialog.fm-assembly{color:var(--fm-text-primary,#4c4f69);background:var(--fm-bg-app,#e9ecf3)}.fm-assembly__stage{width:min(100%,62rem);min-height:0;position:relative}.fm-assembly__stage canvas,.fm-assembly__guide{position:absolute;inset:0;width:100%;height:100%}.fm-assembly__stage canvas[data-drawn]+.fm-assembly__guide{opacity:0}.fm-assembly__stage canvas:not([data-reduced-motion])~.fm-assembly__controls [data-assembly-action="play-anyway"]{display:none}html[data-fullmag-instance-tab] dialog.fm-assembly,html[data-fullmag-desktop-splash] dialog.fm-assembly{display:none}.fm-desktop-startup-status{display:none}html[data-fullmag-desktop-splash] .fm-desktop-startup-status{position:fixed;inset:0;display:grid;place-items:center;margin:0;padding:16px;box-sizing:border-box;color:var(--fm-text-primary,#cdd6f4);background:var(--fm-bg-app,#0d0d16);font:500 14px/1.5 system-ui,sans-serif}html[data-theme="light"][data-fullmag-desktop-splash] .fm-desktop-startup-status{color:var(--fm-text-primary,#4c4f69);background:var(--fm-bg-app,#e9ecf3)}`;

// The app chunk is deferred until the first splash frame is presented. Begin as
// soon as the server-rendered canvas exists, independently of Next's hydration.
const BOOTSTRAP = `if (window.name === ${JSON.stringify(INSTANCE_TAB_FRAME_NAME)}) {
  document.documentElement.dataset.fullmagInstanceTab = "";
} else if (window.__FULLMAG_DESKTOP_SPLASH__ === true) {
  document.documentElement.dataset.fullmagDesktopSplash = "";
} else {
  import("/brand/session-assembly.mjs?player=5")
    .then(({ startBeforeHydration }) => startBeforeHydration("fullmag.home.appearance.v1"))
    .catch(() => { /* The bundled player takes over during hydration. */ });
}`;

export function WorkspaceStartupScript() {
  const inserted = useRef(false);
  useServerInsertedHTML(() => {
    if (inserted.current) return null;
    inserted.current = true;
    return (
      <>
        <style
          id="fm-startup-critical-css"
          suppressHydrationWarning
          dangerouslySetInnerHTML={{ __html: CRITICAL_SPLASH_CSS }}
        />
        <link
          rel="modulepreload"
          href="/brand/session-assembly.mjs?player=5"
        />
        <link rel="modulepreload" href="/brand/hybrid-assembly-renderer.mjs" />
        <script
          id="fm-startup-prepaint"
          suppressHydrationWarning
          dangerouslySetInnerHTML={{ __html: BOOTSTRAP }}
        />
      </>
    );
  });
  return null;
}
