import { cn } from "@/shared/utils/className";

import type { SolverKind } from "../model/types";

export interface TemplateArtworkProps {
  readonly templateId: string;
  readonly solver: SolverKind;
  readonly variant?: "card" | "preview";
  readonly className?: string;
}

const ARTWORK_TAGS: Readonly<Record<string, string>> = {
  "umag-sp1": "M(H) · NIST #1",
  "umag-sp4": "S-state · ⟨m⟩(t)",
  "spin-wave-dispersion": "ω(k) · FFT",
  "magnonic-crystal-bands": "Γ–X–Γ · Δf",
  "skyrmion-phase-diagram": "Q = −1 · DMI",
  "broadband-fmr": "χ(f, B) · FMR",
  "domain-wall-motion": "Zhang-Li STT",
  "vortex-gyration": "Vortex · f₀",
};

function BackgroundGrid() {
  return (
    <g opacity="0.7" stroke="var(--fm-art-grid)" strokeWidth="0.75">
      <line x1="24" x2="216" y1="30" y2="30" />
      <line x1="24" x2="216" y1="68" y2="68" />
      <line x1="24" x2="216" y1="106" y2="106" />
      <line x1="60" x2="60" y1="16" y2="120" />
      <line x1="120" x2="120" y1="16" y2="120" />
      <line x1="180" x2="180" y1="16" y2="120" />
    </g>
  );
}

function UmagSp1Svg() {
  return (
    <>
      <BackgroundGrid />
      {/* Axes H_x and <m_x> */}
      <line stroke="var(--fm-art-axis)" strokeWidth="1" x1="26" x2="152" y1="68" y2="68" />
      <line stroke="var(--fm-art-axis)" strokeWidth="1" x1="89" x2="89" y1="20" y2="116" />
      {/* Major hysteresis loop (upper & lower branches) */}
      <path
        d="M 146 27 C 118 27, 78 29, 68 56 C 62 74, 58 107, 32 109"
        fill="none"
        stroke="var(--fm-art-primary)"
        strokeLinecap="round"
        strokeWidth="2.2"
      />
      <path
        d="M 32 109 C 60 109, 100 107, 110 80 C 116 62, 120 29, 146 27"
        fill="none"
        stroke="var(--fm-art-secondary)"
        strokeDasharray="3 2"
        strokeLinecap="round"
        strokeWidth="1.8"
      />
      <circle cx="66" cy="68" fill="var(--fm-art-warm)" r="2.8" />
      <circle cx="112" cy="68" fill="var(--fm-art-warm)" r="2.8" />
      {/* Isometric 1x2 um Permalloy slab */}
      <g transform="translate(154, 44)">
        <polygon
          fill="color-mix(in oklab, var(--fm-art-primary) 20%, var(--fm-raised-bg))"
          points="8,36 44,16 68,28 32,48"
          stroke="var(--fm-art-primary)"
          strokeLinejoin="round"
          strokeWidth="1.4"
        />
        <polyline
          fill="none"
          points="8,36 8,43 32,55 68,35 68,28"
          stroke="var(--fm-art-primary)"
          strokeLinejoin="round"
          strokeWidth="1.1"
        />
        <line
          stroke="var(--fm-art-warm)"
          strokeLinecap="round"
          strokeWidth="1.6"
          x1="24"
          x2="50"
          y1="35"
          y2="22"
        />
        <polygon fill="var(--fm-art-warm)" points="53,20 46,20 49,26" />
      </g>
    </>
  );
}

