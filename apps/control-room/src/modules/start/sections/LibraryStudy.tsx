"use client";

import Image from "next/image";
import { useState, type ReactNode } from "react";
import { type LucideIcon } from "lucide-react";

import { Button } from "@/shared/ui/Button";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/shared/ui/Tooltip";

import { startScreenStore } from "../model/startScreenState";
import { STUDY_TEMPLATES, templateScript, type StudyTemplate } from "../model/templates";
import type { SolverKind } from "../model/types";
import { SolverBadge } from "../ui/SolverBadge";
import { TemplateArtwork } from "./TemplateArtwork";

export function inspectStudy(id: string, solver?: SolverKind) {
  startScreenStore.setSelectedTemplate(id, solver ?? null);
  startScreenStore.setSection("templates");
}

export function studyById(id: string) {
  return STUDY_TEMPLATES.find((study) => study.id === id);
}

export function StudyModel({
  study, solver, showSolver = false, className = "",
}: {
  readonly study: StudyTemplate;
  readonly solver?: SolverKind;
  readonly showSolver?: boolean;
  readonly className?: string;
}) {
  const [unavailable, setUnavailable] = useState(false);
  const activeSolver = solver ?? study.solver;
  return (
    <div className={`fm-library-model ${className}`}>
      {unavailable ? (
        <TemplateArtwork solver={activeSolver} templateId={study.id} />
      ) : (
        <Image
          alt=""
          draggable={false}
          height={370}
          loading={className === "fm-library-model--thumb" || !className ? "lazy" : "eager"}
          onError={() => setUnavailable(true)}
          src={`/brand/studies/${study.id}.webp`}
          unoptimized
          width={640}
        />
      )}
      {showSolver && <SolverBadge solver={activeSolver} />}
    </div>
  );
}

export function LibraryHeader({
  title, description, children,
}: {
  readonly title: string;
  readonly description?: string;
  readonly children?: ReactNode;
}) {
  return (
    <header className="fm-library-head">
      <div>
        <h1>{title}</h1>
        {description && <p>{description}</p>}
      </div>
      {children && <div className="fm-library-row">{children}</div>}
    </header>
  );
}

export function LibraryIconButton({
  label, pressed, icon: Icon, onClick, className,
}: {
  readonly label: string;
  readonly pressed?: boolean;
  readonly icon: LucideIcon;
  readonly onClick: () => void;
  readonly className?: string;
}) {
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <Button
          aria-label={label}
          aria-pressed={pressed}
          className={className}
          onClick={onClick}
          size="icon"
          type="button"
          variant="ghost"
        >
          <Icon aria-hidden="true" data-icon="inline-start" size={16} />
        </Button>
      </TooltipTrigger>
      <TooltipContent>{label}</TooltipContent>
    </Tooltip>
  );
}

// Preserve the canonical text, including indentation and newlines, when selecting code.
export function StudyScript({
  study, solver, full = false,
}: {
  readonly study: StudyTemplate;
  readonly solver?: SolverKind;
  readonly full?: boolean;
}) {
  const source = templateScript(study, solver ?? study.solver);
  if (!source) return null;
  const lines = source.split("\n");
  const visible = full ? lines : lines.filter((line) => /^study(?: =|\.(?:engine|device|mode)\()/.test(line));
  return (
    <pre
      aria-label={full ? "Full Python script" : "Python example"}
      className="fm-library-code"
      role="region"
      tabIndex={0}
    >
      <code>{visible.map((line, index) => (
        <span className="fm-library-code__line" key={index}>
          {line.split(/(#[^\n]*|"[^"]*"|\b(?:import|as|from|for|in|def|True|False|return|None)\b)/g)
            .map((part, i) => i % 2 === 0 ? part
              : part.startsWith("#") || part.startsWith('"') ? <em key={i}>{part}</em> : <b key={i}>{part}</b>)}
          {index < visible.length - 1 ? "\n" : null}
        </span>
      ))}</code>
    </pre>
  );
}
