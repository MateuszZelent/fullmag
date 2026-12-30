import type { DiscoveredInstance } from "../api/apiTypes";
import { normalizeHomePage } from "./homePages";
import {
  clearWorkspaceParams, readWorkspaceLocation, workspaceHistoryKey, workspaceHref, type WorkspaceLocation,
} from "./workspaceLocation";
import {
  HOME_SECTION_LABELS,
  isHomeSection,
  type HomeSection,
} from "./homeView";

/**
 * Addresses of the Control Room tabs. The tab in front is mirrored in the
 * page URL so a reload, a bookmark and the browser's Back/Forward reach the
 * same tab:
 *
 * - `/home` — Home Overview (`/home/overview` normalizes to `/home`);
 * - `/home/<section>` — canonical Home sections (`templates`, `import`,
 *   `analyze`, `microlab`, `learn`, `docs` with optional `?page=<docPage>`,
 *   `settings`, `about`);
 * - `/analyze/<id>` — an independent Analyze Studio session tab;
 * - `/session/<id>~<slug>/<surface>/...` — local workspace. Bare slugs remain readable;
 * - `/session/<slug>?port=<port>` — the session of another instance's tab;
 * - `/instance/<port>` — another instance's tab while it has no session.
 * - `/model-preview/<id>` — an independent read-only model preview.
 *
 * `/` and `/workspace` are aliases that resolve to whichever tab is in front.
 * Every address serves the same page; switching tabs never reloads it.
 */
export type TabRoute =
  | {
      readonly kind: "home";
      readonly section?: HomeSection;
      readonly docPage?: string | null;
      readonly page?: string | null;
      readonly nonCanonical?: boolean;
    }
  | { readonly kind: "analyze"; readonly id: string }
  | { readonly kind: "preview"; readonly id: string }
  | { readonly kind: "session"; readonly slug: string; readonly port: number | null; readonly sessionId?: string | null; readonly workspace?: WorkspaceLocation }
  | { readonly kind: "instance"; readonly port: number }
  | { readonly kind: "default" };

const MAX_SLUG_LENGTH = 96;

function parsePort(value: string | null): number | null {
  if (value === null || !/^\d{1,5}$/.test(value)) return null;
  const port = Number(value);
  return port > 0 && port <= 65_535 ? port : null;
}

function normalizeDocPage(raw: string | null | undefined): string | null {
  const trimmed = raw?.trim() ?? "";
  if (!trimmed || trimmed === "index.html") return null;
  return trimmed;
}

/** The URL-safe form of a session name: lower case, `-` between words. */
export function sessionSlug(name: string): string {
  const slug = name
    .normalize("NFKD")
    .replace(/[̀-ͯ]/g, "")
    .toLowerCase()
    .replace(/ł/g, "l")
    .replace(/[^a-z0-9_]+/g, "-")
    .replace(/^-+/, "")
    .slice(0, MAX_SLUG_LENGTH)
    .replace(/-+$/, "");
  return slug || "untitled";
}

export function formatHomeDocumentTitle(
  section: HomeSection | undefined,
  appTitle = "Fullmag Control Room",
): string {
  const resolved = section ?? "home";
  if (resolved === "home") {
    return `Home | ${appTitle}`;
  }
  return `${HOME_SECTION_LABELS[resolved]} · Home | ${appTitle}`;
}

