"use client";

import { createElement, type ReactNode } from "react";

import { cn } from "@/shared/utils/className";

const LATEX_SYMBOLS: Readonly<Record<string, string>> = {
  // Lowercase Greek
  "\\alpha": "α",
  "\\beta": "β",
  "\\gamma": "γ",
  "\\delta": "δ",
  "\\epsilon": "ϵ",
  "\\varepsilon": "ε",
  "\\zeta": "ζ",
  "\\eta": "η",
  "\\theta": "θ",
  "\\vartheta": "ϑ",
  "\\iota": "ι",
  "\\kappa": "κ",
  "\\lambda": "λ",
  "\\mu": "μ",
  "\\nu": "ν",
  "\\xi": "ξ",
  "\\pi": "π",
  "\\rho": "ρ",
  "\\sigma": "σ",
  "\\tau": "τ",
  "\\upsilon": "υ",
  "\\phi": "ϕ",
  "\\varphi": "φ",
  "\\chi": "χ",
  "\\psi": "ψ",
  "\\omega": "ω",
  // Uppercase Greek
  "\\Gamma": "Γ",
  "\\Delta": "Δ",
  "\\Theta": "Θ",
  "\\Lambda": "Λ",
  "\\Xi": "Ξ",
  "\\Pi": "Π",
  "\\Sigma": "Σ",
  "\\Upsilon": "Υ",
  "\\Phi": "Φ",
  "\\Psi": "Ψ",
  "\\Omega": "Ω",
  // Operators, relations, arrows, symbols
  "\\perp": "⊥",
  "\\parallel": "∥",
  "\\partial": "∂",
  "\\nabla": "∇",
  "\\cdot": "·",
  "\\times": "×",
  "\\circ": "°",
  "\\pm": "±",
  "\\mp": "∓",
  "\\approx": "≈",
  "\\equiv": "≡",
  "\\le": "≤",
  "\\leq": "≤",
  "\\ge": "≥",
  "\\geq": "≥",
  "\\neq": "≠",
  "\\to": "→",
  "\\rightarrow": "→",
  "\\longrightarrow": "⟶",
  "\\infty": "∞",
  "\\int": "∫",
  "\\sum": "∑",
  "\\prod": "∏",
  "\\{": "{",
  "\\}": "}",
  // Functions
  "\\sin": "sin",
  "\\cos": "cos",
  "\\tan": "tan",
  "\\cot": "cot",
  "\\sinh": "sinh",
  "\\cosh": "cosh",
  "\\tanh": "tanh",
  "\\coth": "coth",
  "\\arcsin": "arcsin",
  "\\arccos": "arccos",
  "\\arctan": "arctan",
  "\\det": "det",
  "\\ln": "ln",
  "\\log": "log",
  "\\exp": "exp",
  "\\max": "max",
  "\\min": "min",
  // Sizing & spacing commands (stripped cleanly — never leak raw `\!`, `\,`, `\;`, etc.)
  "\\left": "",
  "\\right": "",
  "\\big": "",
  "\\Big": "",
  "\\bigg": "",
  "\\Bigg": "",
  "\\!": "",
  "\\,": "\u2009",
  "\\:": "\u2005",
  "\\;": "\u2004",
  "\\ ": " ",
  "\\quad": "\u2001",
  "\\qquad": "\u2001\u2001",
};

const MATRIX_DELIMITERS: Readonly<Record<string, readonly [string, string]>> = {
  pmatrix: ["(", ")"],
  bmatrix: ["[", "]"],
  Bmatrix: ["{", "}"],
  vmatrix: ["|", "|"],
  Vmatrix: ["‖", "‖"],
  matrix: ["", ""],
};

const ACCENT_GLYPHS: Readonly<Record<string, string>> = {
  "\\hat": "^",
  "\\dot": "˙",
  "\\ddot": "¨",
  "\\vec": "→",
  "\\bar": "¯",
  "\\tilde": "~",
};

function mEl(
  tag: string,
  props: Record<string, unknown> | null,
  ...children: ReactNode[]
): ReactNode {
  return createElement(tag, props, ...children);
}

function skipWhitespace(src: string, idx: number): number {
  let i = idx;
  while (i < src.length && /\s/.test(src[i]!)) i += 1;
  return i;
}

