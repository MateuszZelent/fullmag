import {
  EMBED_FALLBACK_CSS,
  EMBED_FALLBACK_STYLE_ID,
} from "@/design/styles/docsEmbedFallback";
import { homeView } from "@/kernel/layout/homeView";

import { resolveFramedDocPath, type DocsTheme } from "../model/docs";

export function docPathFromSrc(srcUrl: string): string {
  const [pathname = "/docs/index.html", rawQuery = ""] = srcUrl.split("?");
  return resolveFramedDocPath(pathname, rawQuery ? `?${rawQuery}` : "");
}

export function extractSearchQueryFromDocPath(docPath: string): string | null {
  const [page = "", rawQuery = ""] = docPath.split("?");
  if (page !== "search.html" || !rawQuery) {
    return null;
  }
  const params = new URLSearchParams(rawQuery);
  return params.get("q");
}

export function formatDocBreadcrumb(docPath: string): string | null {
  const [rawPage = "index.html"] = docPath.split("?");
  const cleaned = rawPage.replace(/^\/+/, "") || "index.html";
  if (cleaned === "index.html") {
    return null;
  }
  if (cleaned === "search.html") {
    const searchQuery = extractSearchQueryFromDocPath(docPath);
    return searchQuery ? `Search: ${searchQuery}` : "Search results";
  }
  return cleaned.replace(/\/index\.html$/i, "").replace(/\.html$/i, "").replaceAll("/", " / ");
}

export function readUrlDocPage(): string | null {
  const fromStore = homeView.getDocPage();
  if (typeof fromStore === "string" && fromStore.trim()) {
    return fromStore.trim();
  }
  if (typeof window === "undefined") {
    return null;
  }
  const param = new URLSearchParams(window.location.search).get("page")?.trim();
  return param ? param : null;
}

export function syncHomeViewDocPage(docPath: string): void {
  const normalized = docPath.trim();
  homeView.setDocPage(!normalized || normalized === "index.html" ? null : normalized);
}

export function clearSphinxSearchHighlight(frame: HTMLIFrameElement | null): void {
  try {
    window.localStorage.removeItem("sphinx_highlight_terms");
  } catch {
    // Ignore restricted storage environments.
  }
  try {
    const win = frame?.contentWindow as
      | (Window & { SphinxHighlight?: { hideSearchWords?: () => void } })
      | null
      | undefined;
    win?.SphinxHighlight?.hideSearchWords?.();
  } catch {
    // Ignore cross-origin or uninitialized frame errors.
  }
}

export function syncSameOriginDocsDocument(
  frame: HTMLIFrameElement | null,
  theme: DocsTheme,
  readingSize: 0 | 1 | 2,
): string | null {
  if (!frame) return null;
  try {
    const doc = frame.contentDocument;
    const win = frame.contentWindow;
    if (!doc || !win || !doc.documentElement) return null;

    const root = doc.documentElement;
    root.dataset.fullmagEmbedded = "";
    root.dataset.theme = theme;
    root.style.colorScheme = theme;
    root.style.fontSize = ["", "112.5%", "125%"][readingSize];

    const pygmentsDark = doc.getElementById("pygments_dark_css") as HTMLLinkElement | null;
    if (pygmentsDark) {
      pygmentsDark.removeAttribute("media");
      pygmentsDark.disabled = theme !== "dark";
    }

    if (doc.head && !doc.getElementById(EMBED_FALLBACK_STYLE_ID)) {
      const style = doc.createElement("style");
      style.id = EMBED_FALLBACK_STYLE_ID;
      style.textContent = EMBED_FALLBACK_CSS;
      doc.head.appendChild(style);
    }

    doc.querySelectorAll<HTMLAnchorElement>("a[href]").forEach((anchor) => {
      const rawHref = anchor.getAttribute("href");
      if (
        !rawHref ||
        rawHref.startsWith("#") ||
        rawHref.startsWith("mailto:") ||
        rawHref.startsWith("tel:") ||
        rawHref.startsWith("javascript:")
      ) {
        return;
      }
      try {
        const resolvedUrl = new URL(rawHref, win.location.href);
        if (
          (resolvedUrl.protocol === "http:" || resolvedUrl.protocol === "https:") &&
          resolvedUrl.origin !== win.location.origin
        ) {
          anchor.setAttribute("target", "_blank");
          anchor.setAttribute("rel", "noopener noreferrer");
        }
      } catch {
        // Ignore malformed relative hrefs.
      }
    });

    if (win.location.pathname && win.location.pathname !== "about:blank") {
      return resolveFramedDocPath(win.location.pathname, win.location.search);
    }
  } catch {
    // Ignore cross-origin or uninitialized frame errors.
  }
  return null;
}