export function parseTabRoute(pathname: string, search: string): TabRoute {
  const segments = pathname.split("/").filter(Boolean);
  if (segments[0] === "home") {
    if (segments.length === 1) {
      return { kind: "home" };
    }
    if (segments.length >= 2) {
      let rawSection = "";
      try {
        rawSection = decodeURIComponent(segments[1]).trim().toLowerCase();
      } catch {
        return { kind: "home", section: "home", nonCanonical: true };
      }
      if (rawSection === "overview") {
        return { kind: "home", section: "home", nonCanonical: true };
      }
      if (rawSection !== "home" && isHomeSection(rawSection)) {
        if (segments.length > 2) {
          if (rawSection !== "settings" && rawSection !== "about") {
            return { kind: "home", section: "home", nonCanonical: true };
          }
          const page = segments.length === 3 ? normalizeHomePage(rawSection, segments[2]) : null;
          return { kind: "home", section: rawSection, ...(page ? { page } : { nonCanonical: true }) };
        }
        if (rawSection === "docs") {
          const rawPage = new URLSearchParams(search).get("page")?.trim() ?? "";
          const docPage = normalizeDocPage(rawPage);
          return {
            kind: "home",
            section: "docs",
            ...(docPage ? { docPage } : {}),
            ...(rawPage === "index.html" ? { nonCanonical: true } : {}),
          };
        }
        return { kind: "home", section: rawSection };
      }
      return { kind: "home", section: "home", nonCanonical: true };
    }
    return { kind: "home", section: "home", nonCanonical: true };
  }
  if (segments.length === 2 && segments[0] === "analyze" && /^analyze-[a-z0-9-]+$/i.test(segments[1])) {
    return { kind: "analyze", id: segments[1] };
  }
  if (segments.length === 2 && segments[0] === "model-preview" && /^preview-[0-9a-f]{32}$/.test(segments[1])) {
    return { kind: "preview", id: segments[1] };
  }
  if (segments.length === 2 && segments[0] === "instance") {
    if (new URLSearchParams(search).has("port")) return { kind: "home" };
    const port = parsePort(segments[1]);
    return port === null ? { kind: "default" } : { kind: "instance", port };
  }
  if (segments.length >= 2 && segments[0] === "session") {
    let name: string;
    try {
      name = decodeURIComponent(segments[1]);
    } catch {
      return { kind: "default" };
    }
    const ports = new URLSearchParams(search).getAll("port");
    const port = parsePort(ports[0] ?? null);
    // A broken peer link must never select a same-named local session.
    if (ports.length > 0 && (port === null || ports.length !== 1 || segments.length !== 2)) {
      return { kind: "home" };
    }
    const separator = name.lastIndexOf("~");
    if (separator >= 0 && (separator === 0 || port !== null)) return { kind: "home" };
    return {
      kind: "session", slug: sessionSlug(name.slice(separator + 1)), port,
      ...(separator >= 0 ? { sessionId: name.slice(0, separator) } : {}),
      ...(port === null && segments.length > 2 ? { workspace: readWorkspaceLocation(pathname, search) } : {}),
    };
  }
  const sessionQuery = new URLSearchParams(search).get("session")?.trim();
  if (
    sessionQuery &&
    (segments.length === 0 || (segments.length === 1 && segments[0] === "workspace"))
  ) {
    return { kind: "session", slug: sessionSlug(sessionQuery), port: null };
  }
  return { kind: "default" };
}

export function formatTabRoute(route: Exclude<TabRoute, { kind: "default" }>): string {
  switch (route.kind) {
    case "home": {
      const section = route.section ?? "home";
      if (section === "home") return "/home";
      if (section === "docs") {
        const docPage = normalizeDocPage(route.docPage);
        if (docPage) {
          const params = new URLSearchParams({ page: docPage });
          return `/home/docs?${params.toString()}`;
        }
        return "/home/docs";
      }
      const page = normalizeHomePage(section, route.page);
      return `/home/${section}` + (page ? "/" + page : "");
    }
    case "analyze":
      return `/analyze/${encodeURIComponent(route.id)}`;
    case "preview":
      return `/model-preview/${encodeURIComponent(route.id)}`;
    case "instance":
      return `/instance/${route.port}`;
    case "session": {
      const prefix = route.sessionId && route.workspace ? encodeURIComponent(route.sessionId) + "~" : "";
      const base = `/session/${prefix}${encodeURIComponent(route.slug)}`;
      if (route.workspace && route.port === null) return workspaceHref(base, route.workspace);
      return base + (route.port === null ? "" : `?port=${route.port}`);
    }
  }
}

/**
 * The address of `route` that keeps the query parameters a tab address does
 * not own, such as instance pins and diagnostic flags read on load.
 */
export function tabRouteHref(route: Exclude<TabRoute, { kind: "default" }>, search: string): string {
  const [pathname, ownQuery = ""] = formatTabRoute(route).split("?");
  const params = new URLSearchParams(search);
  clearWorkspaceParams(params);
  params.delete("session");
  params.delete("port");
  params.delete("page");
  for (const [key, value] of new URLSearchParams(ownQuery)) params.append(key, value);
  const query = params.toString();
  return query ? `${pathname}?${query}` : pathname;
}

