"use client";

import { BookMarked, BookOpen, Bookmark, ExternalLink, Search, Type, X } from "lucide-react";
import {
  Fragment, useCallback, useEffect, useEffectEvent, useRef, useState, useSyncExternalStore, type FormEvent, type KeyboardEvent,
} from "react";

import { useTheme } from "@/design/theme/ThemeProvider";
import { homeView } from "@/kernel/layout/homeView";
import { Button } from "@/shared/ui/Button";
import { InputGroup, InputGroupAddon, InputGroupButton, InputGroupInput } from "@/shared/ui/InputGroup";
import { TooltipProvider } from "@/shared/ui/Tooltip";
import { toast } from "@/shared/ui/toastStore";

import {
  docsPageUrl, docsSearchUrl, onlineDocsUrl, parseDocsMessage, probeDocs, themeMessage, type DocsAvailability,
} from "../model/docs";
import { startScreenStore } from "../model/startScreenState";
import {
  clearSphinxSearchHighlight, docPathFromSrc, extractSearchQueryFromDocPath, formatDocBreadcrumb,
  readUrlDocPage, syncHomeViewDocPage, syncSameOriginDocsDocument,
} from "./DocsSection.frame";
import { GUIDES, guideForRoute, guideRoute, matchingGuides, type Guide } from "./DocsSection.model";
import { GuideReader, PublishedDocs } from "./DocsSection.reader";
import { libraryPreferences, useLibraryPreferences } from "./libraryPreferences";
import { LibraryHeader, LibraryIconButton } from "./LibraryStudy";

let lastFocusedDocsRequestSeq = 0;

export function resetDocsFocusTrackingForTests(): void {
  lastFocusedDocsRequestSeq = 0;
}

