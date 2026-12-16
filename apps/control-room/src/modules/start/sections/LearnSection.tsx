"use client";

import {
  ArrowRight,
  BookOpen,
  Bug,
  ChevronRight,
  Code2,
  Compass,
  ExternalLink,
  History,
  Search,
  ShieldCheck,
  X,
  type LucideIcon,
} from "lucide-react";
import {
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
  type MouseEvent,
} from "react";

import { Button } from "@/shared/ui/Button";
import {
  InputGroup,
  InputGroupAddon,
  InputGroupButton,
  InputGroupInput,
} from "@/shared/ui/InputGroup";

import { startScreenStore } from "../model/startScreenState";

import {
  KEY_GROUPS,
  LEARN_RESOURCES,
  type LearnResourceDomain,
} from "./LearnSection.model";

const DOMAIN_ICONS: Readonly<Record<LearnResourceDomain, LucideIcon>> = {
  definition: BookOpen,
  study: Compass,
  physics: Code2,
  mesh: ShieldCheck,
  visualization: History,
  geometry: Bug,
};

type KeyToken =
  | { readonly kind: "kbd"; readonly text: string }
  | { readonly kind: "note"; readonly text: string };

const NON_KEY_WORDS = new Set(["…", "/", "or", "grid:", "too)"]);

export function tokenizeShortcutKeys(raw: string): readonly KeyToken[] {
  if (raw.startsWith("/home/")) {
    return [{ kind: "kbd", text: raw }];
  }
  if (raw === "Search bar") {
    return [{ kind: "note", text: raw }];
  }
  const parts = raw.split(/\s+/).filter(Boolean);
  const tokens: KeyToken[] = [];
  for (const part of parts) {
    if (part.startsWith("(") || part.endsWith(")") || part.endsWith(":") || NON_KEY_WORDS.has(part)) {
      tokens.push({ kind: "note", text: part });
    } else {
      tokens.push({ kind: "kbd", text: part });
    }
  }
  return tokens;
}

function isPlainLeftClick(event: MouseEvent<HTMLAnchorElement>): boolean {
  return (
    event.button === 0 &&
    !event.metaKey &&
    !event.ctrlKey &&
    !event.shiftKey &&
    !event.altKey
  );
}

export function docsDeepLinkHref(page: string): string {
  return `/home/docs?page=${page}`;
}

export function filterKeyGroups(
  groups: readonly (typeof KEY_GROUPS)[number][],
  rawQuery: string,
): readonly (typeof KEY_GROUPS)[number][] {
  const normalizedQuery = rawQuery.trim().toLocaleLowerCase("en-US");
  if (!normalizedQuery) return groups;
  return groups.flatMap((group) => {
    const groupMatches = group.title.toLocaleLowerCase("en-US").includes(normalizedQuery);
    const rows = groupMatches
      ? group.rows
      : group.rows.filter(
          (row) =>
            row.action.toLocaleLowerCase("en-US").includes(normalizedQuery) ||
            row.keys.toLocaleLowerCase("en-US").includes(normalizedQuery),
        );
    return rows.length > 0 ? [{ ...group, rows }] : [];
  });
}