/**
 * Which tab or canonical `/home/<section>` view an address names:
 * - section transitions (`home:home` <-> `home:templates` <-> `home:microlab`)
 *   have distinct keys so `tabRouteChangePushes` adds browser history entries;
 * - intra-doc `?page=` updates on `/home/docs` share `home:docs` so Sphinx
 *   page updates use `replaceState`;
 * - a renamed or replaced session stays in the same `session:<id>` tab.
 */
export function tabRouteKey(route: TabRoute): string | null {
  switch (route.kind) {
    case "home":
      return `home:${route.section ?? "home"}` + (route.page ? "/" + route.page : "");
    case "analyze":
      return `analyze:${route.id}`;
    case "preview":
      return route.id;
    case "instance":
      return `instance:${route.port}`;
    case "session":
      return route.port === null
        ? `session:${route.sessionId ?? route.slug}`
        : `instance:${route.port}`;
    case "default":
      return null;
  }
}

/** The session an instance tab shows: its current one, as the tab label does. */
function instanceSession(instance: DiscoveredInstance | undefined) {
  return instance?.sessions.find((entry) => entry.current);
}

export interface ActiveTabState {
  readonly homeOpen: boolean;
  readonly homeSection?: HomeSection;
  readonly homePage?: string | null;
  readonly homeDocPage?: string | null;
  readonly activePort: number | null;
  readonly activeAnalyzeTabId?: string | null;
  readonly previewId?: string | null;
  /** Explicitly active local session ID when multiple local sessions exist. */
  readonly activeSessionId?: string | null;
  /** Number of live (non-preview) sessions on this backend. */
  readonly localSessionCount?: number;
  /** All local sessions on this backend (for unique human-readable slug collision detection). */
  readonly localSessions?: readonly LocalSessionSummaryLike[];
  /** This instance's current session, or null when it has none. */
  readonly currentSessionName: string | null;
  /** Discovered instances by port, or null before discovery answered. */
  readonly instances: ReadonlyMap<number, DiscoveredInstance> | null;
}

/** The address of the tab in front, mirroring the tab strip's selection. */
export function activeTabRoute(state: ActiveTabState): Exclude<TabRoute, { kind: "default" }> {
  if (state.activePort !== null) {
    const session = instanceSession(state.instances?.get(state.activePort));
    return session
      ? { kind: "session", slug: sessionSlug(session.name), port: state.activePort }
      : { kind: "instance", port: state.activePort };
  }
  if (state.previewId) return { kind: "preview", id: state.previewId };
  if (!state.homeOpen && state.activeAnalyzeTabId) {
    return { kind: "analyze", id: state.activeAnalyzeTabId };
  }
  if (!state.homeOpen) {
    if (state.currentSessionName !== null) {
      const candidateSlug = sessionSlug(state.currentSessionName);
      const liveSessions = state.localSessions?.filter(
        (entry) => entry.status !== "preview",
      );
      const hasSlugCollision =
        liveSessions !== undefined
          ? liveSessions.filter((entry) => sessionSlug(entry.name) === candidateSlug).length > 1
          : Boolean(state.activeSessionId && (state.localSessionCount ?? 0) > 1);
      const slug =
        hasSlugCollision && state.activeSessionId
          ? state.activeSessionId
          : candidateSlug;
      return {
        kind: "session",
        slug,
        port: null,
        ...(state.activeSessionId ? { sessionId: state.activeSessionId } : {}),
      };
    }
    if (state.activeSessionId && (state.localSessionCount ?? 0) > 1) {
      return {
        kind: "session",
        slug: state.activeSessionId,
        port: null,
        sessionId: state.activeSessionId,
      };
    }
  }
  const section = state.homeSection ?? "home";
  if (section === "home") {
    return { kind: "home" };
  }
  const docPage = section === "docs" ? normalizeDocPage(state.homeDocPage) : null;
  const page = normalizeHomePage(section, state.homePage);
  return {
    kind: "home",
    section,
    ...(page ? { page } : {}),
    ...(docPage ? { docPage } : {}),
  };
}

