"use client";

import {
  BookOpen, Bug, Code2, Compass, Copy, ExternalLink, GraduationCap, History, Play, RotateCcw, ShieldCheck,
  type LucideIcon,
} from "lucide-react";
import { useEffect, useRef, useState, type MouseEvent } from "react";

import { usePlatformBuildIdentity } from "@/kernel/resources/usePlatformBuildIdentity";
import {
  AlertDialog, AlertDialogAction, AlertDialogCancel, AlertDialogContent, AlertDialogDescription,
  AlertDialogFooter, AlertDialogHeader, AlertDialogTitle, AlertDialogTrigger,
} from "@/shared/ui/AlertDialog";
import { Button } from "@/shared/ui/Button";
import {
  Dialog, DialogClose, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle, DialogTrigger,
} from "@/shared/ui/Dialog";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";
import { toast } from "@/shared/ui/toastStore";

import { copyScript } from "../model/scriptExport";
import type { ProjectCreator } from "../model/scriptProject";
import { startScreenStore } from "../model/startScreenState";
import type { ComputeProbeState, SolverKind } from "../model/types";
import { completedSteps, LESSONS, type Lesson } from "./LearnSection.lessons";
import { LessonView } from "./LearnSection.lessonView";
import { LEARN_RESOURCES, type LearnResourceDomain } from "./LearnSection.model";
import { ShortcutDialog } from "./LearnSection.shortcuts";
import { libraryPreferences, useLibraryPreferences } from "./libraryPreferences";
import { LibraryHeader, StudyModel, studyById } from "./LibraryStudy";

const DOMAIN_ICONS: Readonly<Record<LearnResourceDomain, LucideIcon>> = {
  definition: BookOpen,
  study: Compass,
  physics: Code2,
  mesh: ShieldCheck,
  visualization: History,
  geometry: Bug,
};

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

function ReportIssueActions({ href }: { readonly href: string }) {
  const { data } = usePlatformBuildIdentity();
  const build = [
    data?.gitCommit && `Commit ${data.gitCommit}`,
    data?.builtAtUtc && `Built ${data.builtAtUtc}`,
    data?.sourceSnapshot && `Source snapshot ${data.sourceSnapshot}`,
    data?.worktreeState && `Worktree ${data.worktreeState}`,
  ].filter(Boolean).join("\n");
  return (
    <DialogFooter>
      <DialogClose asChild><Button type="button" variant="ghost">Close</Button></DialogClose>
      <Button
        disabled={!build}
        title={build ? undefined : "Build information unavailable"}
        onClick={async () => {
          if (await copyScript(build)) toast.success("Build information copied");
          else toast.error("Clipboard unavailable");
        }}
        type="button"
      >
        <Copy aria-hidden="true" data-icon="inline-start" size={15} />Copy build
      </Button>
      <Button asChild variant="primary">
        <a href={href} rel="noopener noreferrer" target="_blank">
          Open tracker <ExternalLink aria-hidden="true" data-icon="inline-end" size={15} />
        </a>
      </Button>
    </DialogFooter>
  );
}

function Resources() {
  return (
    <nav aria-label="Resources" className="fm-library-panel fm-library-resources">
      {LEARN_RESOURCES.map(({ title, href, domain, page, description }) => {
        const Icon = DOMAIN_ICONS[domain];
        if (page) return (
          <a
            data-domain={domain}
            href={docsDeepLinkHref(page)}
            key={title}
            onClick={(event) => {
              if (!isPlainLeftClick(event)) return;
              event.preventDefault();
              startScreenStore.requestDocs(page);
            }}
            title={description}
          >
            <Icon aria-hidden="true" size={17} />{title}
          </a>
        );
        if (!href) return null;
        return (
          <Dialog key={title}>
            <DialogTrigger asChild>
              <button data-domain={domain} title={description} type="button">
                <Icon aria-hidden="true" data-icon="inline-start" size={17} />{title}
              </button>
            </DialogTrigger>
            <DialogContent>
              <DialogHeader>
                <DialogTitle>Report an issue</DialogTitle>
                <DialogDescription>
                  Include the build, steps to reproduce, expected behavior and actual result.
                  Remove identifying data from screenshots and logs before submitting them to the tracker.
                </DialogDescription>
              </DialogHeader>
              <ReportIssueActions href={href} />
            </DialogContent>
          </Dialog>
        );
      })}
    </nav>
  );
}

