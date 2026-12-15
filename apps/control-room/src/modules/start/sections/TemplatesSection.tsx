"use client";

import { Search, X } from "lucide-react";
import {
  useEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type KeyboardEvent,
} from "react";

import {
  InputGroup,
  InputGroupAddon,
  InputGroupButton,
  InputGroupInput,
} from "@/shared/ui/InputGroup";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";
import {
  Tooltip,
  TooltipContent,
  TooltipProvider,
  TooltipTrigger,
} from "@/shared/ui/Tooltip";
import { cn } from "@/shared/utils/className";

import { startScreenStore } from "../model/startScreenState";
import { STUDY_TEMPLATES, estimateFor, type StudyTemplate } from "../model/templates";
import type { ComputeProbeState } from "../model/types";
import { SolverBadge } from "../ui/SolverBadge";
import { TemplateArtwork } from "./TemplateArtwork";

type TemplateSolverFilter = "all" | "FDM" | "FEM";

const SOLVER_FILTER_OPTIONS = [
  { label: "All", value: "all" },
  { label: "FDM", value: "FDM" },
  { label: "FEM", value: "FEM" },
] as const satisfies readonly { label: string; value: TemplateSolverFilter }[];

const COMPACT_INSPECTOR_QUERY = "(max-width: 1180px)";

function isCompactInspectorViewport(): boolean {
  return (
    typeof window !== "undefined" &&
    typeof window.matchMedia === "function" &&
    window.matchMedia(COMPACT_INSPECTOR_QUERY).matches
  );
}

function openCompactDetailsDrawerIfPresent(): void {
  if (!isCompactInspectorViewport() || typeof document === "undefined") return;
  document.querySelector<HTMLElement>("[data-start-details-trigger]")?.click();
}