/** What opening an address does to the tabs. */
export type TabRouteAction =
  | { readonly kind: "home"; readonly section?: HomeSection; readonly docPage?: string | null; readonly page?: string | null }
  | { readonly kind: "analyze"; readonly id: string }
  | { readonly kind: "preview"; readonly id: string }
  | { readonly kind: "session"; readonly sessionId?: string }
  | { readonly kind: "instance"; readonly port: number }
  | { readonly kind: "none" };

export interface LocalSessionSummaryLike {
  readonly session_id: string;
  readonly name: string;
  readonly current?: boolean;
  readonly status?: string;
}

export interface TabRouteContext {
  /** The current UI port can lie outside the discovery window. */
  readonly pagePort?: number;
  readonly analyzeTabIds?: ReadonlySet<string>;
  readonly previewIds?: ReadonlySet<string>;
  /** All live sessions on this backend (for multi-session `/session/<id>` routing). */
  readonly localSessions?: readonly LocalSessionSummaryLike[];
  /** This instance's current session, or null when it has none. */
  readonly currentSessionName: string | null;
  /** Discovered instances, or null while discovery has not answered. */
  readonly instances: readonly DiscoveredInstance[] | null;
}

function resolveInstancePort(
  port: number,
  { instances, pagePort }: TabRouteContext,
): TabRouteAction | "wait" {
  if (port === pagePort) return { kind: "home" };
  if (instances === null) return "wait";
  // A missing peer still owns an unavailable tab (ADR 0069). A port serving
  // this very API, including an alias, must never cover the local workspace.
  return instances.some((instance) => instance.port === port && instance.is_self)
    ? { kind: "home" }
    : { kind: "instance", port };
}

/**
 * Resolve a requested address into a tab, or `"wait"` until discovery
 * answers. A session that is no longer open anywhere on this host falls back
 * to Home, which lists what is.
 */
export function resolveTabRoute(route: TabRoute, context: TabRouteContext): TabRouteAction | "wait" {
  switch (route.kind) {
    case "default":
      return { kind: "none" };
    case "home": {
      const section = route.section ?? "home";
      if (section === "home") {
        return { kind: "home" };
      }
      const docPage = section === "docs" ? normalizeDocPage(route.docPage) : null;
      const page = normalizeHomePage(section, route.page);
      return {
        kind: "home",
        section,
        ...(page ? { page } : {}),
        ...(docPage ? { docPage } : {}),
      };
    }
    case "analyze":
      return context.analyzeTabIds?.has(route.id) ? route : { kind: "home" };
    case "preview":
      return context.previewIds?.has(route.id) ? route : { kind: "home" };
    case "instance":
      return resolveInstancePort(route.port, context);
    case "session": {
      if (route.port !== null) return resolveInstancePort(route.port, context);
      if (route.sessionId) {
        if (!context.localSessions) return "wait";
        const exists = context.localSessions.some((entry) =>
          entry.status !== "preview" && entry.session_id === route.sessionId);
        return exists ? { kind: "session", sessionId: route.sessionId } : { kind: "home" };
      }
      if (context.localSessions) {
        const liveSessions = context.localSessions.filter((entry) => entry.status !== "preview");
        const byId = liveSessions.find(
          (entry) =>
            entry.session_id === route.slug ||
            sessionSlug(entry.session_id) === route.slug,
        );
        if (byId) {
          return { kind: "session", sessionId: byId.session_id };
        }
        const byName = liveSessions.filter((entry) => sessionSlug(entry.name) === route.slug);
        if (byName.length > 1) return { kind: "home" };
        if (byName.length === 1) {
          return { kind: "session", sessionId: byName[0].session_id };
        }
      }
      if (
        context.currentSessionName !== null &&
        sessionSlug(context.currentSessionName) === route.slug
      ) {
        return { kind: "session" };
      }
      if (context.instances === null) return "wait";
      const matches = context.instances.filter((instance) => {
        const session = instanceSession(instance);
        return !instance.is_self && instance.port !== context.pagePort && session !== undefined && sessionSlug(session.name) === route.slug;
      });
      return matches.length === 1 ? { kind: "instance", port: matches[0].port } : { kind: "home" };
    }
  }
}

