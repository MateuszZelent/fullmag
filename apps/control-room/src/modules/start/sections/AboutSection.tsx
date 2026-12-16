"use client";

import {
  Award,
  BookOpen,
  Check,
  ChevronRight,
  Code2,
  Copy,
  Cpu,
  ExternalLink,
  Globe,
  Grid,
  Layers,
  Network,
  ShieldCheck,
} from "lucide-react";
import { useEffect, useState, type MouseEvent } from "react";

import { Button } from "@/shared/ui/Button";
import { Tabs, TabsList, TabsTrigger } from "@/shared/ui/Tabs";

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
  FULLMAG_KEY_PILLARS,
  FULLMAG_LICENSE,
  FULLMAG_LICENSE_URL,
  FULLMAG_NOTICE_URL,
  FULLMAG_OVERVIEW,
  FULLMAG_PHYSICS_MODULES,
  FULLMAG_PIPELINE_STAGES,
  FULLMAG_REPOSITORY_URL,
  FULLMAG_TAGLINE,
  FULLMAG_TOOLCHAIN_BADGES,
} from "../model/aboutFullmag";
import { readBuildInfo, type BuildInfo } from "../model/buildInfo";
import { buildDiagnostics } from "../model/diagnostics";
import { startScreenStore } from "../model/startScreenState";
import type { ComputeProbeState, RecentIndexState } from "../model/types";
import { useDesktopInvoke } from "../model/useDesktopInvoke";

export interface AboutSectionProps {
  readonly compute: ComputeProbeState;
  readonly index: RecentIndexState;
}

type AboutTabId =
  | "all"
  | "engines"
  | "pipeline"
  | "physics"
  | "authors"
  | "citation"
  | "toolchain";

const TAB_ITEMS: readonly { readonly id: AboutTabId; readonly label: string }[] = [
  { id: "all", label: "Overview" },
  { id: "engines", label: "Solvers (FDM / FEM)" },
  { id: "pipeline", label: "Pipeline" },
  { id: "physics", label: "Physics & Studies" },
  { id: "authors", label: "Authors & Grant" },
  { id: "citation", label: "Cite FullMag" },
  { id: "toolchain", label: "Toolchain" },
];

