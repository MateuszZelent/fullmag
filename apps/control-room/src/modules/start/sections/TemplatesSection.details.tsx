"use client";

import { ArrowLeft, BookOpen, CircleHelp, CodeXml, Copy, Cpu, Download, FilePlus2, Star } from "lucide-react";
import { useState } from "react";

import { Button } from "@/shared/ui/Button";
import {
  Dialog, DialogClose, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle, DialogTrigger,
} from "@/shared/ui/Dialog";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";
import { toast } from "@/shared/ui/toastStore";

import { copyScript, saveScriptFile } from "../model/scriptExport";
import { createScriptFromTemplate, templateCreateState, type ScriptSaver } from "../model/scriptOpen";
import { buildTemplateProjectSource, projectCreateState, type ProjectCreator } from "../model/scriptProject";
import { startScreenStore } from "../model/startScreenState";
import {
  CPU_REFERENCE_THREADS, estimateFor, templateScript, templateScriptFileName, templateVariant, type StudyTemplate,
} from "../model/templates";
import type { ComputeProbeState, SolverKind } from "../model/types";
import { CreateProjectAction } from "../ui/CreateProjectAction";
import { guideRoute } from "./DocsSection.model";
import { LibraryHeader, LibraryIconButton, StudyModel, StudyScript } from "./LibraryStudy";
import { libraryPreferences } from "./libraryPreferences";
import { openSettingsPage } from "./SettingsSection.navigation";
import { studyCaption } from "./TemplatesSection.model";

export function FavoriteStudy({ study, saved }: { readonly study: StudyTemplate; readonly saved: boolean }) {
  return (
    <LibraryIconButton
      className="fm-library-star"
      icon={Star}
      label={saved ? `Remove ${study.name} from favorites` : `Favorite ${study.name}`}
      onClick={() => {
        libraryPreferences.toggle("favorites", study.id);
        toast.info(saved ? "Removed from favorites" : "Added to favorites");
      }}
      pressed={saved}
    />
  );
}