function UmagSp4Svg() {
  const vectors = [
    { x: 40, y: 42, dx: 12, dy: -4 },
    { x: 68, y: 42, dx: 13, dy: -2 },
    { x: 96, y: 42, dx: 12, dy: 3 },
    { x: 124, y: 42, dx: 11, dy: 5 },
    { x: 152, y: 42, dx: 12, dy: 2 },
    { x: 180, y: 42, dx: 12, dy: -3 },
    { x: 40, y: 58, dx: 12, dy: 3 },
    { x: 68, y: 58, dx: 13, dy: 1 },
    { x: 96, y: 58, dx: 12, dy: -3 },
    { x: 124, y: 58, dx: 11, dy: -5 },
    { x: 152, y: 58, dx: 12, dy: -2 },
    { x: 180, y: 58, dx: 12, dy: 4 },
  ];
  return (
    <>
      <BackgroundGrid />
      {/* 500 x 125 x 3 nm S-state strip */}
      <rect
        fill="color-mix(in oklab, var(--fm-art-primary) 13%, var(--fm-raised-bg))"
        height="38"
        rx="5"
        stroke="var(--fm-art-primary)"
        strokeWidth="1.4"
        width="180"
        x="28"
        y="31"
      />
      {vectors.map((vec, idx) => (
        <g key={idx}>
          <line
            stroke="var(--fm-art-secondary)"
            strokeLinecap="round"
            strokeWidth="1.6"
            x1={vec.x}
            x2={vec.x + vec.dx}
            y1={vec.y}
            y2={vec.y + vec.dy}
          />
          <circle cx={vec.x + vec.dx} cy={vec.y + vec.dy} fill="var(--fm-art-warm)" r="1.7" />
        </g>
      ))}
      {/* Dynamic <m_x>(t) zero-crossing trace */}
      <line stroke="var(--fm-art-axis)" strokeDasharray="2 2" strokeWidth="1" x1="28" x2="208" y1="98" y2="98" />
      <path
        d="M 28 82 C 58 82, 74 115, 98 114 C 122 113, 134 86, 156 90 C 176 94, 190 104, 208 99"
        fill="none"
        stroke="var(--fm-art-primary)"
        strokeLinecap="round"
        strokeWidth="2.1"
      />
      <path
        d="M 28 98 C 52 78, 76 79, 98 98 C 118 115, 142 107, 166 96 C 184 90, 196 96, 208 98"
        fill="none"
        stroke="var(--fm-art-warm)"
        strokeLinecap="round"
        strokeWidth="1.5"
      />
      <circle cx="81" cy="98" fill="var(--fm-hue-study)" r="3" />
    </>
  );
}

function SpinWaveDispersionSvg() {
  return (
    <>
      <BackgroundGrid />
      {/* k_x and f axes */}
      <line stroke="var(--fm-art-axis)" strokeWidth="1" x1="30" x2="210" y1="112" y2="112" />
      <line stroke="var(--fm-art-axis)" strokeWidth="1" x1="120" x2="120" y1="22" y2="112" />
      {/* Parabolic / Damon-Eshbach spin-wave dispersion branches */}
      <path
        d="M 34 32 Q 120 144 206 32"
        fill="none"
        stroke="var(--fm-art-primary)"
        strokeLinecap="round"
        strokeWidth="2.4"
      />
      <path
        d="M 46 26 Q 120 120 194 26"
        fill="none"
        stroke="var(--fm-art-secondary)"
        strokeLinecap="round"
        strokeWidth="1.8"
      />
      <path
        d="M 64 22 Q 120 96 176 22"
        fill="none"
        stroke="var(--fm-art-warm)"
        strokeDasharray="3 2"
        strokeLinecap="round"
        strokeWidth="1.4"
      />
      {/* Inset sinc excitation pulse */}
      <g transform="translate(32, 82)">
        <rect
          fill="color-mix(in oklab, var(--fm-raised-bg) 88%, transparent)"
          height="24"
          rx="4"
          stroke="var(--fm-border-subtle)"
          strokeWidth="0.9"
          width="54"
          x="0"
          y="0"
        />
        <path
          d="M 4 14 C 10 14, 13 17, 17 12 C 21 7, 24 20, 27 4 C 30 20, 33 7, 37 12 C 41 17, 44 14, 50 14"
          fill="none"
          stroke="var(--fm-art-warm)"
          strokeLinecap="round"
          strokeWidth="1.4"
        />
      </g>
    </>
  );
}

