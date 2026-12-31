"use client";

import {
  Award, BookOpen, Boxes, ChevronRight, Cpu, ExternalLink, Grid, Link2,
  Network, Quote, Scale, UsersRound, Waves, Workflow,
} from "lucide-react";
import Image from "next/image";
import type { MouseEvent } from "react";

import { Button } from "@/shared/ui/Button";
import {
  Dialog, DialogClose, DialogContent, DialogDescription, DialogFooter, DialogHeader,
  DialogTitle, DialogTrigger,
} from "@/shared/ui/Dialog";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/shared/ui/Tabs";

import {
  FULLMAG_BIBTEX,
  FULLMAG_CAPABILITY_MATRIX_URL,
  FULLMAG_CITATION,
  FULLMAG_CITATION_NOTE,
  FULLMAG_CITATION_TEXT,
  FULLMAG_COORDINATION,
  FULLMAG_DOCS_URL,
  FULLMAG_DOI_URL,
  FULLMAG_EXTENDED_AUTHORS,
  FULLMAG_EXTENDED_ENGINES,
  FULLMAG_FUNDING,
  FULLMAG_GRANT_INFO,
  FULLMAG_OVERVIEW,
  FULLMAG_PHYSICS_MODULES,
  FULLMAG_PIPELINE_STAGES,
  FULLMAG_PYTHON_API_URL,
  FULLMAG_REPOSITORY_URL,
  FULLMAG_TOOLCHAIN_BADGES,
} from "../model/aboutFullmag";
import { startScreenStore } from "../model/startScreenState";
import type { ComputeProbeState, RecentIndexState } from "../model/types";

import {
  BuildDetailsButton, BuildSummary, CopyText, DiagnosticsPanel, DownloadText, LicensePanel, type HomeBuildProps,
} from "./SettingsSection.application";
import { openAboutPage, openSettingsPage, useAboutPage, type AboutPage } from "./SettingsSection.navigation";

export interface AboutSectionProps extends HomeBuildProps {
  readonly compute: ComputeProbeState;
  readonly index: RecentIndexState;
}

const TAB_ITEMS = [
  ["overview", "Overview"], ["engines", "Solvers"], ["pipeline", "Pipeline"],
  ["physics", "Physics & studies"], ["authors", "Authors & funding"], ["citation", "Citation"],
  ["toolchain", "Toolchain"], ["license", "License"],
] as const satisfies readonly [AboutPage, string][];

const LINKS = [
  ["Source repository", FULLMAG_REPOSITORY_URL], ["Documentation", FULLMAG_DOCS_URL],
  ["Python API", FULLMAG_PYTHON_API_URL], ["Capability matrix", FULLMAG_CAPABILITY_MATRIX_URL],
  ["Zenodo DOI", FULLMAG_DOI_URL],
] as const;

const EXPLORE = [
  { title: "Explore the framework", items: [
    ["engines", "Numerical solvers", "Compare Cartesian grids and tetrahedral meshes.", Boxes],
    ["pipeline", "Execution pipeline", "Follow an editable model through to its results.", Workflow],
    ["physics", "Physics & studies", "Browse interactions, dynamics and spectral methods.", Waves],
  ] },
  { title: "Project information", items: [
    ["authors", "Authors & funding", "Meet the research team and funding partners.", UsersRound],
    ["toolchain", "Toolchain & diagnostics", "Inspect the reference stack and API snapshot.", Cpu],
    ["license", "License & attribution", "Read the GNU GPL and attribution notice.", Scale],
  ] },
] as const;

