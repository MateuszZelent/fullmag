"use client";

import {
  BookOpen,
  Check,
  Compass,
  Copy,
  Cpu,
  ExternalLink,
  Globe,
} from "lucide-react";
import { useEffect, useState, type MouseEvent } from "react";

import { Button } from "@/shared/ui/Button";
import { OverflowText } from "@/shared/ui/OverflowText";

import {
  FULLMAG_BIBTEX,
  FULLMAG_CAPABILITY_MATRIX_URL,
  FULLMAG_COORDINATION,
  FULLMAG_DOCS_URL,
  FULLMAG_DOI_URL,
  FULLMAG_GRANT_INFO,
  FULLMAG_NOTICE_URL,
  FULLMAG_PYTHON_API_URL,
  FULLMAG_REPOSITORY_URL,
} from "../model/aboutFullmag";
import { readBuildInfo, type BuildInfo } from "../model/buildInfo";
import { buildDiagnostics } from "../model/diagnostics";
import { startScreenStore } from "../model/startScreenState";
import type { ComputeProbeState, RecentIndexState } from "../model/types";
import { useDesktopInvoke } from "../model/useDesktopInvoke";

import { StartInspectorTemplateFrame } from "./StartScreenInspectorSpecs";

export interface AboutInspectorProps {
  readonly compute: ComputeProbeState;
  readonly index?: RecentIndexState;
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

export function AboutInspector({ compute, index }: AboutInspectorProps) {
  const desktopInvoke = useDesktopInvoke();
  const [build, setBuild] = useState<BuildInfo | null>(null);
  const [copiedBibtex, setCopiedBibtex] = useState(false);
  const [copiedDiag, setCopiedDiag] = useState(false);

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
      setTimeout(() => setCopiedBibtex(false), 1800);
    });
  };

  const handleCopyDiagnostics = () => {
    const text = buildDiagnostics({
      host: desktopInvoke ? "desktop" : "browser",
      userAgent: typeof navigator !== "undefined" ? navigator.userAgent : "SSR",
      locale: typeof navigator !== "undefined" ? navigator.language : "en",
      now: new Date(),
      build,
      index: index ?? { kind: "unavailable" },
      compute,
    });
    void navigator.clipboard?.writeText(text).then(() => {
      setCopiedDiag(true);
      setTimeout(() => setCopiedDiag(false), 1800);
    });
  };

  const gpu = compute?.gpus?.[0];

  return (
    <StartInspectorTemplateFrame
      ariaLabel="About details and runtime"
      breadcrumbs={["Start", "About"]}
      facts={[
        {
          id: "version",
          label: "Version",
          value: build?.version ? `v${build.version}` : "Dev build",
        },
        {
          id: "arch",
          label: "Discretization",
          value: "Hybrid FDM + FEM",
        },
      ]}
      specId="start.about"
      statusLabel="Hybrid"
      statusVariant="accent"
      title="FullMag"
      typeLabel="Hybrid micromagnetic simulation platform"
    >
      <div className="fm-about-inspector">
        {/* Quick Actions */}
        <div className="fm-about-inspector__card">
          <h3 className="fm-about-inspector__card-title">Quick Actions</h3>
          <div className="fm-about-inspector__btn-group">
            <Button onClick={handleCopyBibtex} size="sm" type="button" variant="secondary">
              {copiedBibtex ? (
                <Check aria-hidden="true" className="fm-about-icon--success" size={14} />
              ) : (
                <Copy aria-hidden="true" size={14} />
              )}
              {copiedBibtex ? "BibTeX Copied!" : "Copy BibTeX"}
            </Button>
            <Button onClick={handleCopyDiagnostics} size="sm" type="button" variant="secondary">
              {copiedDiag ? (
                <Check aria-hidden="true" className="fm-about-icon--success" size={14} />
              ) : (
                <Cpu aria-hidden="true" size={14} />
              )}
              {copiedDiag ? "Diagnostics Copied!" : "Copy Diagnostics"}
            </Button>
            <Button asChild size="sm" variant="secondary">
              <a
                href="/home/docs"
                onClick={(event) => {
                  if (!isPlainLeftClick(event)) return;
                  event.preventDefault();
                  startScreenStore.requestDocs("index.html");
                }}
              >
                <BookOpen aria-hidden="true" size={14} />
                Open Bundled Docs
              </a>
            </Button>
          </div>
        </div>

        {/* Compute & Runtime Probe */}
        <div className="fm-about-inspector__card">
          <h3 className="fm-about-inspector__card-title">Runtime Environment</h3>
          <dl className="fm-about-inspector__specs">
            <div className="fm-about-spec-row fm-about-flush">
              <dt>Platform Host</dt>
              <dd>{desktopInvoke ? "Desktop (Tauri)" : "Web Browser"}</dd>
            </div>
            <div className="fm-about-spec-row fm-about-flush">
              <dt>CPU Threads</dt>
              <dd>{compute ? `${compute.cpuThreads} threads` : "Probing…"}</dd>
            </div>
            <div className="fm-about-spec-row fm-about-flush">
              <dt>GPU Device</dt>
              <dd className="fm-about-spec-dd-trunc">
                <OverflowText className="fm-about-spec-ellipsis">
                  {gpu ? gpu.name : "None (CPU only)"}
                </OverflowText>
              </dd>
            </div>
            {gpu?.cudaVersion && (
              <div className="fm-about-spec-row fm-about-flush">
                <dt>CUDA Version</dt>
                <dd>CUDA {gpu.cudaVersion}</dd>
              </div>
            )}
            {build && (
              <>
                <div className="fm-about-spec-row fm-about-flush">
                  <dt>Build Target</dt>
                  <dd>
                    {build.os} / {build.arch} ({build.profile})
                  </dd>
                </div>
                <div className="fm-about-spec-row fm-about-flush">
                  <dt>Schema Version</dt>
                  <dd>{build.projectSchema}</dd>
                </div>
              </>
            )}
          </dl>
        </div>

        {/* Project Leadership & Coordination */}
        <div className="fm-about-inspector__card">
          <h3 className="fm-about-inspector__card-title">Scientific Project</h3>
          <div className="fm-about-inspector__body">
            <p className="fm-about-inspector__para">
              <strong>Coordination:</strong> {FULLMAG_COORDINATION}
            </p>
            <p className="fm-about-inspector__para">
              <strong>EU Grant:</strong> MSCA No. {FULLMAG_GRANT_INFO.grantNumber} (
              {FULLMAG_GRANT_INFO.projectAcronym})
            </p>
            <p className="fm-about-inspector__fineprint">
              One study model · FDM &amp; FEM engines · Explicit provenance
            </p>
          </div>
        </div>

        {/* External Resources */}
        <div className="fm-about-inspector__card">
          <h3 className="fm-about-inspector__card-title">Resources &amp; Links</h3>
          <a
            className="fm-about-inspector__link-item"
            href={FULLMAG_DOI_URL}
            rel="noopener noreferrer"
            target="_blank"
          >
            <span>FullMag on Zenodo</span>
            <ExternalLink aria-hidden="true" size={12} />
          </a>
          <a
            className="fm-about-inspector__link-item"
            href={FULLMAG_NOTICE_URL}
            rel="noopener noreferrer"
            target="_blank"
          >
            <span>FullMag attribution terms</span>
            <ExternalLink aria-hidden="true" size={12} />
          </a>
          <a
            className="fm-about-inspector__link-item"
            href={FULLMAG_REPOSITORY_URL}
            rel="noopener noreferrer"
            target="_blank"
          >
            <span>GitHub Repository</span>
            <ExternalLink aria-hidden="true" size={12} />
          </a>
          <a
            className="fm-about-inspector__link-item"
            href={FULLMAG_DOCS_URL}
            rel="noopener noreferrer"
            target="_blank"
          >
            <span>Online Documentation</span>
            <Globe aria-hidden="true" size={12} />
          </a>
          <a
            className="fm-about-inspector__link-item"
            href={FULLMAG_PYTHON_API_URL}
            rel="noopener noreferrer"
            target="_blank"
          >
            <span>Python API Reference</span>
            <ExternalLink aria-hidden="true" size={12} />
          </a>
          <a
            className="fm-about-inspector__link-item"
            href={FULLMAG_CAPABILITY_MATRIX_URL}
            rel="noopener noreferrer"
            target="_blank"
          >
            <span>Capability Matrix</span>
            <Compass aria-hidden="true" size={12} />
          </a>
        </div>
      </div>
    </StartInspectorTemplateFrame>
  );
}
