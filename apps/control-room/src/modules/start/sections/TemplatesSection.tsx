"use client";

import { Search, SearchX, Star, Timer, X } from "lucide-react";
import { useEffect, useRef, useState, useSyncExternalStore, type KeyboardEvent } from "react";

import { Button } from "@/shared/ui/Button";
import { InputGroup, InputGroupAddon, InputGroupButton, InputGroupInput } from "@/shared/ui/InputGroup";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/shared/ui/Select";
import { Tooltip, TooltipContent, TooltipProvider, TooltipTrigger } from "@/shared/ui/Tooltip";

import { buildTemplateProjectSource } from "../model/scriptProject";
import { startScreenStore } from "../model/startScreenState";
import { STUDY_TEMPLATES, estimateFor } from "../model/templates";
import type { SolverKind } from "../model/types";
import { CreateProjectAction } from "../ui/CreateProjectAction";
import { useLibraryPreferences } from "./libraryPreferences";
import { LibraryHeader, StudyModel, studyById } from "./LibraryStudy";
import { EstimateHelp, FavoriteStudy, StudyDetails, type TemplatesSectionProps } from "./TemplatesSection.details";
import { matchStudy, orderStudies, studyCaption } from "./TemplatesSection.model";

const methods = [
  { label: "Default", value: "all" }, { label: "FDM", value: "FDM" }, { label: "FEM", value: "FEM" },
] as const;

const cardSolversOptions = [
  { label: "FDM", value: "FDM" }, { label: "FEM", value: "FEM" },
] as const;