function ProjectLinks() {
  return (
    <Dialog>
      <DialogTrigger asChild>
        <Button size="sm" type="button" variant="ghost"><Link2 aria-hidden="true" size={15} />Project links</Button>
      </DialogTrigger>
      <DialogContent className="fm-home-dialog fm-prefs-link-dialog">
        <DialogHeader>
          <DialogTitle>Project links</DialogTitle>
          <DialogDescription>Open a resource in a new tab or copy its address.</DialogDescription>
        </DialogHeader>
        {LINKS.map(([name, url]) => (
          <div className="fm-prefs-link" key={url}>
            <a href={url} target="_blank" rel="noopener noreferrer">
              <strong>{name} <ExternalLink aria-hidden="true" size={13} /></strong>
              <span>{url}</span>
            </a>
            <CopyText title="Copy address" accessibleLabel={`Copy address for ${name}`} text={url} />
          </div>
        ))}
        <DialogFooter><DialogClose asChild><Button type="button">Close</Button></DialogClose></DialogFooter>
      </DialogContent>
    </Dialog>
  );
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

export function AboutSection({ compute, index, apiBuild, onBuildDetails }: AboutSectionProps) {
  const activeTab = useAboutPage();
  const select = (value: string) => {
    const tab = TAB_ITEMS.find(([key]) => key === value);
    if (tab) openAboutPage(tab[0]);
  };

  return (
    <div className="fm-prefs fm-prefs-about">
      <header className="fm-prefs-head">
        <h1>About FullMag</h1>
        <div className="fm-prefs-actions">
          <BuildDetailsButton onBuildDetails={onBuildDetails} />
          <ProjectLinks />
        </div>
      </header>
      <Tabs className="fm-prefs-stack" onValueChange={select} value={activeTab}>
        <label className="fm-prefs-mobile">
          Section
          <select aria-label="About section" value={activeTab} onChange={(event) => select(event.target.value)}>
            {TAB_ITEMS.map(([key, title]) => <option key={key} value={key}>{title}</option>)}
          </select>
        </label>
        <TabsList aria-label="About section categories" className="fm-prefs-tabs" presentation="line">
          {/* Explicitly choosing the active default page also gives it an address. */}
          {TAB_ITEMS.map(([key, title]) => (
            <TabsTrigger key={key} value={key} onClick={() => openAboutPage(key)}>
              {title}
            </TabsTrigger>
          ))}
        </TabsList>
        <TabsContent className="fm-prefs-stack" value="overview">
          <section className="fm-prefs-panel fm-prefs-hero">
            <div className="fm-prefs-stack">
              <div className="fm-prefs-actions"><strong>Control Room</strong><BuildSummary apiBuild={apiBuild} /></div>
              <h2>Micromagnetic simulations</h2>
              <p>{FULLMAG_OVERVIEW[0]}</p>
              <div className="fm-prefs-actions">
                <Button asChild size="sm" variant="primary">
                  <a href="/home/docs" onClick={(event) => {
                    if (!isPlainLeftClick(event)) return;
                    event.preventDefault();
                    startScreenStore.requestDocs("index.html");
                  }}>
                    <BookOpen aria-hidden="true" size={15} /> Documentation
                  </a>
                </Button>
                <Button size="sm" type="button" onClick={() => openAboutPage("citation")} variant="secondary">
                  <Quote aria-hidden="true" size={15} /> Cite FullMag
                </Button>
              </div>
            </div>
            <Image alt="" className="fm-prefs-ring" height={370} src="/brand/studies/ring.webp" unoptimized width={640} />
          </section>
          <div className="fm-prefs-pair">
            {EXPLORE.map(({ title, items }) => (
              <section className="fm-prefs-panel" key={title}>
                <h2>{title}</h2>
                {items.map(([page, label, description, Icon]) => (
                  <button className="fm-prefs-jump" key={page} onClick={() => openAboutPage(page)} type="button">
                    <Icon aria-hidden="true" size={19} />
                    <span><strong>{label}</strong><span>{description}</span></span>
                    <ChevronRight aria-hidden="true" size={16} />
                  </button>
                ))}
              </section>
            ))}
          </div>
        </TabsContent>
        {/* ── Numerical solvers (FDM vs FEM) ── */}
        <TabsContent className="fm-prefs-stack" value="engines">
          <section aria-labelledby="fm-about-engines-title" className="fm-start-section">
            <h2 className="fm-start-section__title" id="fm-about-engines-title">
              Numerical solvers
            </h2>
            <div className="fm-about-engines">
              {FULLMAG_EXTENDED_ENGINES.map((engine) => (
                <article
                  className={`fm-about-engine-card fm-about-engine-card--${engine.accent}`}
                  key={engine.id}
                >
                  <div className="fm-about-engine-card__head">
                    <span
                      className={`fm-start-badge ${engine.accent === "fem" ? "fm-start-badge--fem" : ""}`}
                    >
                      {engine.badge}
                    </span>
                    <span aria-hidden="true" className="fm-about-engine-card__glyph">
                      {engine.id === "fdm" ? <Grid size={20} /> : <Network size={20} />}
                    </span>
                  </div>
                  <Image
                    alt="" className="fm-prefs-solver" height={370}
                    src={engine.id === "fdm" ? "/brand/studies/umag-sp4.webp" : "/brand/studies/ring-mesh.webp"}
                    unoptimized width={640}
                  />
                  <div className="fm-about-engine-card__title-group">
                    <h3 className="fm-about-engine-card__title">{engine.title}</h3>
                    <p className="fm-about-engine-card__subtitle">{engine.subtitle}</p>
                  </div>

                  <div className="fm-about-engine-card__section">
                    <div className="fm-about-engine-card__label">Best Suited To</div>
                    <p className="fm-about-engine-card__value">{engine.bestFor}</p>
                  </div>

                  <dl className="fm-about-engine-card__specs">
                    <div className="fm-about-spec-row">
                      <dt>Discretization</dt>
                      <dd>{engine.discretization}</dd>
                    </div>
                    <div className="fm-about-spec-row">
                      <dt>Demagnetization</dt>
                      <dd>{engine.demagMethod}</dd>
                    </div>
                    <div className="fm-about-spec-row">
                      <dt>CPU Path</dt>
                      <dd>{engine.cpuPath}</dd>
                    </div>
                    <div className="fm-about-spec-row">
                      <dt>GPU Path</dt>
                      <dd>{engine.gpuPath}</dd>
                    </div>
                  </dl>

                  <div className="fm-about-engine-card__tags">
                    {engine.features.map((feat) => (
                      <span
                        className={`fm-start-badge ${engine.accent === "fem" ? "fm-start-badge--fem" : ""}`}
                        key={feat}
                      >
                        {feat}
                      </span>
                    ))}
                  </div>
                </article>
              ))}
            </div>
          </section>
          <section className="fm-prefs-panel fm-prefs-heading">
            <div><h2>Runtime availability</h2><p>Support depends on the study, solver and device.</p></div>
            <Button onClick={() => openSettingsPage("compute")} type="button" variant="secondary">Compute host</Button>
          </section>
        </TabsContent>

        {/* ── Execution Pipeline Workflow ── */}
        <TabsContent className="fm-prefs-stack" value="pipeline">
          <section aria-labelledby="fm-about-pipeline-title" className="fm-start-section">
            <div className="fm-about-pipeline">
              <div className="fm-about-pipeline__head">
                <div>
                  <h2 className="fm-about-pipeline__title" id="fm-about-pipeline-title">
                    Execution pipeline
                  </h2>
                  <p className="fm-about-note-meta">
                    Strict lowering from authoring to hardware lanes with full reproducibility and
                    zero silent fallback.
                  </p>
                </div>
                <Button asChild size="sm" variant="ghost">
                  <a href={FULLMAG_CAPABILITY_MATRIX_URL} rel="noopener noreferrer" target="_blank">
                    Capability Matrix <ChevronRight aria-hidden="true" size={14} />
                  </a>
                </Button>
              </div>

              <div className="fm-about-pipeline__steps">
                {FULLMAG_PIPELINE_STAGES.map((stage) => (
                  <article className="fm-about-step" key={stage.step}>
                    <div className="fm-about-step__top">
                      <span className="fm-about-step__num">{stage.step}</span>
                      <span className="fm-about-step__tag">{stage.tag}</span>
                    </div>
                    <h3 className="fm-about-step__title">{stage.title}</h3>
                    <div className="fm-about-step__subtitle">{stage.subtitle}</div>
                    <p className="fm-about-step__desc">{stage.desc}</p>
                  </article>
                ))}
              </div>
            </div>
          </section>
        </TabsContent>

        {/* ── Studies & Physics Scope ── */}
        <TabsContent className="fm-prefs-stack" value="physics">
          <section aria-labelledby="fm-about-physics-title" className="fm-start-section">
            <h2 className="fm-start-section__title" id="fm-about-physics-title">
              Physics &amp; studies
            </h2>
            <div className="fm-about-physics-grid">
              {FULLMAG_PHYSICS_MODULES.map((mod) => (
                <article className="fm-about-physics-card" key={mod.title}>
                  <div className="fm-about-physics-card__head">
                    <h3 className="fm-about-physics-card__title">{mod.title}</h3>
                    <span className="fm-start-badge">{mod.category}</span>
                  </div>
                  <p className="fm-about-physics-card__desc">{mod.description}</p>
                  <details>
                      <summary>Methods</summary>
                      <p className="fm-about-physics-card__scope">{mod.scope}</p>
                    </details>
                </article>
              ))}
            </div>
          </section>
        </TabsContent>

        {/* ── Scientific Authors & Leadership ── */}
        <TabsContent className="fm-prefs-stack" value="authors">
          <section aria-labelledby="fm-start-authors-title" className="fm-start-section">
            <h2 className="fm-start-section__title" id="fm-start-authors-title">
              Authors &amp; funding
            </h2>
            <div className="fm-about-authors">
              {FULLMAG_EXTENDED_AUTHORS.map((author) => (
                <article
                  className={`fm-about-author-card ${author.isLead ? "fm-about-author-card--lead" : ""}`}
                  key={author.name}
                >
                  <div className="fm-about-author-card__top">
                    <div aria-hidden="true" className="fm-about-author-avatar">
                      {author.initials}
                    </div>
                    <div className="fm-about-author-card__identity">
                      <h3 className="fm-about-author-name">{author.name}</h3>
                      <div className="fm-about-author-role">{author.role}</div>
                    </div>
                  </div>

                  <div className="fm-about-author-affil">
                    <div>
                      <strong>{author.institution}</strong>
                    </div>
                    <div className="fm-about-meta-xs">
                      {author.department}, {author.location}
                    </div>
                  </div>

                  {author.grantBadge && (
                    <div className="fm-about-block">
                      <span className="fm-start-badge fm-start-badge--fem">
                        ★ {author.grantBadge}
                      </span>
                    </div>
                  )}

                  <div className="fm-about-author-focus">
                    <strong>Focus:</strong> {author.focus}
                  </div>
                </article>
              ))}
            </div>

            <div className="fm-about-coordination-bar fm-about-section-gap">
              <Award aria-hidden="true" className="fm-about-icon--accent" size={18} />
              <span>
                Project coordination: <strong>{FULLMAG_COORDINATION}</strong>
              </span>
            </div>

                {/* ── European Union Horizon Europe MSCA Grant Banner ── */}
            <div className="fm-about-grant fm-about-section-gap">
              <div aria-hidden="true" className="fm-about-grant__eu-flag">
                <svg height="24" viewBox="0 0 48 34" width="36">
                  <rect fill="var(--fm-raised-bg)" height="34" width="48" />
                  <circle
                    cx="24"
                    cy="17"
                    fill="none"
                    r="10"
                    stroke="var(--fm-accent)"
                    strokeDasharray="1.5 3.7"
                    strokeWidth="2.5"
                  />
                </svg>
              </div>
              <div className="fm-about-grant__body">
                <h3 className="fm-about-grant__title">European Union Horizon Europe Funding</h3>
                <div className="fm-about-grant__call">
                  {FULLMAG_GRANT_INFO.scheme} · Call {FULLMAG_GRANT_INFO.call} · Grant No.{" "}
                  <strong>
                    {FULLMAG_GRANT_INFO.grantNumber} ({FULLMAG_GRANT_INFO.projectAcronym})
                  </strong>
                </div>
                <p className="fm-about-grant__text">{FULLMAG_FUNDING}</p>
              </div>
            </div>
          </section>
        </TabsContent>

        {/* ── Cite FullMag & BibTeX ── */}
        <TabsContent className="fm-prefs-stack" forceMount hidden={activeTab !== "citation"} value="citation">
          <section className="fm-prefs-panel">
            <div><h2>Cite FullMag</h2><p>{FULLMAG_CITATION_NOTE}.</p></div>
            <blockquote cite={FULLMAG_DOI_URL} className="fm-about-citation-quote">
              {FULLMAG_CITATION_TEXT}{" "}
              <a className="fm-start-link" href={FULLMAG_DOI_URL} rel="noopener noreferrer" target="_blank">{FULLMAG_DOI_URL}</a>
            </blockquote>
            <div className="fm-prefs-actions">
              <CopyText title="Copy citation" text={FULLMAG_CITATION} />
              <CopyText title="Copy DOI" text={FULLMAG_DOI_URL} />
              <BuildDetailsButton onBuildDetails={onBuildDetails} />
            </div>
          </section>
          <section className="fm-prefs-panel">
            <div className="fm-prefs-heading">
              <h2>BibTeX</h2>
              <div className="fm-prefs-actions">
                <CopyText title="Copy BibTeX" text={FULLMAG_BIBTEX} />
                <DownloadText title="Download BibTeX" name="FullMag.bib" text={FULLMAG_BIBTEX} />
              </div>
            </div>
            <pre aria-label="BibTeX citation" className="fm-prefs-code" role="region" tabIndex={0}>
              <code>{FULLMAG_BIBTEX}</code>
            </pre>
          </section>
        </TabsContent>
        <TabsContent className="fm-prefs-stack" value="toolchain">
          <section className="fm-prefs-panel">
            <div><h2>Reference toolchain</h2><p>Versions from the project overview. The running host may differ.</p></div>
            <div className="fm-prefs-tools">
              {([["core", "Core"], ["scientific", "Scientific libraries"], ["ui", "Control Room"]] as const).map(([category, label]) => (
                <div key={category}>
                  <h3>{label}</h3>
                  <dl>
                    {FULLMAG_TOOLCHAIN_BADGES.filter((badge) => badge.category === category).map((badge) => (
                      <div key={badge.name}><dt>{badge.name}</dt><dd>{badge.version}</dd></div>
                    ))}
                  </dl>
                </div>
              ))}
            </div>
          </section>
          <DiagnosticsPanel apiBuild={apiBuild} compute={compute} index={index} onBuildDetails={onBuildDetails} />
        </TabsContent>
        <TabsContent className="fm-prefs-stack" forceMount hidden={activeTab !== "license"} value="license">
          <LicensePanel />
        </TabsContent>
      </Tabs>
    </div>
  );
}
