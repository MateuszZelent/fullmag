"use client";

import { ArrowLeft, ArrowRight, BadgeCheck, Circle, CircleCheck, CircleX, LayoutGrid, Lock } from "lucide-react";
import { useEffect, useRef, useState } from "react";

import { Button } from "@/shared/ui/Button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/shared/ui/Dialog";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";

import { buildTemplateProjectSource, type ProjectCreator } from "../model/scriptProject";
import { templateScriptFileName } from "../model/templates";
import type { ComputeProbeState, SolverKind } from "../model/types";
import { CreateProjectAction } from "../ui/CreateProjectAction";
import { libraryPreferences, useLibraryPreferences } from "./libraryPreferences";
import { completedSteps, resolveLessonStep, type Lesson } from "./LearnSection.lessons";
import { inspectStudy, LibraryHeader, StudyModel, studyById } from "./LibraryStudy";

const SOLVER_OPTIONS = [
  { label: "FDM", value: "FDM" },
  { label: "FEM", value: "FEM" },
] as const;

export function LessonView({
  lesson,
  initialSolver,
  compute = null,
  projectCreator = null,
  onClose,
}: {
  readonly lesson: Lesson;
  readonly initialSolver?: SolverKind;
  readonly compute?: ComputeProbeState;
  readonly projectCreator?: ProjectCreator | null;
  readonly onClose: () => void;
}) {
  const { progress } = useLibraryPreferences();
  const completed = completedSteps(lesson, progress);
  const study = studyById(lesson.studyId);
  const [solver, setSolver] = useState<SolverKind>(initialSolver ?? study?.solver ?? "FDM");
  const max = lesson.steps.length;
  const [current, setCurrent] = useState(completed === max ? 0 : completed);
  const [answer, setAnswer] = useState<string | null>(null);
  const [finished, setFinished] = useState(false);
  const title = useRef<HTMLHeadingElement>(null);
  const index = Math.min(current, completed);
  const step = resolveLessonStep(lesson.steps[index], solver);
  const correct = answer === step.correct;
  const goTo = (next: number) => {
    setCurrent(next);
    setAnswer(null);
  };

  useEffect(() => {
    title.current?.focus({ preventScroll: true });
    title.current?.scrollIntoView?.({ block: "nearest" });
  }, [index]);

  const advance = () => {
    if (completed <= index && !correct) return;
    if (index >= completed) libraryPreferences.update({ progress: { ...progress, [lesson.id]: index + 1 } });
    if (index + 1 < max) goTo(index + 1);
    else setFinished(true);
  };

  return (
    <>
      <Button className="fm-library-back" onClick={onClose} size="sm" type="button" variant="ghost">
        <ArrowLeft aria-hidden="true" data-icon="inline-start" size={15} />All lessons
      </Button>
      <LibraryHeader description={`${lesson.level} · ${lesson.minutes} min · FDM & FEM`} title={lesson.title}>
        <SegmentedControl
          aria-label="Lesson discretization"
          onValueChange={(nextSolver) => {
            setSolver(nextSolver);
            setAnswer(null);
          }}
          options={SOLVER_OPTIONS}
          value={solver}
        />
        {study && (
          <Button onClick={() => inspectStudy(study.id, solver)} type="button">
            <LayoutGrid aria-hidden="true" data-icon="inline-start" size={16} />Study template
          </Button>
        )}
        {study && projectCreator ? (
          <CreateProjectAction
            compute={compute}
            creator={projectCreator}
            initialSolver={solver}
            label="Use template"
            source={buildTemplateProjectSource(study, solver)}
            template={study}
          />
        ) : null}
      </LibraryHeader>
      <div className="fm-library-detail">
        <nav className="fm-library-panel fm-library-stack fm-library-pad fm-library-steps" aria-label="Lesson steps">
          <div className="fm-library-between">
            <h2>Lesson outline</h2><span className="fm-library-hint">{completed} / {max}</span>
          </div>
          <progress aria-label="Lesson progress" max={max} value={completed} />
          {lesson.steps.map((item, i) => {
            const Icon = i < completed ? CircleCheck : i > completed ? Lock : Circle;
            return (
              <button
                aria-current={i === index ? "step" : undefined}
                disabled={i > completed}
                key={item.title}
                onClick={() => goTo(i)}
                type="button"
              >
                <Icon aria-hidden="true" data-icon="inline-start" size={16} />
                {item.title}
                {i < completed && <span className="fm-start-visually-hidden"> (completed)</span>}
              </button>
            );
          })}
        </nav>
        <section className="fm-library-panel">
          {study && <StudyModel className="fm-library-model--lesson" showSolver solver={solver} study={study} />}
          <div className="fm-library-stack fm-library-pad">
            <div className="fm-library-note" data-solver={solver}>
              <span>
                <strong>{solver} mode:</strong> {lesson.solverNotes[solver]}
                {study ? <> (<code>{templateScriptFileName(study, solver)}</code>)</> : null}
              </span>
            </div>
            <span className="fm-library-hint">Step {index + 1} of {max}</span>
            <h2 ref={title} tabIndex={-1}>{step.title}</h2>
            <p>{step.body}</p>
            <h3 className="fm-library-rule">{step.question}</h3>
            <div className="fm-library-row" role="group" aria-label={step.question}>
              {step.choices.map((choice) => {
                const Icon = correct ? CircleCheck : CircleX;
                return (
                  <Button
                    aria-pressed={choice === answer}
                    key={choice}
                    onClick={() => setAnswer(choice)}
                    type="button"
                  >
                    {choice === answer && <Icon aria-hidden="true" data-icon="inline-start" size={15} />}{choice}
                  </Button>
                );
              })}
            </div>
            <div role="status">
              {answer && (
                <div className="fm-library-note" data-answer={correct ? "correct" : "incorrect"}>
                  {correct ? "Correct. " + step.explanation : "Try again. " + step.body}
                </div>
              )}
            </div>
            <div className="fm-library-between">
              <Button onClick={() => index ? goTo(index - 1) : onClose()} type="button" variant="ghost">
                <ArrowLeft aria-hidden="true" data-icon="inline-start" size={16} />Back
              </Button>
              <Button disabled={!correct && completed <= index} onClick={advance} type="button" variant="primary">
                {index + 1 === max ? "Finish lesson" : "Next step"}
                <ArrowRight aria-hidden="true" data-icon="inline-end" size={16} />
              </Button>
            </div>
          </div>
        </section>
      </div>
      <Dialog open={finished} onOpenChange={setFinished}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle><BadgeCheck aria-hidden="true" size={22} /> Lesson complete</DialogTitle>
            <DialogDescription>You completed all {max} steps of {lesson.title} ({solver}). Open the example or choose another lesson.</DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <Button onClick={onClose} type="button">Back to Learn</Button>
            {study && <Button onClick={() => inspectStudy(study.id, solver)} type="button" variant="primary">Open template ({solver})</Button>}
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </>
  );
}