export function TemplatesSection({ compute }: { readonly compute: ComputeProbeState }) {
  const { selectedTemplateId } = useSyncExternalStore(
    startScreenStore.subscribe,
    startScreenStore.getSnapshot,
    startScreenStore.getServerSnapshot,
  );
  const [solverFilter, setSolverFilter] = useState<TemplateSolverFilter>("all");
  const [query, setQuery] = useState("");
  const searchInputRef = useRef<HTMLInputElement>(null);

  const filteredTemplates = useMemo(() => {
    const normalized = query.trim().toLowerCase();
    return STUDY_TEMPLATES.filter((template) => {
      if (solverFilter !== "all" && template.solver !== solverFilter) {
        return false;
      }
      if (!normalized) return true;
      const haystack = [
        template.name,
        template.description,
        template.reference,
        template.solver,
        ...template.model.map((row) => `${row.label} ${row.value}`),
      ]
        .join(" ")
        .toLowerCase();
      return haystack.includes(normalized);
    });
  }, [query, solverFilter]);

  // Populate the desktop right inspector immediately with the first visible study
  // rather than showing an empty "Pick a template" placeholder.
  useEffect(() => {
    if (filteredTemplates.length === 0 || isCompactInspectorViewport()) return;
    const stillVisible =
      selectedTemplateId !== null &&
      filteredTemplates.some((template) => template.id === selectedTemplateId);
    if (!stillVisible) {
      startScreenStore.setSelectedTemplate(filteredTemplates[0]!.id);
    }
  }, [filteredTemplates, selectedTemplateId]);

  const activateTemplate = (template: StudyTemplate) => {
    startScreenStore.setSelectedTemplate(template.id);
    openCompactDetailsDrawerIfPresent();
  };

  const handleTemplateKeyDown = (event: KeyboardEvent<HTMLDivElement>, index: number) => {
    if (event.key === "Enter" || event.key === " ") {
      event.preventDefault();
      const chosen = filteredTemplates[index];
      if (chosen) activateTemplate(chosen);
      return;
    }
    const parent = event.currentTarget.parentElement;
    const columns = parent
      ? Math.max(
          1,
          getComputedStyle(parent)
            .gridTemplateColumns.split(" ")
            .filter(Boolean).length,
        )
      : 1;
    const next =
      event.key === "ArrowRight"
        ? index + 1
        : event.key === "ArrowLeft"
          ? index - 1
          : event.key === "ArrowDown"
            ? index + columns
            : event.key === "ArrowUp"
              ? index - columns
              : event.key === "Home"
                ? 0
                : event.key === "End"
                  ? filteredTemplates.length - 1
                  : null;
    if (next === null) return;
    const target = filteredTemplates[next];
    if (!target) return;
    event.preventDefault();
    startScreenStore.setSelectedTemplate(target.id);
    document.getElementById(`fm-start-template-${target.id}`)?.focus();
  };

  const onSearchKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    if (event.nativeEvent.isComposing || event.keyCode === 229) return;
    if (event.key === "Escape" && query) {
      event.preventDefault();
      setQuery("");
    }
  };

  const hasFilters = solverFilter !== "all" || query.trim() !== "";

  return (
    <TooltipProvider delayDuration={250}>
      <header className="fm-start-page-head">
        <div className="fm-start-page-head__copy">
          <span className="fm-start-page-head__eyebrow">Canonical Python Studies</span>
          <h1>Templates</h1>
          <p>
            Ready-made studies, each a canonical Fullmag Python script in SI units with geometry,
            materials, and a configured solver. Inspect the reference benchmark and create an
            editable <code>.py</code> study or project.
          </p>
        </div>
      </header>

      <search aria-label="Filter study templates" className="fm-template-toolbar">
        <InputGroup className="fm-start-search-group">
          <InputGroupAddon align="inline-start">
            <Search aria-hidden="true" size={14} />
          </InputGroupAddon>
          <InputGroupInput
            aria-label="Search study templates"
            onChange={(event) => setQuery(event.target.value)}
            onKeyDown={onSearchKeyDown}
            placeholder="Filter by study, material, physics or benchmark…"
            ref={searchInputRef}
            type="search"
            value={query}
          />
          {query.length > 0 ? (
            <InputGroupAddon align="inline-end">
              <InputGroupButton
                aria-label="Clear filter"
                className="fm-start-search-clear"
                onClick={() => {
                  setQuery("");
                  searchInputRef.current?.focus();
                }}
              >
                <X aria-hidden="true" size={13} />
              </InputGroupButton>
            </InputGroupAddon>
          ) : null}
        </InputGroup>
        <SegmentedControl
          aria-label="Filter templates by solver"
          onValueChange={setSolverFilter}
          options={SOLVER_FILTER_OPTIONS}
          value={solverFilter}
        />
        <span aria-live="polite" className="fm-template-toolbar__count" role="status">
          {filteredTemplates.length === STUDY_TEMPLATES.length
            ? `${STUDY_TEMPLATES.length} studies`
            : `${filteredTemplates.length} of ${STUDY_TEMPLATES.length} studies`}
        </span>
      </search>

      {filteredTemplates.length === 0 ? (
        <p className="fm-start-list-empty">
          No study templates match the current filter.{" "}
          <button
            className="fm-start-link"
            onClick={() => {
              setSolverFilter("all");
              setQuery("");
              searchInputRef.current?.focus();
            }}
            type="button"
          >
            Clear filters
          </button>
        </p>
      ) : (
        <div aria-label="Study templates" className="fm-start-templates" role="listbox">
          {filteredTemplates.map((template, index) => {
            const estimate = estimateFor(template, compute);
            const selected = template.id === selectedTemplateId;
            const anySelectedInView = filteredTemplates.some((t) => t.id === selectedTemplateId);
            return (
              <div
                aria-selected={selected}
                className={cn(
                  "fm-start-card",
                  "fm-template-card",
                  selected && "fm-start-card--selected",
                )}
                id={`fm-start-template-${template.id}`}
                key={template.id}
                onClick={() => activateTemplate(template)}
                onKeyDown={(event) => handleTemplateKeyDown(event, index)}
                role="option"
                tabIndex={selected || (!anySelectedInView && index === 0) ? 0 : -1}
              >
                <span className="fm-start-card__media">
                  <TemplateArtwork solver={template.solver} templateId={template.id} />
                </span>
                <span className="fm-start-card__name">
                  <span className="fm-start-card__name-text">{template.name}</span>
                </span>
                <span className="fm-start-template__desc">{template.description}</span>
                <span className="fm-start-card__foot">
                  <SolverBadge solver={template.solver} />
                  <Tooltip>
                    <TooltipTrigger asChild>
                      <span className="fm-template-card__estimate">{estimate.text}</span>
                    </TooltipTrigger>
                    <TooltipContent>{estimate.note}</TooltipContent>
                  </Tooltip>
                </span>
              </div>
            );
          })}
        </div>
      )}
      {hasFilters && filteredTemplates.length > 0 ? (
        <p className="fm-start-inspector__note mt-3">
          Showing filtered templates.{" "}
          <button
            className="fm-start-link"
            onClick={() => {
              setSolverFilter("all");
              setQuery("");
            }}
            type="button"
          >
            Reset filter
          </button>
        </p>
      ) : null}
    </TooltipProvider>
  );
}