/**
 * Attaches the stable local `sessionId` to a parsed URL route so that
 * `tabRouteKey` stays keyed solely by `session:${sessionId}` when the active
 * local session is renamed in place (its old slug no longer appears in
 * `liveSessions`, so `lastActiveSessionId` identifies the shown URL).
 */
export function bindShownTabRouteSessionId(
  shown: TabRoute,
  options: {
    readonly currentHref: string;
    readonly lastShownHref: string | null;
    readonly lastActiveSessionId: string | null;
    readonly liveSessions?: readonly LocalSessionSummaryLike[];
  },
): TabRoute {
  if (shown.kind !== "session" || shown.port !== null || shown.sessionId) {
    return shown;
  }
  if (options.lastActiveSessionId && options.lastShownHref === options.currentHref) {
    return { ...shown, sessionId: options.lastActiveSessionId };
  }
  if (options.liveSessions) {
    const matched = options.liveSessions.find(
      (entry) =>
        entry.status !== "preview" &&
        (entry.session_id === shown.slug ||
          sessionSlug(entry.session_id) === shown.slug ||
          sessionSlug(entry.name) === shown.slug),
    );
    if (matched) {
      return { ...shown, sessionId: matched.session_id };
    }
  }
  return shown;
}

interface PendingTabSessionReplacement {
  readonly fromSessionId: string | null;
  readonly toSessionId: string;
}

let pendingTabSessionReplacement: PendingTabSessionReplacement | null = null;

/**
 * Records a one-shot in-place session replacement (`replace_current: true`)
 * so `TabRouteSync` updates the address bar with `replaceState` instead of
 * pushing the retired session's URL onto browser history.
 */
export function markPendingTabSessionReplacement(
  fromSessionId: string | null,
  toSessionId: string,
): void {
  const normalizedTo = toSessionId.trim();
  if (!normalizedTo) {
    pendingTabSessionReplacement = null;
    return;
  }
  pendingTabSessionReplacement = {
    fromSessionId: fromSessionId?.trim() || null,
    toSessionId: normalizedTo,
  };
}

/**
 * Consumes a pending in-place session replacement when the transition from
 * `fromSessionId` to `toSessionId` matches the recorded replacement.
 */
export function consumePendingTabSessionReplacement(
  fromSessionId: string | null,
  toSessionId: string,
): boolean {
  const pending = pendingTabSessionReplacement;
  if (!pending) return false;
  const normalizedTo = toSessionId.trim();
  if (!normalizedTo || pending.toSessionId !== normalizedTo) return false;
  const normalizedFrom = fromSessionId?.trim() || null;
  if (
    pending.fromSessionId !== null &&
    normalizedFrom !== null &&
    pending.fromSessionId !== normalizedFrom
  ) {
    return false;
  }
  pendingTabSessionReplacement = null;
  return true;
}

export function clearPendingTabSessionReplacement(): void {
  pendingTabSessionReplacement = null;
}

/**
 * Whether moving from the address in the bar to `next` adds a history entry.
 * Switching tabs or canonical `/home/<section>` views does; resolving a
 * non-canonical `/home/*` alias, updating `?page=` inside `/home/docs`,
 * renaming/replacing a session in place, or leaving a closed tab only
 * corrects the address via `replaceState`.
 */
export function tabRouteChangePushes(
  current: TabRoute,
  next: TabRoute,
  openPorts: readonly number[],
  closedPreview: string | null = null,
  closedAnalyzeTab: string | null = null,
  replacedSession = false,
): boolean {
  if (replacedSession) return false;
  if (current.kind === "home" && current.nonCanonical) return false;
  if (current.kind === "preview" && current.id === closedPreview) return false;
  if (current.kind === "analyze" && current.id === closedAnalyzeTab) return false;
  const currentKey = tabRouteKey(current);
  if (current.kind === "session" && next.kind === "session" && currentKey === tabRouteKey(next) &&
      current.workspace && next.workspace) {
    return workspaceHistoryKey(current.workspace) !== workspaceHistoryKey(next.workspace);
  }
  if (currentKey === null || currentKey === tabRouteKey(next)) return false;
  const currentPort =
    current.kind === "instance" ? current.port : current.kind === "session" ? current.port : null;
  return currentPort === null || openPorts.includes(currentPort);
}