/** Built-in quick guides stay readable with or without the complete Sphinx bundle. */
export function DocsSection() {
  const [availability, setAvailability] = useState<DocsAvailability>("checking");
  const [frameLoaded, setFrameLoaded] = useState(false);
  const [query, setQuery] = useState("");
  const [savedOnly, setSavedOnly] = useState(false);
  const { bookmarks, readingSize } = useLibraryPreferences();
  const guides = matchingGuides(query, bookmarks, savedOnly);
  const reader = useRef<HTMLDivElement>(null);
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
    // A link back to the full reference index should keep the Sphinx navigation open.
    if (nextPath === "index.html") nextPath = "index.html?full=1";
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
    const resolvedPath = syncSameOriginDocsDocument(frameRef.current, theme, readingSize);
    if (resolvedPath) {
      applyNavigatedPath(resolvedPath);
    }
    frameRef.current?.contentWindow?.postMessage(themeMessage(theme), window.location.origin);
  }, [applyNavigatedPath, readingSize, theme]);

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
    const applyExternalDocPage = (page: string | null) => {
      const requestedByUrl = page ?? "index.html";
      const targetSrc = docsPageUrl(requestedByUrl);
      const targetPath = docPathFromSrc(targetSrc);
      if (targetPath !== pagePathRef.current) {
        clearSphinxSearchHighlight(frameRef.current);
        const searchQuery = extractSearchQueryFromDocPath(targetPath);
        setQuery(searchQuery ?? "");
        navigateToSrc(targetSrc, false);
      }
    };

    // The request may predate a return via browser history. The kernel already
    // tracks the current page, including a deliberate return to the guide index.
    applyExternalDocPage(docsRequest ? homeView.getDocPage() : readUrlDocPage());

    const unsubscribeHomeView = homeView.subscribe(() => {
      if (homeView.getSection() === "docs") applyExternalDocPage(homeView.getDocPage());
    });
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
    if (!docsRequest) return;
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
  }, [docsRequest]);

  const guide = guideForRoute(pagePath) ??
    (availability === "missing" ? GUIDES.find((item) => item.page === pagePath) : undefined);
  const breadcrumb = !guide ? formatDocBreadcrumb(pagePath) : null;
  const fullReference = availability === "available";

  const openGuide = (item: Guide) => {
    clearSphinxSearchHighlight(frameRef.current);
    navigateToSrc(docsPageUrl(guideRoute(item)));
    reader.current?.focus({ preventScroll: true });
    reader.current?.scrollIntoView?.({ block: "start" });
  };

  function showReference(path: string) {
    clearSphinxSearchHighlight(frameRef.current);
    setQuery("");
    navigateToSrc(docsPageUrl(path));
  }

  function clearQuery() {
    clearSphinxSearchHighlight(frameRef.current);
    setQuery("");
    if (pagePathRef.current.startsWith("search.html")) navigateToSrc(docsPageUrl());
    inputRef.current?.focus();
  }

  function submit(event: FormEvent) {
    event.preventDefault();
    if (!query.trim()) inputRef.current?.focus();
    else if (fullReference) navigateToSrc(docsSearchUrl(query));
    else if (guides.length) openGuide(guides[0]);
  }

  function handleSearchKeyDown(event: KeyboardEvent<HTMLInputElement>) {
    if (event.nativeEvent.isComposing || event.keyCode === 229) {
      if (event.key === "Enter") event.preventDefault();
      return;
    }
    if (event.key === "Escape" && query) {
      event.preventDefault();
      clearQuery();
    }
  }

  return (
    <TooltipProvider delayDuration={250}>
      <div className="fm-library">
        <LibraryHeader title="Documentation">
          <Button
            onClick={() => {
              const next = readingSize === 2 ? 0 : readingSize === 1 ? 2 : 1;
              libraryPreferences.update({ readingSize: next });
              toast.info(["Standard text", "Large text", "Extra large text"][next]);
            }}
            title={["Standard text", "Large text", "Extra large text"][readingSize]}
            type="button"
            variant="ghost"
          >
            <Type aria-hidden="true" data-icon="inline-start" size={16} />Text size
          </Button>
          <PublishedDocs page={guide?.page ?? pagePath} />
        </LibraryHeader>
        <div className="fm-library-docs">
          <nav className="fm-library-panel fm-library-topics" aria-label="Documentation contents">
            <search>
              <form onSubmit={submit}>
                <div className="fm-library-row">
                  <InputGroup className="fm-start-docs__input-group">
                    <InputGroupAddon><Search aria-hidden="true" size={15} /></InputGroupAddon>
                    <InputGroupInput
                      aria-label="Search the documentation"
                      onChange={(event) => {
                        if (!event.target.value) clearQuery();
                        else setQuery(event.target.value);
                      }}
                      onKeyDown={handleSearchKeyDown}
                      placeholder="Search documentation"
                      ref={inputRef}
                      type="search"
                      value={query}
                    />
                    {query && (
                      <InputGroupAddon align="inline-end">
                        <InputGroupButton aria-label="Clear documentation search" title="Clear documentation search" onClick={clearQuery}>
                          <X aria-hidden="true" data-icon="inline-start" size={14} />
                        </InputGroupButton>
                      </InputGroupAddon>
                    )}
                  </InputGroup>
                  <LibraryIconButton icon={BookMarked} label="Saved pages" pressed={savedOnly} onClick={() => setSavedOnly(!savedOnly)} />
                </div>
                {fullReference && (
                  <div className="fm-library-row fm-library-actions">
                    <Button disabled={!query.trim()} size="sm" type="submit" title="Search the full reference">Search</Button>
                    <Button onClick={() => showReference("index.html?full=1")} size="sm" type="button" variant="ghost">
                      <BookOpen aria-hidden="true" data-icon="inline-start" size={15} />Contents
                    </Button>
                  </div>
                )}
              </form>
            </search>
            <div className="fm-library-guide-list">
              {guides.map((item, index) => (
                <Fragment key={item.id}>
                  {item.group !== guides[index - 1]?.group && <h3>{item.group}</h3>}
                  <button
                    aria-current={item.id === guide?.id ? "page" : undefined}
                    onClick={() => openGuide(item)}
                    type="button"
                  >
                    {item.title}
                    {bookmarks.includes(item.id) && <Bookmark aria-hidden="true" data-icon="inline-end" size={14} />}
                  </button>
                </Fragment>
              ))}
              {!guides.length && (
                <div className="fm-library-empty">
                  <p role="status">No matching pages.</p>
                  <Button size="sm" onClick={() => { setSavedOnly(false); clearQuery(); }} type="button">Clear filters</Button>
                </div>
              )}
            </div>
          </nav>
          <div className="fm-library-reader" ref={reader} tabIndex={-1}>
            {guide ? (
              <GuideReader guide={guide} onGuide={openGuide} onReference={fullReference ? showReference : undefined} />
            ) : (
              <>
                <div className="fm-library-between fm-library-caption">
                  {breadcrumb && (
                    <span aria-label={`Current documentation page: ${breadcrumb}`} className="fm-start-docs__crumb">
                      <BookOpen aria-hidden="true" size={14} />
                      <span className="fm-start-docs__crumb-text">{breadcrumb}</span>
                    </span>
                  )}
                  <Button asChild size="sm" variant="ghost">
                    <a href={onlineDocsUrl(pagePath)} target="_blank" rel="noopener noreferrer">
                      Open online <ExternalLink aria-hidden="true" data-icon="inline-end" size={14} />
                    </a>
                  </Button>
                </div>
                {availability === "missing" ? (
                  <div className="fm-library-panel fm-library-empty" role="status">
                    <h2>This reference page is unavailable offline.</h2>
                    <p>Open it online or choose one of the built-in guides.</p>
                    <Button onClick={() => openGuide(GUIDES[0])} type="button">Getting started</Button>
                  </div>
                ) : (
                  <div className="fm-start-docs__stage" data-loading={!frameLoaded}>
                    {!frameLoaded && (
                      <div className="fm-start-docs__skeleton" role="status">
                        <span className="fm-start-docs__skeleton-bar fm-start-docs__skeleton-bar--title" />
                        <span className="fm-start-docs__skeleton-bar" />
                        <span className="fm-start-docs__skeleton-bar fm-start-docs__skeleton-bar--short" />
                        <span className="fm-start-visually-hidden">Opening the documentation…</span>
                      </div>
                    )}
                    {fullReference && (
                      <iframe
                        className="fm-start-docs__frame"
                        key={frameKey}
                        onLoad={() => { setFrameLoaded(true); sendTheme(); }}
                        ref={frameRef}
                        referrerPolicy="no-referrer"
                        src={src}
                        title="Fullmag documentation"
                      />
                    )}
                  </div>
                )}
              </>
            )}
          </div>
        </div>
      </div>
    </TooltipProvider>
  );
}