function readGroup(
  src: string,
  startIdx: number,
): { readonly content: string; readonly end: number } {
  const start = skipWhitespace(src, startIdx);
  if (start >= src.length) {
    return { content: "", end: src.length };
  }
  if (src[start] !== "{") {
    if (src[start] === "\\") {
      let i = start + 1;
      if (i < src.length && !/[A-Za-z]/.test(src[i]!)) {
        i += 1;
      } else {
        while (i < src.length && /[A-Za-z]/.test(src[i]!)) i += 1;
      }
      return { content: src.slice(start, i), end: i };
    }
    return { content: src[start] ?? "", end: Math.min(src.length, start + 1) };
  }
  let depth = 0;
  let i = start;
  while (i < src.length) {
    if (src[i] === "\\") {
      i += 2;
      continue;
    }
    if (src[i] === "{") depth += 1;
    else if (src[i] === "}") {
      depth -= 1;
      if (depth === 0) {
        return { content: src.slice(start + 1, i), end: i + 1 };
      }
    }
    i += 1;
  }
  return { content: src.slice(start + 1), end: src.length };
}

function splitMatrixRows(body: string): string[][] {
  const rows: string[] = [];
  let current = "";
  let depth = 0;
  let i = 0;
  while (i < body.length) {
    if (body[i] === "{") {
      depth += 1;
      current += "{";
      i += 1;
      continue;
    }
    if (body[i] === "}") {
      depth = Math.max(0, depth - 1);
      current += "}";
      i += 1;
      continue;
    }
    if (depth === 0 && body[i] === "\\" && body[i + 1] === "\\") {
      rows.push(current.trim());
      current = "";
      i += 2;
      continue;
    }
    current += body[i]!;
    i += 1;
  }
  if (current.trim().length > 0) {
    rows.push(current.trim());
  }

  return rows.map((row) => {
    const cells: string[] = [];
    let cell = "";
    let cellDepth = 0;
    for (let j = 0; j < row.length; j += 1) {
      const ch = row[j]!;
      if (ch === "{") {
        cellDepth += 1;
        cell += ch;
      } else if (ch === "}") {
        cellDepth = Math.max(0, cellDepth - 1);
        cell += ch;
      } else if (cellDepth === 0 && ch === "&") {
        cells.push(cell.trim());
        cell = "";
      } else {
        cell += ch;
      }
    }
    cells.push(cell.trim());
    return cells;
  });
}