function MagnonicCrystalBandsSvg() {
  return (
    <>
      <BackgroundGrid />
      {/* Shaded magnonic band gap */}
      <rect
        fill="color-mix(in oklab, var(--fm-art-warm) 18%, transparent)"
        height="18"
        width="172"
        x="34"
        y="53"
      />
      <line stroke="var(--fm-art-warm)" strokeDasharray="3 3" strokeWidth="1" x1="34" x2="206" y1="53" y2="53" />
      <line stroke="var(--fm-art-warm)" strokeDasharray="3 3" strokeWidth="1" x1="34" x2="206" y1="71" y2="71" />
      {/* Brillouin zone boundaries Gamma - X - Gamma */}
      <line stroke="var(--fm-art-axis)" strokeWidth="1" x1="34" x2="34" y1="20" y2="96" />
      <line stroke="var(--fm-art-axis)" strokeDasharray="2 2" strokeWidth="1" x1="120" x2="120" y1="20" y2="96" />
      <line stroke="var(--fm-art-axis)" strokeWidth="1" x1="206" x2="206" y1="20" y2="96" />
      {/* Acoustic & optical magnon bands */}
      <path
        d="M 34 92 C 66 92, 92 72, 120 72 C 148 72, 174 92, 206 92"
        fill="none"
        stroke="var(--fm-art-primary)"
        strokeLinecap="round"
        strokeWidth="2.3"
      />
      <path
        d="M 34 28 C 66 28, 92 52, 120 52 C 148 52, 174 28, 206 28"
        fill="none"
        stroke="var(--fm-art-secondary)"
        strokeLinecap="round"
        strokeWidth="2.2"
      />
      {/* 1D Two-material periodic stripe lattice */}
      {[0, 1, 2, 3, 4, 5].map((stripe) => (
        <rect
          fill={
            stripe % 2 === 0
              ? "color-mix(in oklab, var(--fm-art-primary) 42%, var(--fm-raised-bg))"
              : "color-mix(in oklab, var(--fm-art-secondary) 32%, var(--fm-field-bg))"
          }
          height="11"
          key={stripe}
          rx="1.5"
          stroke="var(--fm-glass-line)"
          strokeWidth="0.8"
          width="27"
          x={35 + stripe * 28.5}
          y="104"
        />
      ))}
    </>
  );
}

function SkyrmionPhaseDiagramSvg() {
  const outerAngles = [0, 30, 60, 90, 120, 150, 180, 210, 240, 270, 300, 330];
  const innerAngles = [15, 75, 135, 195, 255, 315];
  return (
    <>
      <BackgroundGrid />
      <g transform="translate(120, 70)">
        <circle
          cx="0"
          cy="0"
          fill="color-mix(in oklab, var(--fm-art-primary) 16%, transparent)"
          r="46"
          stroke="var(--fm-art-primary)"
          strokeDasharray="3 2"
          strokeWidth="1.1"
        />
        <circle
          cx="0"
          cy="0"
          fill="color-mix(in oklab, var(--fm-art-warm) 22%, transparent)"
          r="25"
          stroke="var(--fm-art-secondary)"
          strokeWidth="1.1"
        />
        <circle cx="0" cy="0" fill="var(--fm-art-warm)" r="7.5" />
        {/* Neel radial outward spin vectors */}
        {outerAngles.map((deg) => {
          const rad = (deg * Math.PI) / 180;
          const r1 = 31;
          const r2 = 43;
          return (
            <line
              key={deg}
              stroke="var(--fm-art-primary)"
              strokeLinecap="round"
              strokeWidth="1.7"
              x1={Math.cos(rad) * r1}
              x2={Math.cos(rad) * r2}
              y1={Math.sin(rad) * r1}
              y2={Math.sin(rad) * r2}
            />
          );
        })}
        {innerAngles.map((deg) => {
          const rad = (deg * Math.PI) / 180;
          const r1 = 13;
          const r2 = 23;
          return (
            <line
              key={deg}
              stroke="var(--fm-art-secondary)"
              strokeLinecap="round"
              strokeWidth="1.8"
              x1={Math.cos(rad) * r1}
              x2={Math.cos(rad) * r2}
              y1={Math.sin(rad) * r1}
              y2={Math.sin(rad) * r2}
            />
          );
        })}
      </g>
    </>
  );
}