function isAboutTabId(value: string): value is AboutTabId {
  return TAB_ITEMS.some((item) => item.id === value);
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

export function AboutSection({ compute, index }: AboutSectionProps) {
  const desktopInvoke = useDesktopInvoke();
  const [build, setBuild] = useState<BuildInfo | null>(null);
  const [activeTab, setActiveTab] = useState<AboutTabId>("all");
  const [copiedBibtex, setCopiedBibtex] = useState(false);
  const [copiedCitation, setCopiedCitation] = useState(false);
  const [copiedDiag, setCopiedDiag] = useState(false);
  const [copyAnnouncement, setCopyAnnouncement] = useState("");

  useEffect(() => {
    let cancelled = false;
    void readBuildInfo().then((found) => {
      if (!cancelled) setBuild(found);
    });
    return () => {
      cancelled = true;
    };
  }, []);

  const handleCopyBibtex = () => {
    void navigator.clipboard?.writeText(FULLMAG_BIBTEX).then(() => {
      setCopiedBibtex(true);
      setCopyAnnouncement("BibTeX entry copied to clipboard.");
      setTimeout(() => setCopiedBibtex(false), 1800);
    });
  };

  const handleCopyCitation = () => {
    void navigator.clipboard?.writeText(FULLMAG_CITATION).then(() => {
      setCopiedCitation(true);
      setCopyAnnouncement("Plain-text citation copied to clipboard.");
      setTimeout(() => setCopiedCitation(false), 1800);
    });
  };

  const handleCopyDiagnostics = () => {
    const text = buildDiagnostics({
      host: desktopInvoke ? "desktop" : "browser",
      userAgent: typeof navigator !== "undefined" ? navigator.userAgent : "SSR",
      locale: typeof navigator !== "undefined" ? navigator.language : "en",
      now: new Date(),
      build,
      index,
      compute,
    });
    void navigator.clipboard?.writeText(text).then(() => {
      setCopiedDiag(true);
      setCopyAnnouncement("Host system diagnostics copied to clipboard.");
      setTimeout(() => setCopiedDiag(false), 1800);
    });
  };

  const showAll = activeTab === "all";

  return (
    <div className="fm-about-container">
      <div aria-live="polite" className="fm-start-visually-hidden" role="status">
        {copyAnnouncement}
      </div>

      {/* ── Brand Hero Banner ── */}
      <header className="fm-about-hero">
        <div aria-hidden="true" className="fm-about-hero__glow" />
        <div className="fm-about-hero__top">
          <div aria-hidden="true" className="fm-about-hero__logo">
            <svg
              fill="none"
              height="36"
              stroke="currentColor"
              strokeLinecap="round"
              strokeLinejoin="round"
              strokeWidth="2"
              viewBox="0 0 24 24"
              width="36"
            >
              <circle cx="12" cy="12" r="10" strokeDasharray="3 3" />
              <ellipse cx="12" cy="12" rx="9" ry="4" transform="rotate(30 12 12)" />
              <ellipse cx="12" cy="12" rx="9" ry="4" transform="rotate(-30 12 12)" />
              <path d="M12 2v20" />
              <path d="M2 12h20" />
              <circle cx="12" cy="12" fill="currentColor" r="2" />
            </svg>
          </div>
          <div className="fm-about-hero__header-text">
            <div className="fm-about-hero__badges">
              <span className="fm-start-badge">FullMag v0.1.0</span>
              <span className="fm-start-badge fm-start-badge--fem">Hybrid Solvers</span>
              <span className="fm-start-pill fm-start-pill--ready">
                <span className="fm-start-pill__dot" />
                Active Research
              </span>
            </div>
            <h1 className="fm-about-hero__title">FullMag</h1>
            <p className="fm-about-hero__tagline">{FULLMAG_TAGLINE}</p>
            <p className="fm-about-hero__lead">
              <strong>
                One study model · multiple numerical engines · advanced relaxation and spectral
                solvers · explicit provenance.
              </strong>
            </p>
          </div>
        </div>

        {FULLMAG_OVERVIEW.map((paragraph) => (
          <p className="fm-start-about__text" key={paragraph}>
            {paragraph}
          </p>
        ))}

        <div className="fm-about-hero__actions">
          <Button asChild size="sm" variant="primary">
            <a
              href="/home/docs"
              onClick={(event) => {
                if (!isPlainLeftClick(event)) return;
                event.preventDefault();
                startScreenStore.requestDocs("index.html");
              }}
            >
              <BookOpen aria-hidden="true" size={14} />
              Explore Documentation
            </a>
          </Button>
          <Button asChild size="sm" variant="secondary">
            <a href={FULLMAG_REPOSITORY_URL} rel="noopener noreferrer" target="_blank">
              <ExternalLink aria-hidden="true" size={14} />
              GitHub Repository
            </a>
          </Button>
          <Button asChild size="sm" variant="secondary">
            <a href={FULLMAG_DOCS_URL} rel="noopener noreferrer" target="_blank">
              <Globe aria-hidden="true" size={14} />
              Online Portal
            </a>
          </Button>
          <Button onClick={handleCopyBibtex} size="sm" type="button" variant="secondary">
            {copiedBibtex ? (
              <Check aria-hidden="true" className="fm-about-icon--success" size={14} />
            ) : (
              <Copy aria-hidden="true" size={14} />
            )}
            {copiedBibtex ? "BibTeX Copied!" : "Copy BibTeX"}
          </Button>
        </div>
      </header>

      {/* ── Key Architectural Pillars ── */}
      <section aria-label="Core Architectural Pillars" className="fm-about-pillars">
        {FULLMAG_KEY_PILLARS.map((pillar) => (
          <article className="fm-about-pillar" data-pillar={pillar.id} key={pillar.id}>
            <div className="fm-about-pillar__head">
              <span aria-hidden="true" className="fm-about-pillar__icon">
                {pillar.id === "solvers" && <Layers size={16} />}
                {pillar.id === "hardware" && <Cpu size={16} />}
                {pillar.id === "ir" && <Code2 size={16} />}
                {pillar.id === "strict" && <ShieldCheck size={16} />}
              </span>
              <span className="fm-about-pillar__value">{pillar.value}</span>
            </div>
            <h3 className="fm-about-pillar__title">{pillar.title}</h3>
            <p className="fm-about-pillar__desc">{pillar.desc}</p>
          </article>
        ))}
      </section>

      {/* ── Single-Row Accessible Category Tabs ── */}
      <Tabs
        className="fm-about-tabs"
        onValueChange={(next) => {
          if (isAboutTabId(next)) setActiveTab(next);
        }}
        value={activeTab}
      >
        <TabsList
          aria-label="About section categories"
          className="fm-about-tabs__list"
          presentation="line"
        >
          {TAB_ITEMS.map((tab) => (
            <TabsTrigger
              className="fm-about-tabs__trigger"
              data-value={tab.id}
              key={tab.id}
              onClick={(event) => {
                event.currentTarget.scrollIntoView?.({
                  block: "nearest",
                  inline: "nearest",
                });
              }}
              value={tab.id}
            >
              {tab.label}
            </TabsTrigger>
          ))}
        </TabsList>
      </Tabs>

      {/* ── Dual Numerical Solvers (FDM vs FEM) ── */}
      {(showAll || activeTab === "engines") && (
        <section aria-labelledby="fm-about-engines-title" className="fm-start-section">
          <h2 className="fm-start-section__title" id="fm-about-engines-title">
            Dual Numerical Solvers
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
      )}

      {/* ── Execution Pipeline Workflow ── */}
      {(showAll || activeTab === "pipeline") && (
        <section aria-labelledby="fm-about-pipeline-title" className="fm-start-section">
          <div className="fm-about-pipeline">
            <div className="fm-about-pipeline__head">
              <div>
                <h2 className="fm-about-pipeline__title" id="fm-about-pipeline-title">
                  Canonical Execution Pipeline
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
      )}

      {/* ── Studies & Physics Scope ── */}
      {(showAll || activeTab === "physics") && (
        <section aria-labelledby="fm-about-physics-title" className="fm-start-section">
          <h2 className="fm-start-section__title" id="fm-about-physics-title">
            Studies &amp; Physics Scope
          </h2>
          <div className="fm-about-physics-grid">
            {FULLMAG_PHYSICS_MODULES.map((mod) => (
              <article className="fm-about-physics-card" key={mod.title}>
                <div className="fm-about-physics-card__head">
                  <h3 className="fm-about-physics-card__title">{mod.title}</h3>
                  <span className="fm-start-badge">{mod.category}</span>
                </div>
                <p className="fm-about-physics-card__desc">{mod.description}</p>
                <p className="fm-about-physics-card__scope">{mod.scope}</p>
              </article>
            ))}
          </div>
        </section>
      )}

      {/* ── Scientific Authors & Leadership ── */}
      {(showAll || activeTab === "authors") && (
        <section aria-labelledby="fm-start-authors-title" className="fm-start-section">
          <h2 className="fm-start-section__title" id="fm-start-authors-title">
            Authors &amp; Scientific Leadership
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
      )}

      {/* ── Cite FullMag & BibTeX ── */}
      {(showAll || activeTab === "citation") && (
        <section aria-labelledby="fm-about-cite-title" className="fm-start-section">
          <h2 className="fm-start-section__title" id="fm-about-cite-title">
            Cite FullMag
          </h2>
          <div className="fm-about-citation-box">
            <p className="fm-start-inspector__note fm-about-flush">{FULLMAG_CITATION_NOTE}.</p>

            <blockquote cite={FULLMAG_DOI_URL} className="fm-about-citation-quote">
              {FULLMAG_CITATION_TEXT}{" "}
              <a
                className="fm-start-link"
                href={FULLMAG_DOI_URL}
                rel="noopener noreferrer"
                target="_blank"
              >
                {FULLMAG_DOI_URL}
              </a>
            </blockquote>

            <div className="fm-about-bibtex-wrapper">
              <div className="fm-about-bibtex-header">
                <span className="fm-about-mono-meta">software (fullmag_2026) · BibTeX</span>
                <div className="fm-about-row">
                  <Button onClick={handleCopyCitation} size="sm" type="button" variant="ghost">
                    {copiedCitation ? (
                      <Check aria-hidden="true" className="fm-about-icon--success" size={12} />
                    ) : (
                      <Copy aria-hidden="true" size={12} />
                    )}
                    {copiedCitation ? "Copied" : "Copy Plain Text"}
                  </Button>
                  <Button onClick={handleCopyBibtex} size="sm" type="button" variant="secondary">
                    {copiedBibtex ? (
                      <Check aria-hidden="true" className="fm-about-icon--success" size={12} />
                    ) : (
                      <Copy aria-hidden="true" size={12} />
                    )}
                    {copiedBibtex ? "Copied" : "Copy BibTeX"}
                  </Button>
                </div>
              </div>
              <pre
                aria-label="BibTeX citation"
                className="fm-about-bibtex-code"
                role="region"
                tabIndex={0}
              >
                <code>{FULLMAG_BIBTEX}</code>
              </pre>
            </div>
          </div>
        </section>
      )}

      {/* ── Toolchain & Live Build Diagnostics ── */}
      {(showAll || activeTab === "toolchain") && (
        <section aria-labelledby="fm-about-toolchain-title" className="fm-start-section">
          <h2 className="fm-start-section__title" id="fm-about-toolchain-title">
            Toolchain &amp; Verified Ecosystem
          </h2>

          <div className="fm-about-stack">
            <div className="fm-about-toolchain">
              {FULLMAG_TOOLCHAIN_BADGES.map((badge) => (
                <div
                  className={`fm-about-badge-chip ${badge.isAccent ? "fm-about-badge-chip--accent" : ""}`}
                  key={badge.name}
                >
                  <span>{badge.name}</span>
                  <span className="fm-about-badge-chip__version">{badge.version}</span>
                </div>
              ))}
            </div>

            <div className="fm-about-citation-box">
              <div className="fm-about-row-between">
                <h3 className="fm-about-subheading">Host System Diagnostics</h3>
                <Button onClick={handleCopyDiagnostics} size="sm" type="button" variant="secondary">
                  {copiedDiag ? (
                    <Check aria-hidden="true" className="fm-about-icon--success" size={14} />
                  ) : (
                    <Cpu aria-hidden="true" size={14} />
                  )}
                  {copiedDiag ? "Copied Diagnostics" : "Copy Diagnostics"}
                </Button>
              </div>

              {build ? (
                <dl className="fm-start-kv__grid">
                  <div className="fm-start-kv__row">
                    <dt>Version</dt>
                    <dd>
                      {build.version} ({build.profile})
                    </dd>
                  </div>
                  <div className="fm-start-kv__row">
                    <dt>Platform</dt>
                    <dd>
                      {build.os} / {build.arch}
                    </dd>
                  </div>
                  <div className="fm-start-kv__row">
                    <dt>Project schema</dt>
                    <dd>{build.projectSchema}</dd>
                  </div>
                </dl>
              ) : (
                <p className="fm-start-inspector__note fm-about-flush">
                  Host build details are reported by the desktop runtime. Running in{" "}
                  {desktopInvoke ? "desktop mode" : "browser environment"}.
                </p>
              )}
            </div>
          </div>
        </section>
      )}

      {/* ── License & Intellectual Property Notice ── */}
      <section aria-labelledby="fm-about-license-title" className="fm-start-section">
        <h2 className="fm-start-section__title" id="fm-about-license-title">
          License &amp; Terms
        </h2>
        <div className="fm-about-citation-box">
          <p className="fm-start-about__text fm-about-flush">{FULLMAG_LICENSE}</p>
          <div className="fm-start-about__links">
            <a
              className="fm-start-link"
              href={FULLMAG_LICENSE_URL}
              rel="noopener noreferrer"
              target="_blank"
            >
              GNU GPL v3 <ExternalLink aria-hidden="true" size={12} />
            </a>
            <a
              className="fm-start-link"
              href={FULLMAG_NOTICE_URL}
              rel="noopener noreferrer"
              target="_blank"
            >
              FullMag attribution terms <ExternalLink aria-hidden="true" size={12} />
            </a>
          </div>
        </div>
      </section>
    </div>
  );
}
