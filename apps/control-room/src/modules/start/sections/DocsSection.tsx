"use client";

import { BookOpen, ExternalLink, Search, X } from "lucide-react";
import {
  useCallback,
  useEffect,
  useEffectEvent,
  useRef,
  useState,
  useSyncExternalStore,
  type FormEvent,
  type KeyboardEvent,
} from "react";

import {
  EMBED_FALLBACK_CSS,
  EMBED_FALLBACK_STYLE_ID,
} from "@/design/styles/docsEmbedFallback";
import { useTheme } from "@/design/theme/ThemeProvider";
import { homeView } from "@/kernel/layout/homeView";
import { Button } from "@/shared/ui/Button";
import {
  InputGroup,
  InputGroupAddon,
  InputGroupButton,
  InputGroupInput,
} from "@/shared/ui/InputGroup";

import {
  ONLINE_DOCS_URL,
  docsPageUrl,
  docsSearchUrl,
  onlineDocsUrl,
  parseDocsMessage,
  probeDocs,
  resolveFramedDocPath,
  themeMessage,
  type DocsAvailability,
  type DocsTheme,
} from "../model/docs";
import { startScreenStore } from "../model/startScreenState";

type HomeViewWithDocPage = typeof homeView & {
  readonly getDocPage?: () => string | null;
  readonly setDocPage?: (docPage: string | null) => void;
};

let lastFocusedDocsRequestSeq = 0;

export function resetDocsFocusTrackingForTests(): void {
  lastFocusedDocsRequestSeq = 0;
}

function docPathFromSrc(srcUrl: string): string {
  const [pathname = "/docs/index.html", rawQuery = ""] = srcUrl.split("?");
  return resolveFramedDocPath(pathname, rawQuery ? `?${rawQuery}` : "");
}

function extractSearchQueryFromDocPath(docPath: string): string | null {
  const [page = "", rawQuery = ""] = docPath.split("?");
  if (page !== "search.html" || !rawQuery) {
    return null;
  }
  const params = new URLSearchParams(rawQuery);
  return params.get("q");
}