function BroadbandFmrSvg() {
  return (
    <>
      <BackgroundGrid />
      <line stroke="var(--fm-art-axis)" strokeWidth="1" x1="28" x2="212" y1="106" y2="106" />
      <line stroke="var(--fm-art-axis)" strokeWidth="1" x1="36" x2="36" y1="22" y2="106" />
      {/* Kittel resonance fan curve in background */}
      <path
        d="M 36 96 Q 92 60 206 26"
        fill="none"
        opacity="0.45"
        stroke="var(--fm-art-secondary)"
        strokeDasharray="4 3"
        strokeWidth="1.4"
      />
      {/* Imaginary chi''(f) Lorentzian absorption resonance */}
      <path
        d="M 38 104 C 82 104, 102 100, 112 62 C 116 32, 124 32, 128 62 C 138 100, 158 104, 204 104"
        fill="color-mix(in oklab, var(--fm-art-primary) 16%, transparent)"
        stroke="var(--fm-art-primary)"
        strokeLinecap="round"
        strokeWidth="2.3"
      />
      {/* Real chi'(f) antisymmetric dispersive curve */}
      <path
        d="M 42 78 C 84 78, 98 44, 110 52 C 118 58, 122 98, 130 102 C 142 108, 156 78, 202 78"
        fill="none"
        stroke="var(--fm-art-warm)"
        strokeLinecap="round"
        strokeWidth="1.6"
      />
      {/* Linewidth FWHM marker */}
      <line stroke="var(--fm-art-secondary)" strokeWidth="1.3" x1="108" x2="132" y1="68" y2="68" />
    </>
  );
}

function DomainWallMotionSvg() {
  return (
    <>
      <BackgroundGrid />
      {/* Nanostrip with absorbing end dampers */}
      <rect
        fill="color-mix(in oklab, var(--fm-raised-bg) 90%, transparent)"
        height="40"
        rx="6"
        stroke="var(--fm-art-axis)"
        strokeWidth="1.3"
        width="184"
        x="28"
        y="48"
      />
      <rect
        fill="color-mix(in oklab, var(--fm-art-warm) 22%, transparent)"
        height="38"
        rx="5"
        width="20"
        x="29"
        y="49"
      />
      <rect
        fill="color-mix(in oklab, var(--fm-art-warm) 22%, transparent)"
        height="38"
        rx="5"
        width="20"
        x="191"
        y="49"
      />
      {/* Left +m_x domain, rotating wall center, right -m_x domain */}
      <line stroke="var(--fm-art-primary)" strokeLinecap="round" strokeWidth="2.2" x1="56" x2="84" y1="68" y2="68" />
      <polygon fill="var(--fm-art-primary)" points="88,68 81,64 81,72" />
      {/* Wall internal spin rotation */}
      <line stroke="var(--fm-art-warm)" strokeLinecap="round" strokeWidth="2" x1="106" x2="112" y1="76" y2="58" />
      <line stroke="var(--fm-art-warm)" strokeLinecap="round" strokeWidth="2.2" x1="120" x2="120" y1="80" y2="54" />
      <line stroke="var(--fm-art-warm)" strokeLinecap="round" strokeWidth="2" x1="134" x2="128" y1="76" y2="58" />
      {/* Right domain */}
      <line stroke="var(--fm-art-secondary)" strokeLinecap="round" strokeWidth="2.2" x1="184" x2="156" y1="68" y2="68" />
      <polygon fill="var(--fm-art-secondary)" points="152,68 159,64 159,72" />
      {/* STT current propagation vector above strip */}
      <line stroke="var(--fm-art-warm)" strokeDasharray="4 2" strokeWidth="1.5" x1="74" x2="162" y1="32" y2="32" />
      <polygon fill="var(--fm-art-warm)" points="167,32 160,28 160,36" />
      {/* tanh m_z / m_x profile curve below */}
      <path
        d="M 38 100 L 94 100 C 110 100, 126 114, 144 114 L 202 114"
        fill="none"
        stroke="var(--fm-art-primary)"
        strokeLinecap="round"
        strokeWidth="1.6"
      />
    </>
  );
}

