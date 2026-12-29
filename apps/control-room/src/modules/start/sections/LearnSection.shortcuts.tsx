"use client";

import { ChevronRight, Keyboard, Search, X } from "lucide-react";
import { useMemo, useRef, useState, type KeyboardEvent } from "react";

import { Button } from "@/shared/ui/Button";
import {
  Dialog, DialogClose, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle, DialogTrigger,
} from "@/shared/ui/Dialog";
import { InputGroup, InputGroupAddon, InputGroupButton, InputGroupInput } from "@/shared/ui/InputGroup";

import { KEY_GROUPS } from "./LearnSection.model";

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

export function ShortcutDialog() {
  return (
    <Dialog>
      <DialogTrigger asChild>
        <Button type="button"><Keyboard aria-hidden="true" data-icon="inline-start" size={16} />Shortcuts</Button>
      </DialogTrigger>
      <DialogContent className="fm-library-keydialog">
        <DialogHeader>
          <DialogTitle>Keyboard shortcuts</DialogTitle>
          <DialogDescription>Search by key, action or section. Open the command palette with Ctrl + Shift + P.</DialogDescription>
        </DialogHeader>
        <ShortcutList />
        <DialogFooter>
          <DialogClose asChild><Button type="button">Close</Button></DialogClose>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

function ShortcutList() {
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
      event.stopPropagation();
      setQuery("");
    }
  };

  const clearFilter = () => {
    setQuery("");
    searchInputRef.current?.focus();
  };

  return (
    <div className="fm-dialog__body fm-learn-keymap">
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
                title="Clear shortcut filter"
                onClick={clearFilter}
              >
                <X aria-hidden="true" data-icon="inline-start" size={13} />
              </InputGroupButton>
            </InputGroupAddon>
          ) : null}
        </InputGroup>
      </search>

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
    </div>
  );
}