function formatDocBreadcrumb(docPath: string): string | null {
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

function readUrlDocPage(): string | null {
  const hv = homeView as HomeViewWithDocPage;
  const fromStore = hv.getDocPage?.();
  if (typeof fromStore === "string" && fromStore.trim()) {
    return fromStore.trim();
  }
  if (typeof window === "undefined") {
    return null;
  }
  const param = new URLSearchParams(window.location.search).get("page")?.trim();
  return param ? param : null;
}

function syncHomeViewDocPage(docPath: string): void {
  const hv = homeView as HomeViewWithDocPage;
  if (typeof hv.setDocPage !== "function") return;
  const normalized = docPath.trim();
  hv.setDocPage(!normalized || normalized === "index.html" ? null : normalized);
}

function clearSphinxSearchHighlight(frame: HTMLIFrameElement | null): void {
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

function syncSameOriginDocsDocument(
  frame: HTMLIFrameElement | null,
  theme: DocsTheme,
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

/**
 * The documentation inside the app. The query box drives Sphinx's own search
 * page in the frame, so results, stemming and highlighting are the docs' own and
 * work offline.
 */
export function DocsSection() {
  const [availability, setAvailability] = useState<DocsAvailability>("checking");
  const [frameLoaded, setFrameLoaded] = useState(false);
  const [query, setQuery] = useState("");
  // A page requested before this section mounted (Help → Reference or F1) is the
  // starting page; one requested while it is open replaces the current page.
  const { docsRequest } = useSyncExternalStore(
    startScreenStore.subscribe,
    startScreenStore.getSnapshot,
    startScreenStore.getServerSnapshot,
  );
  const initialSrc = docsPageUrl(docsRequest?.page);
  const [src, setSrc] = useState(() => initialSrc);
  const handledRequest = useRef(docsRequest?.seq ?? 0);
  const [frameKey, setFrameKey] = useState(0);
  const [pagePath, setPagePath] = useState(() => docPathFromSrc(initialSrc));
  const pagePathRef = useRef(pagePath);
  const inputRef = useRef<HTMLInputElement>(null);
  const frameRef = useRef<HTMLIFrameElement>(null);
  const { theme } = useTheme();

  const navigateToSrc = useCallback((nextSrc: string, syncUrl = true) => {
    const resolvedPath = docPathFromSrc(nextSrc);
    pagePathRef.current = resolvedPath;
    setFrameLoaded(false);
    setSrc(nextSrc);
    setPagePath(resolvedPath);
    setFrameKey((key) => key + 1);
    if (syncUrl) {
      syncHomeViewDocPage(resolvedPath);
    }
  }, []);

  const applyNavigatedPath = useCallback((nextPath: string) => {
    pagePathRef.current = nextPath;
    setPagePath(nextPath);
    syncHomeViewDocPage(nextPath);
    const searchQuery = extractSearchQueryFromDocPath(nextPath);
    if (searchQuery !== null) {
      setQuery(searchQuery);
    }
  }, []);

  // The framed site is same-origin; address it explicitly rather than with "*".
  const sendTheme = useCallback(() => {
    const resolvedPath = syncSameOriginDocsDocument(frameRef.current, theme);
    if (resolvedPath) {
      applyNavigatedPath(resolvedPath);
    }
    frameRef.current?.contentWindow?.postMessage(themeMessage(theme), window.location.origin);
  }, [applyNavigatedPath, theme]);

  const handleDocsMessage = useEffectEvent((event: MessageEvent) => {
    // Accept messages only from the same-origin documentation frame we own.
    if (event.origin !== window.location.origin || event.source !== frameRef.current?.contentWindow) return;
    const message = parseDocsMessage(event.data);
    if (!message) return;
    if (message.type === "ready") sendTheme();
    else applyNavigatedPath(message.path);
  });
  useEffect(() => {
    const onMessage = (event: MessageEvent) => handleDocsMessage(event);
    window.addEventListener("message", onMessage);
    return () => window.removeEventListener("message", onMessage);
  }, []);

  // A theme change after the page is up reaches it without a reload.
  useEffect(() => {
    sendTheme();
  }, [sendTheme]);

  // Abort-safe availability probe so rapid tab switches never leak unhandled AbortError.
  useEffect(() => {
    const controller = new AbortController();
    let cancelled = false;
    void probeDocs(undefined, controller.signal).then((result) => {
      if (cancelled || controller.signal.aborted) return;
      setAvailability(result);
    });
    return () => {
      cancelled = true;
      controller.abort();
    };
  }, []);

  // Sync deep-linked ?page=<docPath> on mount and on browser Back/Forward via homeView.
  useEffect(() => {
    const applyExternalDocPage = () => {
      const requestedByUrl = readUrlDocPage();
      if (!requestedByUrl) return;
      const targetSrc = docsPageUrl(requestedByUrl);
      const targetPath = docPathFromSrc(targetSrc);
      if (targetPath !== pagePathRef.current) {
        clearSphinxSearchHighlight(frameRef.current);
        const searchQuery = extractSearchQueryFromDocPath(targetPath);
        setQuery(searchQuery ?? "");
        navigateToSrc(targetSrc, false);
      }
    };

    if (!docsRequest) {
      applyExternalDocPage();
    } else {
      syncHomeViewDocPage(docPathFromSrc(docsPageUrl(docsRequest.page)));
    }

    const unsubscribeHomeView = homeView.subscribe(applyExternalDocPage);
    return () => unsubscribeHomeView();
  }, [docsRequest, navigateToSrc]);

  useEffect(() => {
    if (!docsRequest || docsRequest.seq === handledRequest.current) return;
    handledRequest.current = docsRequest.seq;
    const nextSrc = docsPageUrl(docsRequest.page);
    clearSphinxSearchHighlight(frameRef.current);
    setQuery("");
    navigateToSrc(nextSrc, true);
  }, [docsRequest, navigateToSrc]);

  // Only focus search when explicitly triggered by F1 / docsRequest (never steal focus on Rail navigation).
  useEffect(() => {
    if (availability !== "available" || !docsRequest) return;
    if (docsRequest.seq <= lastFocusedDocsRequestSeq) return;
    const explicitFocusFlag = (docsRequest as { readonly focusSearch?: boolean }).focusSearch;
    if (explicitFocusFlag === false) {
      lastFocusedDocsRequestSeq = docsRequest.seq;
      return;
    }
    // Only auto-focus when opening the root index via F1 / Search Docs (not a specific chapter link from Learn/About),
    // unless focusSearch: true was explicitly requested.
    const shouldFocus =
      explicitFocusFlag === true ||
      !docsRequest.page ||
      docsRequest.page === "index.html";
    lastFocusedDocsRequestSeq = docsRequest.seq;
    if (!shouldFocus) return;
    const active = typeof document === "undefined" ? null : document.activeElement;
    if (active?.closest(".fm-start__rail")) return;
    inputRef.current?.focus();
  }, [availability, docsRequest]);

  const goToContents = useCallback(() => {
    clearSphinxSearchHighlight(frameRef.current);
    setQuery("");
    navigateToSrc(docsPageUrl(), true);
  }, [navigateToSrc]);

  const clearQuery = useCallback(() => {
    clearSphinxSearchHighlight(frameRef.current);
    setQuery("");
    if (pagePathRef.current.startsWith("search.html")) {
      navigateToSrc(docsPageUrl(), true);
    }
    inputRef.current?.focus();
  }, [navigateToSrc]);

  const runSearch = useCallback(
    (rawQuery: string) => {
      const trimmed = rawQuery.trim();
      if (!trimmed) {
        clearSphinxSearchHighlight(frameRef.current);
        navigateToSrc(docsPageUrl(), true);
        return;
      }
      navigateToSrc(docsSearchUrl(trimmed), true);
    },
    [navigateToSrc],
  );

  const submit = (event: FormEvent) => {
    event.preventDefault();
    runSearch(query);
  };

  const handleSearchKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    if (event.key === "Enter" && (event.nativeEvent.isComposing || event.keyCode === 229)) {
      event.preventDefault();
      return;
    }
    if (event.key === "Escape" && query.length > 0) {
      event.preventDefault();
      clearQuery();
    }
  };

  const controlsDisabled = availability !== "available";
  const breadcrumbLabel = formatDocBreadcrumb(pagePath);

  return (
    <div className="fm-start-docs">
      <div className="fm-start-docs__bar">
        <search className="fm-start-docs__search-wrap">
          <form className="fm-start-docs__search-form" onSubmit={submit}>
            <InputGroup className="fm-start-docs__input-group">
              <InputGroupAddon align="inline-start">
                <Search aria-hidden="true" size={14} />
              </InputGroupAddon>
              <InputGroupInput
                aria-label="Search the documentation"
                disabled={controlsDisabled}
                onChange={(event) => {
                  const nextValue = event.target.value;
                  setQuery(nextValue);
                  if (nextValue === "" && query !== "") {
                    clearSphinxSearchHighlight(frameRef.current);
                    if (pagePathRef.current.startsWith("search.html")) {
                      navigateToSrc(docsPageUrl(), true);
                    }
                  }
                }}
                onKeyDown={handleSearchKeyDown}
                placeholder="Search the documentation"
                ref={inputRef}
                type="search"
                value={query}
              />
              {query.length > 0 ? (
                <InputGroupAddon align="inline-end">
                  <InputGroupButton
                    aria-label="Clear documentation search"
                    disabled={controlsDisabled}
                    onClick={clearQuery}
                  >
                    <X aria-hidden="true" size={13} />
                  </InputGroupButton>
                </InputGroupAddon>
              ) : null}
            </InputGroup>
            <Button
              disabled={controlsDisabled}
              onClick={() => {
                const trimmed = query.trim();
                if (!trimmed) {
                  inputRef.current?.focus();
                  return;
                }
                runSearch(trimmed);
              }}
              size="sm"
              type="button"
              variant="secondary"
            >
              Search
            </Button>
          </form>
        </search>

        <div className="fm-start-docs__actions">
          {breadcrumbLabel ? (
            <span
              aria-label={`Current documentation page: ${breadcrumbLabel}`}
              className="fm-start-docs__crumb"
            >
              <BookOpen aria-hidden="true" size={12} />
              <span className="fm-start-docs__crumb-text">{breadcrumbLabel}</span>
            </span>
          ) : null}
          <Button
            disabled={controlsDisabled}
            onClick={goToContents}
            size="sm"
            type="button"
            variant="secondary"
          >
            Contents
          </Button>
          <a
            className="fm-start-link fm-start-docs__online"
            href={pagePath ? onlineDocsUrl(pagePath) : ONLINE_DOCS_URL}
            rel="noopener noreferrer"
            target="_blank"
          >
            Open online <ExternalLink aria-hidden="true" size={12} />
          </a>
        </div>
      </div>

      {availability === "missing" ? (
        <div className="fm-start-notice fm-start-notice--warning" role="status">
          The documentation is not bundled with this build. It is available online at{" "}
          <a className="fm-start-link" href={ONLINE_DOCS_URL} rel="noopener noreferrer" target="_blank">
            {ONLINE_DOCS_URL}
          </a>
          . To bundle it for offline use, build the Sphinx site and run{" "}
          <code>pnpm --dir apps/control-room docs:bundle</code>.
        </div>
      ) : (
        <div
          className="fm-start-docs__stage"
          data-loading={availability === "checking" || !frameLoaded ? "true" : "false"}
        >
          {availability === "checking" || !frameLoaded ? (
            <div className="fm-start-docs__skeleton" role="status">
              <span className="fm-start-docs__skeleton-bar fm-start-docs__skeleton-bar--title" />
              <span className="fm-start-docs__skeleton-bar" />
              <span className="fm-start-docs__skeleton-bar fm-start-docs__skeleton-bar--short" />
              <span className="fm-start-visually-hidden">Opening the documentation…</span>
            </div>
          ) : null}
          {availability === "available" ? (
            <iframe
              className="fm-start-docs__frame"
              key={frameKey}
              onLoad={() => {
                setFrameLoaded(true);
                sendTheme();
              }}
              ref={frameRef}
              referrerPolicy="no-referrer"
              src={src}
              title="Fullmag documentation"
            />
          ) : null}
        </div>
      )}
    </div>
  );
}