export function TemplatesSection(props: TemplatesSectionProps) {
  const { selectedTemplateId, selectedTemplateSolver } = useSyncExternalStore(
    startScreenStore.subscribe, startScreenStore.getSnapshot, startScreenStore.getServerSnapshot,
  );
  const { favorites } = useLibraryPreferences();
  const [method, setMethod] = useState<(typeof methods)[number]["value"]>("all");
  const [cardSolvers, setCardSolvers] = useState<Readonly<Record<string, SolverKind>>>({});
  const [query, setQuery] = useState("");
  const [onlySaved, setOnlySaved] = useState(false);
  const [sort, setSort] = useState("featured");
  const search = useRef<HTMLInputElement>(null);
  const container = useRef<HTMLDivElement>(null);
  const restoreFocus = useRef<string | null>(null);
  const selected = selectedTemplateId ? studyById(selectedTemplateId) : undefined;
  const globalSolver: SolverKind | null = method === "all" ? null : method;
  const studies = STUDY_TEMPLATES.filter((study) =>
    (!onlySaved || favorites.includes(study.id)) && matchStudy(study, query),
  ).sort((a, b) => orderStudies(a, b, sort, globalSolver));

  function solverFor(studyId: string, fallback: SolverKind): SolverKind {
    return cardSolvers[studyId] ?? globalSolver ?? fallback;
  }

  useEffect(() => {
    if (selected) {
      container.current?.focus();
      container.current?.scrollIntoView?.({ block: "start" });
    } else if (restoreFocus.current) {
      const card = document.getElementById(`fm-start-template-${restoreFocus.current}`);
      (card ?? search.current)?.focus();
      restoreFocus.current = null;
    }
  }, [selected]);

  function moveFocus(event: KeyboardEvent<HTMLButtonElement>, index: number) {
    if (!["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown", "Home", "End"].includes(event.key)) return;
    const grid = event.currentTarget.closest(".fm-library-cards");
    const columns = grid ? getComputedStyle(grid).gridTemplateColumns.split(" ").length : 1;
    const next = {
      ArrowRight: index + 1, ArrowLeft: index - 1, ArrowUp: index - columns, ArrowDown: index + columns,
      Home: 0, End: studies.length - 1,
    }[event.key];
    if (next === undefined) return;
    event.preventDefault();
    const study = studies[next];
    if (study) document.getElementById(`fm-start-template-${study.id}`)?.focus();
  }

  return (
    <TooltipProvider delayDuration={250}>
      <div className="fm-library" ref={container} tabIndex={-1}>
        {selected ? (
          <StudyDetails
            {...props}
            initialSolver={selectedTemplateSolver ?? solverFor(selected.id, selected.solver)}
            key={selected.id}
            onBack={() => {
              restoreFocus.current = selected.id;
              startScreenStore.setSelectedTemplate(null);
            }}
            saved={favorites.includes(selected.id)}
            study={selected}
          />
        ) : (
          <>
            <LibraryHeader
              title="Templates"
              description="Start from a reference study in FDM or FEM, or inspect its Python script."
            >
              <EstimateHelp />
            </LibraryHeader>
            <search aria-label="Filter study templates" className="fm-library-tools">
              <SegmentedControl
                aria-label="Template discretization method"
                onValueChange={(next) => {
                  setMethod(next);
                  setCardSolvers({});
                }}
                options={methods}
                value={method}
              />
              <Button aria-pressed={onlySaved} onClick={() => setOnlySaved(!onlySaved)} type="button">
                <Star aria-hidden="true" data-icon="inline-start" size={16} />Favorites
              </Button>
              <InputGroup className="fm-library-search">
                <InputGroupAddon><Search aria-hidden="true" size={15} /></InputGroupAddon>
                <InputGroupInput
                  aria-label="Search study templates"
                  onChange={(event) => setQuery(event.target.value)}
                  onKeyDown={(event) => {
                    if (event.key === "Escape" && query && !event.nativeEvent.isComposing && event.keyCode !== 229) {
                      event.preventDefault();
                      setQuery("");
                    }
                  }}
                  placeholder="Search studies or materials"
                  ref={search}
                  type="search"
                  value={query}
                />
                {query && (
                  <InputGroupAddon align="inline-end">
                    <InputGroupButton aria-label="Clear filter" title="Clear filter" onClick={() => {
                      setQuery("");
                      search.current?.focus();
                    }}>
                      <X aria-hidden="true" data-icon="inline-start" size={14} />
                    </InputGroupButton>
                  </InputGroupAddon>
                )}
              </InputGroup>
              <Select value={sort} onValueChange={setSort}>
                <SelectTrigger aria-label="Sort templates"><SelectValue /></SelectTrigger>
                <SelectContent>
                  <SelectItem value="featured">Featured</SelectItem>
                  <SelectItem value="time">Shortest first</SelectItem>
                  <SelectItem value="name">Name A–Z</SelectItem>
                </SelectContent>
              </Select>
            </search>
            <div className="fm-library-between fm-library-caption">
              <span role="status">
                {studies.length} of {STUDY_TEMPLATES.length} studies
                {globalSolver ? ` · configured for ${globalSolver}` : " · FDM & FEM available"}
              </span>
              <span>{props.compute ? "Host estimates where available · RTX 4090 reference" : "Time and VRAM estimated on RTX 4090"}</span>
            </div>
            {studies.length === 0 ? (
              <div className="fm-library-panel fm-library-empty">
                {onlySaved ? <Star aria-hidden="true" size={26} /> : <SearchX aria-hidden="true" size={26} />}
                <h2>{onlySaved ? "No matching favorites" : "No matching studies"}</h2>
                <p>{onlySaved ? "Use the star to save a template here." : "Try a material, solver type or shorter search term."}</p>
                <Button onClick={() => {
                  setMethod("all");
                  setCardSolvers({});
                  setOnlySaved(false);
                  setSort("featured");
                  setQuery("");
                  search.current?.focus();
                }} type="button">Show all templates</Button>
              </div>
            ) : (
              <div className="fm-library-cards">
                {studies.map((study, index) => {
                  const activeSolver = solverFor(study.id, study.solver);
                  const estimate = estimateFor(study, props.compute, activeSolver);
                  return (
                    <article className="fm-library-panel fm-library-card" key={study.id}>
                      <StudyModel showSolver solver={activeSolver} study={study} />
                      <h2>
                        <button
                          className="fm-library-target"
                          id={`fm-start-template-${study.id}`}
                          onClick={() => startScreenStore.setSelectedTemplate(study.id, activeSolver)}
                          onKeyDown={(event) => moveFocus(event, index)}
                          type="button"
                        >{study.name}</button>
                      </h2>
                      <p>{studyCaption(study)}</p>
                      <div className="fm-library-card__solver">
                        <SegmentedControl
                          aria-label={`Discretization for ${study.name}`}
                          className="fm-library-card__solver-control"
                          onValueChange={(nextSolver) =>
                            setCardSolvers((current) => ({ ...current, [study.id]: nextSolver }))
                          }
                          options={cardSolversOptions}
                          value={activeSolver}
                        />
                        {activeSolver === study.solver ? (
                          <span className="fm-library-hint">Recommended</span>
                        ) : null}
                      </div>
                      <FavoriteStudy saved={favorites.includes(study.id)} study={study} />
                      <footer className="fm-library-between">
                        <Tooltip>
                          <TooltipTrigger asChild>
                            <span className="fm-library-estimate">
                              <Timer aria-hidden="true" size={15} />{estimate.text}
                            </span>
                          </TooltipTrigger>
                          <TooltipContent>{estimate.note}</TooltipContent>
                        </Tooltip>
                        <CreateProjectAction
                          className="fm-library-use"
                          compute={props.compute}
                          creator={props.projectCreator ?? null}
                          initialSolver={activeSolver}
                          label="Use template"
                          size="sm"
                          source={buildTemplateProjectSource(study, activeSolver)}
                          template={study}
                          variant="secondary"
                        />
                      </footer>
                    </article>
                  );
                })}
              </div>
            )}
          </>
        )}
      </div>
    </TooltipProvider>
  );
}