function parseMathNodes(input: string, keyPrefix = "m"): ReactNode[] {
  const nodes: ReactNode[] = [];
  let i = 0;
  let seq = 0;
  const nextKey = () => `${keyPrefix}-${seq++}`;

  const pushBaseWithScripts = (base: ReactNode) => {
    let sub: ReactNode | null = null;
    let sup: ReactNode | null = null;

    while (i < input.length) {
      i = skipWhitespace(input, i);
      if (input[i] === "_" && sub === null) {
        const grp = readGroup(input, i + 1);
        sub = mEl("mrow", null, ...parseMathNodes(grp.content, `${keyPrefix}-sub-${seq}`));
        i = grp.end;
      } else if (input[i] === "^" && sup === null) {
        const grp = readGroup(input, i + 1);
        sup = mEl("mrow", null, ...parseMathNodes(grp.content, `${keyPrefix}-sup-${seq}`));
        i = grp.end;
      } else {
        break;
      }
    }

    if (sub && sup) {
      nodes.push(mEl("msubsup", { key: nextKey() }, base, sub, sup));
    } else if (sub) {
      nodes.push(mEl("msub", { key: nextKey() }, base, sub));
    } else if (sup) {
      nodes.push(mEl("msup", { key: nextKey() }, base, sup));
    } else {
      nodes.push(mEl("mrow", { key: nextKey() }, base));
    }
  };

  while (i < input.length) {
    const ch = input[i]!;
    if (/\s/.test(ch)) {
      i += 1;
      continue;
    }

    if (ch === "\\") {
      let end = i + 1;
      if (end < input.length && !/[A-Za-z]/.test(input[end]!)) {
        end += 1;
      } else {
        while (end < input.length && /[A-Za-z]/.test(input[end]!)) end += 1;
      }
      const cmd = input.slice(i, end);
      i = end;

      // Matrix environments (`\begin{pmatrix}...\end{pmatrix}`)
      if (cmd === "\\begin") {
        const envGrp = readGroup(input, i);
        const envName = envGrp.content.trim();
        const endToken = `\\end{${envName}}`;
        const closeIdx = input.indexOf(endToken, envGrp.end);
        const body = closeIdx >= 0 ? input.slice(envGrp.end, closeIdx) : input.slice(envGrp.end);
        i = closeIdx >= 0 ? closeIdx + endToken.length : input.length;

        const delims = MATRIX_DELIMITERS[envName];
        if (delims) {
          const rows = splitMatrixRows(body);
          const tableNode = mEl(
            "mtable",
            { columnspacing: "0.8em", rowspacing: "0.35em" },
            ...rows.map((cells, rIdx) =>
              mEl(
                "mtr",
                { key: `${keyPrefix}-r-${seq}-${rIdx}` },
                ...cells.map((cell, cIdx) =>
                  mEl(
                    "mtd",
                    { key: `${keyPrefix}-c-${seq}-${rIdx}-${cIdx}` },
                    mEl(
                      "mrow",
                      null,
                      ...parseMathNodes(cell, `${keyPrefix}-m-${seq}-${rIdx}-${cIdx}`),
                    ),
                  ),
                ),
              ),
            ),
          );
          const wrapped =
            delims[0] || delims[1]
              ? mEl(
                  "mrow",
                  null,
                  delims[0] ? mEl("mo", { stretchy: "true" }, delims[0]) : null,
                  tableNode,
                  delims[1] ? mEl("mo", { stretchy: "true" }, delims[1]) : null,
                )
              : tableNode;
          pushBaseWithScripts(wrapped);
          continue;
        }
        pushBaseWithScripts(
          mEl("mrow", null, ...parseMathNodes(body, `${keyPrefix}-env-${seq}`)),
        );
        continue;
      }

      if (cmd === "\\frac" || cmd === "\\tfrac" || cmd === "\\dfrac") {
        const num = readGroup(input, i);
        const den = readGroup(input, num.end);
        i = den.end;
        pushBaseWithScripts(
          mEl(
            "mfrac",
            null,
            mEl("mrow", null, ...parseMathNodes(num.content, `${keyPrefix}-n-${seq}`)),
            mEl("mrow", null, ...parseMathNodes(den.content, `${keyPrefix}-d-${seq}`)),
          ),
        );
        continue;
      }

      if (cmd === "\\sqrt") {
        i = skipWhitespace(input, i);
        let rootDegree: string | null = null;
        if (input[i] === "[") {
          const closeBracket = input.indexOf("]", i + 1);
          if (closeBracket > i) {
            rootDegree = input.slice(i + 1, closeBracket);
            i = closeBracket + 1;
          }
        }
        const arg = readGroup(input, i);
        i = arg.end;
        const inner = mEl("mrow", null, ...parseMathNodes(arg.content, `${keyPrefix}-r-${seq}`));
        pushBaseWithScripts(
          rootDegree
            ? mEl(
                "mroot",
                null,
                inner,
                mEl("mrow", null, ...parseMathNodes(rootDegree, `${keyPrefix}-deg-${seq}`)),
              )
            : mEl("msqrt", null, inner),
        );
        continue;
      }

      // Accents (`\hat`, `\dot`, `\ddot`, `\vec`, `\bar`, `\tilde`) parsed recursively
      const accentGlyph = ACCENT_GLYPHS[cmd];
      if (accentGlyph) {
        const arg = readGroup(input, i);
        i = arg.end;
        pushBaseWithScripts(
          mEl(
            "mover",
            { accent: "true" },
            mEl("mrow", null, ...parseMathNodes(arg.content, `${keyPrefix}-acc-${seq}`)),
            mEl("mo", null, accentGlyph),
          ),
        );
        continue;
      }

      // Extensible arrow with label (`\xrightarrow{label}`)
      if (cmd === "\\xrightarrow") {
        const arg = readGroup(input, i);
        i = arg.end;
        pushBaseWithScripts(
          mEl(
            "mover",
            null,
            mEl("mo", { stretchy: "true" }, "⟶"),
            mEl("mrow", null, ...parseMathNodes(arg.content, `${keyPrefix}-arr-${seq}`)),
          ),
        );
        continue;
      }

      // Styling wrappers parsed recursively so `\boldsymbol{\Sigma}` -> bold Σ (never raw `\Sigma`!)
      if (cmd === "\\boldsymbol" || cmd === "\\mathbf") {
        const arg = readGroup(input, i);
        i = arg.end;
        pushBaseWithScripts(
          mEl(
            "mstyle",
            { mathvariant: "bold" },
            mEl("mrow", null, ...parseMathNodes(arg.content, `${keyPrefix}-b-${seq}`)),
          ),
        );
        continue;
      }

      if (cmd === "\\mathcal") {
        const arg = readGroup(input, i);
        i = arg.end;
        pushBaseWithScripts(mEl("mi", { mathvariant: "script" }, arg.content));
        continue;
      }

      if (cmd === "\\mathrm" || cmd === "\\text" || cmd === "\\operatorname") {
        const arg = readGroup(input, i);
        i = arg.end;
        if (arg.content.includes("\\")) {
          pushBaseWithScripts(
            mEl(
              "mstyle",
              { mathvariant: "normal" },
              mEl("mrow", null, ...parseMathNodes(arg.content, `${keyPrefix}-rm-${seq}`)),
            ),
          );
        } else {
          pushBaseWithScripts(mEl("mi", { mathvariant: "normal" }, arg.content));
        }
        continue;
      }

      const mapped = LATEX_SYMBOLS[cmd];
      if (mapped !== undefined) {
        if (mapped.length === 0) continue;
        if (/^[\s\u2001-\u200a]+$/.test(mapped)) {
          nodes.push(mEl("mtext", { key: nextKey() }, mapped));
          continue;
        }
        const isFn = /^[a-z]{2,}$/.test(mapped);
        const isOp = /^[·×°±∓≈≡≤≥≠→⟶∫∑∏{}]$/.test(mapped);
        pushBaseWithScripts(
          isOp
            ? mEl("mo", null, mapped)
            : isFn
              ? mEl("mi", { mathvariant: "normal" }, mapped)
              : mEl("mi", null, mapped),
        );
        continue;
      }

      // Unknown escape fallback: strip leading backslash so raw `\` never leaks
      const stripped = cmd.slice(1);
      if (stripped.length > 0 && !/^[!,:;]$/.test(stripped)) {
        pushBaseWithScripts(mEl("mi", null, stripped));
      }
      continue;
    }

    if (ch === "{") {
      const grp = readGroup(input, i);
      i = grp.end;
      pushBaseWithScripts(
        mEl("mrow", null, ...parseMathNodes(grp.content, `${keyPrefix}-g-${seq}`)),
      );
      continue;
    }

    if (/[0-9]/.test(ch)) {
      let end = i + 1;
      while (end < input.length && /[0-9.]/.test(input[end]!)) end += 1;
      const numText = input.slice(i, end);
      i = end;
      pushBaseWithScripts(mEl("mn", null, numText));
      continue;
    }

    if (/[A-Za-z]/.test(ch)) {
      i += 1;
      pushBaseWithScripts(mEl("mi", null, ch));
      continue;
    }

    i += 1;
    pushBaseWithScripts(mEl("mo", null, ch));
  }

  return nodes;
}

export interface ScientificEquationProps {
  readonly latex: string;
  readonly inline?: boolean;
  readonly label?: string;
  readonly className?: string;
}

/**
 * Accessible native MathML scientific equation renderer styled with STIX Two Text
 * and Catppuccin `--fm-*` tokens (never displays raw unparsed LaTeX to users).
 */
export function ScientificEquation({
  latex,
  inline = false,
  label,
  className,
}: ScientificEquationProps) {
  const rendered = parseMathNodes(latex);
  if (inline) {
    return mEl(
      "math",
      {
        "aria-label": label ?? latex,
        className: cn("font-serif text-fm-primary", className),
        display: "inline",
      },
      mEl("mrow", null, ...rendered),
    );
  }
  return (
    <div
      className={cn(
        "overflow-x-auto rounded-fm-input border border-fm-border-subtle bg-fm-field px-fm-3 py-fm-2 text-center",
        className,
      )}
      data-slot="scientific-equation"
    >
      {mEl(
        "math",
        {
          "aria-label": label ?? latex,
          className: "font-serif text-sm leading-relaxed text-fm-primary",
          display: "block",
        },
        mEl("mrow", null, ...rendered),
      )}
    </div>
  );
}