export function LearnSection() {
  const [query, setQuery] = useState("");
  const searchInputRef = useRef<HTMLInputElement>(null);

  const normalizedQuery = query.trim().toLocaleLowerCase("en-US");

  const filteredGroups = useMemo(() => filterKeyGroups(KEY_GROUPS, query), [query]);

  const totalMatches = useMemo(
    () => filteredGroups.reduce((sum, group) => sum + group.rows.length, 0),
    [filteredGroups],
  );

  const handleSearchKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    if (event.key === "Enter") {
      if (event.nativeEvent.isComposing || event.keyCode === 229) {
        return;
      }
      event.preventDefault();
      return;
    }
    if (event.key === "Escape" && query.length > 0) {
      event.preventDefault();
      setQuery("");
    }
  };

  const clearFilter = () => {
    setQuery("");
    searchInputRef.current?.focus();
  };

  return (
    <div className="fm-learn-layout">
      <header className="fm-start-page-head">
        <div className="fm-start-page-head__copy">
          <span className="fm-start-page-head__eyebrow">Reference &amp; Shortcuts</span>
          <h1>Learn</h1>
          <p>
            The things you look up rather than memorise — bundled physics and Python DSL
            documentation, validation benchmarks, and keyboard shortcuts across Control Room.
          </p>
        </div>
      </header>

      <section aria-labelledby="fm-start-resources-title" className="fm-start-section">
        <div className="fm-start-section__head">
          <h2 className="fm-start-section__title" id="fm-start-resources-title">
            Resources
          </h2>
        </div>
        <div className="fm-start-resources">
          {LEARN_RESOURCES.map((resource) => {
            const DomainIcon = DOMAIN_ICONS[resource.domain];
            if (resource.page) {
              const targetPage = resource.page;
              return (
                <a
                  className="fm-start-resource-card"
                  data-domain={resource.domain}
                  href={docsDeepLinkHref(targetPage)}
                  key={resource.title}
                  onClick={(event) => {
                    if (!isPlainLeftClick(event)) return;
                    event.preventDefault();
                    startScreenStore.requestDocs(targetPage);
                  }}
                >
                  <div className="fm-start-resource-card__top">
                    <span aria-hidden="true" className="fm-start-resource-card__glyph">
                      <DomainIcon size={16} />
                    </span>
                    <span className="fm-start-resource-card__category">{resource.category}</span>
                    <ArrowRight
                      aria-hidden="true"
                      className="fm-start-resource-card__arrow"
                      size={14}
                    />
                  </div>
                  <div className="fm-start-resource-card__head">
                    <span className="fm-start-resource-card__title">{resource.title}</span>
                  </div>
                  <p className="fm-start-resource-card__desc">{resource.description}</p>
                </a>
              );
            }
            return (
              <a
                className="fm-start-resource-card"
                data-domain={resource.domain}
                href={resource.href}
                key={resource.title}
                rel="noopener noreferrer"
                target="_blank"
              >
                <div className="fm-start-resource-card__top">
                  <span aria-hidden="true" className="fm-start-resource-card__glyph">
                    <DomainIcon size={16} />
                  </span>
                  <span className="fm-start-resource-card__category">{resource.category}</span>
                  <ExternalLink
                    aria-hidden="true"
                    className="fm-start-resource-card__arrow"
                    size={14}
                  />
                </div>
                <div className="fm-start-resource-card__head">
                  <span className="fm-start-resource-card__title">{resource.title}</span>
                </div>
                <p className="fm-start-resource-card__desc">{resource.description}</p>
              </a>
            );
          })}
        </div>
      </section>

      <section
        aria-labelledby="fm-start-keys-title"
        className="fm-start-section fm-ref-card fm-learn-keymap"
      >
        <div className="fm-learn-keymap__header">
          <div className="fm-learn-keymap__title-wrap">
            <h2 className="fm-ref-card__title" id="fm-start-keys-title">
              Keyboard map
            </h2>
            <p className="fm-ref-card__subtitle">
              Every start-screen action, including MicroLab navigation, is also reachable from the
              command palette (<kbd className="fm-start-kbd">Ctrl</kbd>{" "}
              <kbd className="fm-start-kbd">⇧</kbd> <kbd className="fm-start-kbd">P</kbd>).
            </p>
          </div>
          <search className="fm-learn-keymap__search">
            <InputGroup className="fm-learn-keymap__input-group">
              <InputGroupAddon align="inline-start">
                <Search aria-hidden="true" size={14} />
              </InputGroupAddon>
              <InputGroupInput
                aria-label="Filter shortcuts or actions"
                onChange={(event) => setQuery(event.target.value)}
                onKeyDown={handleSearchKeyDown}
                placeholder="Filter shortcuts or actions…"
                ref={searchInputRef}
                type="search"
                value={query}
              />
              {query.length > 0 ? (
                <InputGroupAddon align="inline-end">
                  <InputGroupButton
                    aria-label="Clear shortcut filter"
                    onClick={clearFilter}
                  >
                    <X aria-hidden="true" size={13} />
                  </InputGroupButton>
                </InputGroupAddon>
              ) : null}
            </InputGroup>
          </search>
        </div>

        <div aria-live="polite" className="fm-start-visually-hidden" role="status">
          {normalizedQuery
            ? `${totalMatches} ${totalMatches === 1 ? "shortcut matches" : "shortcuts match"} "${query.trim()}"`
            : ""}
        </div>

        {filteredGroups.length > 0 ? (
          <div className="fm-learn-keymap__groups">
            {filteredGroups.map((group) => (
              <details className="fm-learn-keygroup fm-start-keys" key={group.id} open>
                <summary className="fm-learn-keygroup__summary">
                  <ChevronRight
                    aria-hidden="true"
                    className="fm-learn-keygroup__chevron"
                    size={14}
                  />
                  <span className="fm-learn-keygroup__title">{group.title}</span>
                  <span className="fm-learn-keygroup__count">{group.rows.length}</span>
                </summary>
                <dl className="fm-learn-keygroup__grid fm-start-kv__grid">
                  {group.rows.map((row) => {
                    const tokens = tokenizeShortcutKeys(row.keys);
                    return (
                      <div className="fm-learn-keyrow fm-start-kv__row" key={row.action}>
                        <dt className="fm-learn-keyrow__action">{row.action}</dt>
                        <dd className="fm-learn-keyrow__keys">
                          {tokens.map((token, index) =>
                            token.kind === "kbd" ? (
                              <kbd className="fm-start-kbd" key={`${index}:${token.text}`}>
                                {token.text}
                              </kbd>
                            ) : (
                              <span
                                className="fm-learn-keyrow__note"
                                key={`${index}:${token.text}`}
                              >
                                {token.text}
                              </span>
                            ),
                          )}
                        </dd>
                      </div>
                    );
                  })}
                </dl>
              </details>
            ))}
          </div>
        ) : (
          <div className="fm-learn-keymap__empty" role="status">
            <p>No keyboard shortcuts match &ldquo;{query.trim()}&rdquo;.</p>
            <Button onClick={clearFilter} size="sm" type="button" variant="secondary">
              Clear filter
            </Button>
          </div>
        )}
      </section>
    </div>
  );
}