export function EstimateHelp({ label = "How estimates work" }: { readonly label?: string }) {
  return (
    <Dialog>
      <DialogTrigger asChild>
        <Button type="button" variant="ghost">
          <CircleHelp aria-hidden="true" data-icon="inline-start" size={16} />{label}
        </Button>
      </DialogTrigger>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>Reference estimates</DialogTitle>
          <DialogDescription>
            Use these figures to compare the example studies. The mesh, settings and device affect runtime and memory use.
          </DialogDescription>
        </DialogHeader>
        <div className="fm-dialog__body fm-library-stack">
          <dl className="fm-library-facts">
            <div><dt>GPU</dt><dd>NVIDIA RTX 4090</dd></div>
            <div><dt>VRAM</dt><dd>24 GB</dd></div>
            <div><dt>CPU</dt><dd>{CPU_REFERENCE_THREADS} threads</dd></div>
          </dl>
          <p>
            Cards use host estimates when a matching solver and hardware reading are available.
            Shortest first always compares reference GPU times. The runtime checks availability separately.
          </p>
        </div>
        <DialogFooter>
          <DialogClose asChild>
            <Button onClick={() => openSettingsPage("compute")} type="button">
              <Cpu aria-hidden="true" data-icon="inline-start" size={16} />Compute environment
            </Button>
          </DialogClose>
          <DialogClose asChild><Button type="button" variant="primary">Done</Button></DialogClose>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

export interface TemplatesSectionProps {
  readonly compute: ComputeProbeState;
  readonly scriptSaver?: ScriptSaver | null;
  readonly projectCreator?: ProjectCreator | null;
}

function referenceDuration(minutes: number) {
  return minutes < 90 ? `~${minutes} min` : `~${Number((minutes / 60).toFixed(1))} h`;
}

export function StudyDetails({
  study, saved, compute, scriptSaver = null, projectCreator = null, initialSolver, onBack,
}: TemplatesSectionProps & {
  readonly study: StudyTemplate;
  readonly saved: boolean;
  readonly initialSolver?: SolverKind;
  readonly onBack: () => void;
}) {
  const [solver, setSolver] = useState<SolverKind>(initialSolver ?? study.solver);
  const [view, setView] = useState<"overview" | "python">("overview");
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  const variant = templateVariant(study, solver);
  const script = templateScript(study, solver);
  const fileName = templateScriptFileName(study, solver);
  const create = templateCreateState(study, scriptSaver, solver);
  const source = buildTemplateProjectSource(study, solver);
  const project = projectCreateState(source, projectCreator);
  const estimate = estimateFor(study, compute, solver);

  async function createScript() {
    setFailure(null);
    setBusy(true);
    try {
      setFailure(await createScriptFromTemplate(study, scriptSaver, solver));
    } catch (error) {
      setFailure(error instanceof Error ? error.message : String(error));
    } finally {
      setBusy(false);
    }
  }

  return (
    <>
      <Button className="fm-library-back" onClick={onBack} size="sm" type="button" variant="ghost">
        <ArrowLeft aria-hidden="true" data-icon="inline-start" size={15} />All templates
      </Button>
      <LibraryHeader description={studyCaption(study)} title={study.name}>
        <Button
          disabled={!script}
          onClick={() => {
            if (script && saveScriptFile(fileName, script)) toast.success(`Prepared ${fileName}`);
            else toast.error("Saving a file is not available here.");
          }}
          type="button"
        >
          <Download aria-hidden="true" data-icon="inline-start" size={16} />Save .py
        </Button>
        <CreateProjectAction
          compute={compute}
          creator={projectCreator}
          disabled={busy}
          initialSolver={solver}
          label="Use template"
          source={source}
          template={study}
        />
      </LibraryHeader>
      <div className="fm-library-detail">
        <section aria-label="Study setup" className="fm-library-panel fm-library-insight">
          <StudyModel className="fm-library-model--large" showSolver solver={solver} study={study} />
          <FavoriteStudy saved={saved} study={study} />
          <div className="fm-library-stack fm-library-pad">
            <h2>Study setup</h2>
            <div className="fm-library-solver-row">
              <span className="fm-library-hint">Discretization</span>
              <SegmentedControl
                aria-label="Study discretization"
                onValueChange={(nextSolver) => {
                  setSolver(nextSolver);
                  startScreenStore.setSelectedTemplate(study.id, nextSolver);
                }}
                options={[
                  { label: "FDM", value: "FDM" },
                  { label: "FEM", value: "FEM" },
                ]}
                value={solver}
              />
              <p className="fm-library-hint">
                {variant.note}
                {solver === study.solver ? " (Recommended)" : ""}
              </p>
            </div>
            <dl className="fm-library-facts">
              {variant.model.map(({ label, value }) => (
                <div key={label}><dt>{label}</dt><dd>{value}</dd></div>
              ))}
              {script?.includes('study.device("auto", precision="double")') && (
                <>
                  <div><dt>Device policy</dt><dd>Auto</dd></div>
                  <div><dt>Precision</dt><dd>Double · f64</dd></div>
                </>
              )}
            </dl>
            <h3 className="fm-library-rule">Reference estimates</h3>
            <dl className="fm-library-facts">
              <div><dt>RTX 4090</dt><dd>{referenceDuration(variant.estimate.gpuMinutes)}</dd></div>
              <div><dt>GPU memory</dt><dd>{variant.estimate.vramGb} GB</dd></div>
              <div><dt>CPU · {CPU_REFERENCE_THREADS} threads</dt><dd>{referenceDuration(variant.estimate.cpuMinutes)}</dd></div>
            </dl>
            <div className="fm-library-hint">
              {estimate.basis !== "reference" && <strong>{estimate.text} · </strong>}{estimate.note}
            </div>
            <EstimateHelp label="Estimate details" />
          </div>
        </section>
        <section className="fm-library-panel" aria-label="Template details">
          <div className="fm-library-between fm-library-codebar">
            <SegmentedControl
              aria-label="Template preview"
              onValueChange={setView}
              options={[{ label: "Overview", value: "overview" }, { label: "Python", value: "python", disabled: !script }]}
              value={view}
            />
            <Button
              disabled={!script}
              onClick={async () => {
                if (script && await copyScript(script)) toast.success("Script copied");
                else toast.error("The clipboard is not available here.");
              }}
              size="sm"
              type="button"
              variant="ghost"
            >
              <Copy aria-hidden="true" data-icon="inline-start" size={15} />Copy script
            </Button>
          </div>
          {view === "python" ? <StudyScript full solver={solver} study={study} /> : (
            <div className="fm-library-stack fm-library-pad">
              <h2>About this study</h2>
              <p>{study.description}</p>
              <div className="fm-library-note">
                <BookOpen aria-hidden="true" size={18} /><span>{study.reference}</span>
              </div>
              {script && (
                <>
                  <h3>Python preview ({solver})</h3>
                  <StudyScript solver={solver} study={study} />
                </>
              )}
              <div className="fm-library-row">
                {script && (
                  <Button onClick={() => setView("python")} type="button">
                    <CodeXml aria-hidden="true" data-icon="inline-start" size={16} />View full script
                  </Button>
                )}
                <Button onClick={() => startScreenStore.requestDocs(guideRoute({ page: study.docsPage, id: study.id }))} type="button" variant="ghost">
                  <BookOpen aria-hidden="true" data-icon="inline-start" size={16} />Read documentation
                </Button>
              </div>
            </div>
          )}
          <div className="fm-library-pad fm-library-stack fm-library-rule">
            <p className="fm-library-hint">
              {project.available ? "Use template lets you choose FDM or FEM, project folder and file locations before authorizing Python execution." : project.reason}
              {script && <> Save a copy of <code>{fileName}</code> to edit it without running it.</>}
            </p>
            <div className="fm-library-row">
              <Button
                disabled={!create.available || busy}
                disabledReason={create.reason}
                onClick={() => void createScript()}
                size="sm"
                type="button"
              >
                <FilePlus2 aria-hidden="true" data-icon="inline-start" size={16} />
                {busy ? "Waiting for the Save dialog…" : "Create script from template…"}
              </Button>
            </div>
            {create.reason && <p className="fm-library-hint">{create.reason}</p>}
            {failure && <p className="fm-start-notice fm-start-notice--warning" role="alert">{failure}</p>}
          </div>
        </section>
      </div>
    </>
  );
}