const lessonFilters = [
  { label: "All", value: "all" }, { label: "In progress", value: "in-progress" }, { label: "Completed", value: "completed" },
] as const;

const solverModes = [
  { label: "Default", value: "all" }, { label: "FDM", value: "FDM" }, { label: "FEM", value: "FEM" },
] as const;

const cardSolverOptions = [
  { label: "FDM", value: "FDM" }, { label: "FEM", value: "FEM" },
] as const;

export interface LearnSectionProps {
  readonly compute?: ComputeProbeState;
  readonly projectCreator?: ProjectCreator | null;
}

export function LearnSection({ compute = null, projectCreator = null }: LearnSectionProps = {}) {
  const { progress } = useLibraryPreferences();
  const [filter, setFilter] = useState<(typeof lessonFilters)[number]["value"]>("all");
  const [solverMode, setSolverMode] = useState<(typeof solverModes)[number]["value"]>("all");
  const [lessonSolvers, setLessonSolvers] = useState<Readonly<Record<string, SolverKind>>>({});
  const [current, setCurrent] = useState<{ readonly lesson: Lesson; readonly solver: SolverKind } | null>(null);
  const lastTrigger = useRef<string | null>(null);
  const lead = useRef<HTMLButtonElement>(null);
  const done = (lesson: Lesson) => completedSteps(lesson, progress) === lesson.steps.length;
  const started = (lesson: Lesson) => completedSteps(lesson, progress) > 0 && !done(lesson);
  const next = LESSONS.find(started) ?? LESSONS.find((lesson) => !done(lesson)) ?? LESSONS[0];
  const nextStudy = studyById(next.studyId);
  const count = LESSONS.filter(done).length;
  const visible = LESSONS.filter((lesson) =>
    filter === "all" || (filter === "completed" ? done(lesson) : started(lesson)),
  );
  const globalSolver: SolverKind | null = solverMode === "all" ? null : solverMode;

  function solverFor(lesson: Lesson): SolverKind {
    const study = studyById(lesson.studyId);
    return lessonSolvers[lesson.id] ?? globalSolver ?? study?.solver ?? "FDM";
  }

  function open(lesson: Lesson, trigger: HTMLButtonElement, solver: SolverKind) {
    lastTrigger.current = trigger.id;
    setCurrent({ lesson, solver });
  }

  useEffect(() => {
    if (!current && lastTrigger.current) {
      (document.getElementById(lastTrigger.current) ?? lead.current)?.focus();
      lastTrigger.current = null;
    }
  }, [current]);

  if (current) {
    return (
      <div className="fm-library">
        <LessonView
          compute={compute}
          initialSolver={current.solver}
          lesson={current.lesson}
          onClose={() => setCurrent(null)}
          projectCreator={projectCreator}
        />
      </div>
    );
  }

  const nextSolver = solverFor(next);

  return (
    <div className="fm-library">
      <LibraryHeader description="Guided FDM and FEM studies and reference material." title="Learn">
        <ShortcutDialog />
        <Button onClick={() => startScreenStore.requestDocs()} type="button" variant="primary">
          <BookOpen aria-hidden="true" data-icon="inline-start" size={16} />Documentation
        </Button>
      </LibraryHeader>
      <section className="fm-library-panel fm-library-lead">
        <div className="fm-library-stack">
          <div className="fm-library-row fm-library-lead__label">
            <GraduationCap aria-hidden="true" size={20} />
            {count === LESSONS.length ? "Course complete" : started(next) ? "Continue learning" : "First steps"}
          </div>
          <h2>{next.title}</h2>
          <p>{next.summary}</p>
          <div className="fm-library-row">
            <Button id="fm-library-next-lesson" onClick={(event) => open(next, event.currentTarget, nextSolver)} ref={lead} type="button" variant="primary">
              <Play aria-hidden="true" data-icon="inline-start" size={15} />
              {started(next) ? "Continue lesson" : done(next) ? "Review lesson" : "Start lesson"}
            </Button>
            <SegmentedControl
              aria-label={`Discretization for ${next.title}`}
              onValueChange={(nextValue) =>
                setLessonSolvers((prev) => ({ ...prev, [next.id]: nextValue }))
              }
              options={cardSolverOptions}
              value={nextSolver}
            />
            <span className="fm-library-hint">{next.steps.length} steps · {next.minutes} min</span>
          </div>
        </div>
        {nextStudy && <StudyModel className="fm-library-model--lead" key={nextStudy.id} showSolver solver={nextSolver} study={nextStudy} />}
      </section>

      <div className="fm-library-between fm-library-sub">
        <h2>Learning path <span className="fm-library-hint">{count} of {LESSONS.length} complete</span></h2>
        <div className="fm-library-row">
          <SegmentedControl
            aria-label="Lesson discretization mode"
            onValueChange={(nextMode) => {
              setSolverMode(nextMode);
              setLessonSolvers({});
            }}
            options={solverModes}
            value={solverMode}
          />
          <SegmentedControl aria-label="Filter lessons" className="auto-cols-auto" options={lessonFilters} onValueChange={setFilter} value={filter} />
        </div>
      </div>
      <div className="fm-library-lessons">
        {visible.map((lesson) => {
          const study = studyById(lesson.studyId);
          const completed = completedSteps(lesson, progress);
          const activeSolver = solverFor(lesson);
          return (
            <article className="fm-library-panel fm-library-lesson" key={lesson.id}>
              {study && <StudyModel className="fm-library-model--thumb" showSolver solver={activeSolver} study={study} />}
              <div className="fm-library-stack">
                <div className="fm-library-between fm-library-lesson__meta">
                  <span className="fm-library-hint">{lesson.level} · {lesson.minutes} min</span>
                  <SegmentedControl
                    aria-label={`Discretization for ${lesson.title}`}
                    className="fm-library-card__solver-control"
                    onValueChange={(nextValue) =>
                      setLessonSolvers((prev) => ({ ...prev, [lesson.id]: nextValue }))
                    }
                    options={cardSolverOptions}
                    value={activeSolver}
                  />
                </div>
                <h3>
                  <button
                    className="fm-library-target"
                    id={`fm-library-lesson-${lesson.id}`}
                    onClick={(event) => open(lesson, event.currentTarget, activeSolver)}
                    type="button"
                  >{lesson.title}</button>
                </h3>
                <p>{lesson.summary}</p>
                <div className="fm-library-row">
                  <progress aria-label={`${lesson.title} progress`} max={lesson.steps.length} value={completed} />
                  <span className="fm-library-hint">{done(lesson) ? "Complete" : `${completed} / ${lesson.steps.length}`}</span>
                </div>
              </div>
            </article>
          );
        })}
        {!visible.length && (
          <div className="fm-library-empty fm-library-panel">
            <p>There are no lessons in this filter.</p>
            <Button type="button" onClick={() => setFilter("all")}>Show all lessons</Button>
          </div>
        )}
      </div>

      <div className="fm-library-between fm-library-sub">
        <h2>Resources</h2>
        <AlertDialog>
          <AlertDialogTrigger asChild>
            <Button size="sm" type="button" variant="ghost">
              <RotateCcw aria-hidden="true" data-icon="inline-start" size={15} />Reset progress
            </Button>
          </AlertDialogTrigger>
          <AlertDialogContent>
            <AlertDialogHeader>
              <AlertDialogTitle>Reset lesson progress?</AlertDialogTitle>
              <AlertDialogDescription>
                This clears completed steps for all {LESSONS.length} lessons in this browser.
                Your saved templates and projects stay unchanged.
              </AlertDialogDescription>
            </AlertDialogHeader>
            <AlertDialogFooter>
              <AlertDialogCancel>Cancel</AlertDialogCancel>
              <AlertDialogAction variant="danger" onClick={() => {
                libraryPreferences.update({ progress: {} });
                setFilter("all");
                toast.success("Lesson progress reset");
              }}>Reset progress</AlertDialogAction>
            </AlertDialogFooter>
          </AlertDialogContent>
        </AlertDialog>
      </div>
      <Resources />
    </div>
  );
}