function VortexGyrationSvg() {
  const curlingAngles = [0, 45, 90, 135, 180, 225, 270, 315];
  return (
    <>
      <BackgroundGrid />
      <g transform="translate(120, 68)">
        {/* Permalloy disc */}
        <circle
          cx="0"
          cy="0"
          fill="color-mix(in oklab, var(--fm-art-primary) 15%, var(--fm-raised-bg))"
          r="46"
          stroke="var(--fm-art-primary)"
          strokeWidth="1.5"
        />
        {/* Azimuthal curling magnetization vectors */}
        {curlingAngles.map((deg) => {
          const rad = (deg * Math.PI) / 180;
          const r = 34;
          const x = Math.cos(rad) * r;
          const y = Math.sin(rad) * r;
          const tx = -Math.sin(rad) * 10;
          const ty = Math.cos(rad) * 10;
          return (
            <g key={deg}>
              <line
                stroke="var(--fm-art-secondary)"
                strokeLinecap="round"
                strokeWidth="1.7"
                x1={x - tx * 0.5}
                x2={x + tx * 0.5}
                y1={y - ty * 0.5}
                y2={y + ty * 0.5}
              />
              <circle cx={x + tx * 0.5} cy={y + ty * 0.5} fill="var(--fm-art-secondary)" r="1.6" />
            </g>
          );
        })}
        {/* Gyrotropic orbit trajectory & displaced vortex core */}
        <ellipse
          cx="0"
          cy="0"
          fill="none"
          rx="16"
          ry="13"
          stroke="var(--fm-art-warm)"
          strokeDasharray="3 2"
          strokeWidth="1.4"
        />
        <circle cx="12" cy="-7" fill="var(--fm-art-warm)" r="4.2" />
      </g>
    </>
  );
}

function GenericStudySvg() {
  return (
    <>
      <BackgroundGrid />
      <path
        d="M 30 92 C 66 36, 108 110, 146 56 C 170 24, 192 74, 210 46"
        fill="none"
        stroke="var(--fm-art-primary)"
        strokeLinecap="round"
        strokeWidth="2.2"
      />
      <circle cx="146" cy="56" fill="var(--fm-art-warm)" r="3.5" />
    </>
  );
}

function renderSchematic(templateId: string) {
  switch (templateId) {
    case "umag-sp1":
      return <UmagSp1Svg />;
    case "umag-sp4":
      return <UmagSp4Svg />;
    case "spin-wave-dispersion":
      return <SpinWaveDispersionSvg />;
    case "magnonic-crystal-bands":
      return <MagnonicCrystalBandsSvg />;
    case "skyrmion-phase-diagram":
      return <SkyrmionPhaseDiagramSvg />;
    case "broadband-fmr":
      return <BroadbandFmrSvg />;
    case "domain-wall-motion":
      return <DomainWallMotionSvg />;
    case "vortex-gyration":
      return <VortexGyrationSvg />;
    default:
      return <GenericStudySvg />;
  }
}

/**
 * Bespoke vector physics schematics for Fullmag study templates.
 * Uses only `--fm-*` CSS custom properties so Mocha and Latte themes render
 * with calibrated scientific contrast and zero broken-image placeholders.
 */
export function TemplateArtwork({
  templateId,
  solver,
  variant = "card",
  className,
}: TemplateArtworkProps) {
  const tag = ARTWORK_TAGS[templateId];
  return (
    <span
      aria-hidden="true"
      className={cn(
        "fm-template-artwork",
        variant === "preview" && "fm-template-artwork--preview",
        className,
      )}
      data-solver={solver}
      data-template-artwork={templateId}
    >
      <svg
        className="fm-template-artwork__svg"
        fill="none"
        preserveAspectRatio="xMidYMid meet"
        viewBox="0 0 240 136"
      >
        {renderSchematic(templateId)}
      </svg>
      {tag ? <span className="fm-template-artwork__tag">{tag}</span> : null}
    </span>
  );
}
