import {
  autocompletion,
  type Completion,
  type CompletionContext,
  type CompletionResult,
  type CompletionSource,
} from "@codemirror/autocomplete";
import { syntaxTree } from "@codemirror/language";
import type { EditorState, Extension } from "@codemirror/state";
import { hoverTooltip, type Tooltip } from "@codemirror/view";

import type {
  AttributeSpec,
  CommandSpec,
  DslSchema,
  ParamSpec,
  QuantitySchemaEntry,
  ScriptMaterialCatalogItem,
} from "./scriptEditorStore";

export interface DslHoverInfo {
  readonly from: number;
  readonly to: number;
  readonly kind: "command" | "attribute" | "param";
  readonly title: string;
  readonly signature?: string;
  readonly unit?: string;
  readonly physicsSymbol?: string;
  readonly domain?: string;
  readonly summary: string;
  readonly detail?: string;
}

interface DocumentSymbols {
  readonly fmAlias: string;
  readonly varTypes: ReadonlyMap<string, string>;
}

const PHYSICS_SYMBOLS: Readonly<Record<string, string>> = {
  Ms: "M_s",
  Aex: "A_ex",
  alpha: "α",
  Ku1: "K_u1",
  Ku2: "K_u2",
  Kc1: "K_c1",
  Kc2: "K_c2",
  Kc3: "K_c3",
  Dbulk: "D_bulk",
  Dind: "D_ind",
  dbulk: "D_bulk",
  dind: "D_ind",
  b_ext: "B_ext",
  B_ext: "B_ext",
  tolT: "tol_B",
  tolA: "tol_H",
  dt: "Δt",
  fix_dt: "Δt",
  hmax: "h_max",
  maximum_element_size: "h_max",
};

const UNIT_CONSTANTS: readonly {
  readonly name: string;
  readonly detail: string;
  readonly info: string;
}[] = [
  { name: "NM", detail: "1e-9 m", info: "Nanometer scale factor (10^-9 m)." },
  { name: "UM", detail: "1e-6 m", info: "Micrometer scale factor (10^-6 m)." },
  { name: "MM", detail: "1e-3 m", info: "Millimeter scale factor (10^-3 m)." },
  { name: "NS", detail: "1e-9 s", info: "Nanosecond scale factor (10^-9 s)." },
  { name: "PS", detail: "1e-12 s", info: "Picosecond scale factor (10^-12 s)." },
  { name: "GHZ", detail: "1e9 Hz", info: "Gigahertz frequency factor (10^9 Hz)." },
  { name: "MT", detail: "1e-3 T", info: "Millitesla magnetic flux density factor (10^-3 T)." },
  { name: "MU0", detail: "4π×10^-7 H/m", info: "Vacuum magnetic permeability μ₀ in H/m." },
];

function escapeRegExp(value: string): string {
  return value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

/**
 * Infers `fullmag` module alias and handle variable types statically from the
 * script source without executing Python.
 */
export function inferDocumentSymbols(docText: string): DocumentSymbols {
  let fmAlias = "fm";
  const importAliasMatch = /^\s*import\s+fullmag\s+as\s+([A-Za-z_]\w*)/m.exec(
    docText,
  );
  if (importAliasMatch?.[1]) {
    fmAlias = importAliasMatch[1];
  } else if (/^\s*import\s+fullmag\b/m.test(docText)) {
    fmAlias = "fullmag";
  }

  const varTypes = new Map<string, string>();
  const escapedFm = escapeRegExp(fmAlias);
  const studyRe = new RegExp(
    `^\\s*([A-Za-z_]\\w*)\\s*=\\s*(?:${escapedFm}\\.)?(?:study|Study)\\s*\\(`,
    "gm",
  );
  for (const match of docText.matchAll(studyRe)) {
    if (match[1]) varTypes.set(match[1], "study");
  }

  const studyVars = [...varTypes.entries()]
    .filter(([, kind]) => kind === "study")
    .map(([name]) => name);
  const studyAlternation =
    studyVars.length > 0
      ? studyVars.map(escapeRegExp).join("|")
      : "study";

  const magnetRe = new RegExp(
    `^\\s*([A-Za-z_]\\w*)\\s*=\\s*(?:(?:${studyAlternation})\\.(?:geometry|magnet|add_magnet)|(?:${escapedFm}\\.)?(?:geometry|add_magnet|Magnet))\\s*\\(`,
    "gm",
  );
  for (const match of docText.matchAll(magnetRe)) {
    if (match[1]) varTypes.set(match[1], "MagnetHandle");
  }

  const solidRe = new RegExp(
    `^\\s*([A-Za-z_]\\w*)\\s*=\\s*(?:(?:${studyAlternation})\\.(?:solid|conductor|geometry_object|antenna_object)|(?:${escapedFm}\\.)?(?:solid|conductor|geometry_object|antenna_object))\\s*\\(`,
    "gm",
  );
  for (const match of docText.matchAll(solidRe)) {
    if (match[1]) varTypes.set(match[1], "SolidHandle");
  }

  const stagesAliasRe = new RegExp(
    `^\\s*([A-Za-z_]\\w*)\\s*=\\s*(?:${studyAlternation})\\.stages\\b(?!\\s*\\()`,
    "gm",
  );
  for (const match of docText.matchAll(stagesAliasRe)) {
    if (match[1]) varTypes.set(match[1], "study.stages");
  }

  const relaxStageRe = new RegExp(
    `^\\s*([A-Za-z_]\\w*)\\s*=\\s*(?:${studyAlternation})\\.stages\\.add_relax\\s*\\(`,
    "gm",
  );
  for (const match of docText.matchAll(relaxStageRe)) {
    if (match[1]) varTypes.set(match[1], "RelaxStageBuilder");
  }

  const runStageRe = new RegExp(
    `^\\s*([A-Za-z_]\\w*)\\s*=\\s*(?:${studyAlternation})\\.stages\\.add_run\\s*\\(`,
    "gm",
  );
  for (const match of docText.matchAll(runStageRe)) {
    if (match[1]) varTypes.set(match[1], "RunStageBuilder");
  }

  const magnetVars = [...varTypes.entries()]
    .filter(([, kind]) => kind === "MagnetHandle")
    .map(([name]) => name);
  if (magnetVars.length > 0) {
    const magAlt = magnetVars.map(escapeRegExp).join("|");
    const regionRe = new RegExp(
      `^\\s*([A-Za-z_]\\w*)\\s*=\\s*(?:${magAlt})\\.add_region\\s*\\(`,
      "gm",
    );
    for (const match of docText.matchAll(regionRe)) {
      if (match[1]) varTypes.set(match[1], "ObjectRegion");
    }
    const meshRe = new RegExp(
      `^\\s*([A-Za-z_]\\w*)\\s*=\\s*(?:${magAlt})\\.mesh\\b`,
      "gm",
    );
    for (const match of docText.matchAll(meshRe)) {
      if (match[1]) varTypes.set(match[1], "GeometryMeshHandle");
    }
  }

  const solidVars = [...varTypes.entries()]
    .filter(([, kind]) => kind === "SolidHandle")
    .map(([name]) => name);
  if (solidVars.length > 0) {
    const solidAlt = solidVars.map(escapeRegExp).join("|");
    const solidMeshRe = new RegExp(
      `^\\s*([A-Za-z_]\\w*)\\s*=\\s*(?:${solidAlt})\\.mesh\\b`,
      "gm",
    );
    for (const match of docText.matchAll(solidMeshRe)) {
      if (match[1]) varTypes.set(match[1], "GeometryMeshHandle");
    }
  }

  return { fmAlias, varTypes };
}

export function normalizeReceiverPath(
  rawReceiver: string,
  symbols: DocumentSymbols,
): string {
  const parts = rawReceiver.split(".").filter(Boolean);
  if (parts.length === 0) return "";

  const head = parts[0]!;
  const tail = parts.slice(1);

  if (head === symbols.fmAlias || head === "fm" || head === "fullmag") {
    return ["fm", ...tail].join(".");
  }

  const resolvedType = symbols.varTypes.get(head);
  if (resolvedType === "study" || head === "study") {
    return ["study", ...tail].join(".");
  }
  if (resolvedType === "study.stages") {
    return ["study.stages", ...tail].join(".");
  }
  if (resolvedType === "MagnetHandle") {
    if (tail.length === 0) return "MagnetHandle";
    if (tail[0] === "mesh") return ["GeometryMeshHandle", ...tail.slice(1)].join(".");
    return ["MagnetHandle", ...tail].join(".");
  }
  if (resolvedType === "SolidHandle") {
    if (tail.length === 0) return "SolidHandle";
    if (tail[0] === "mesh") return ["GeometryMeshHandle", ...tail.slice(1)].join(".");
    return ["SolidHandle", ...tail].join(".");
  }
  if (resolvedType === "ObjectRegion") {
    if (tail.length === 0) return "ObjectRegion";
    if (tail[0] === "material") {
      return ["ObjectRegionMaterialProxy", ...tail.slice(1)].join(".");
    }
    if (tail[0] === "mesh") {
      return ["GeometryMeshHandle", ...tail.slice(1)].join(".");
    }
    return ["ObjectRegion", ...tail].join(".");
  }
  if (resolvedType) {
    return [resolvedType, ...tail].join(".");
  }

  return parts.join(".");
}

function findQuantity(
  schema: DslSchema,
  quantityId: string | null | undefined,
): QuantitySchemaEntry | undefined {
  if (!quantityId) return undefined;
  return schema.quantities.find((q) => q.id === quantityId);
}

export function resolveCommandSpec(
  schema: DslSchema,
  rawCallee: string,
  symbols: DocumentSymbols,
): CommandSpec | null {
  const normalized = normalizeReceiverPath(rawCallee, symbols);
  const direct = schema.commands[normalized];
  if (direct) return direct;

  // Callable handle proxies (e.g. `film.mesh(hmax=...)` -> `GeometryMeshHandle.configure`).
  if (normalized === "GeometryMeshHandle") {
    const meshConfigure = schema.commands["GeometryMeshHandle.configure"];
    if (meshConfigure) return meshConfigure;
  }

  if (!rawCallee.includes(".")) {
    const fmDirect = schema.commands[`fm.${rawCallee}`];
    if (fmDirect) return fmDirect;
    for (const cmd of Object.values(schema.commands)) {
      if (cmd.aliases?.includes(rawCallee) || cmd.name === rawCallee) {
        return cmd;
      }
    }
  } else {
    for (const cmd of Object.values(schema.commands)) {
      if (cmd.aliases?.includes(normalized)) {
        return cmd;
      }
    }
  }

  return null;
}

export function resolveAttributeSpec(
  schema: DslSchema,
  rawTarget: string,
  symbols: DocumentSymbols,
): AttributeSpec | null {
  const normalized = normalizeReceiverPath(rawTarget, symbols);
  const direct = schema.attributes[normalized];
  if (direct) return direct;

  const dotIdx = normalized.lastIndexOf(".");
  if (dotIdx > 0) {
    const attrName = normalized.slice(dotIdx + 1);
    const owner = normalized.slice(0, dotIdx);
    for (const attr of Object.values(schema.attributes)) {
      if (attr.owner === owner && attr.name === attrName) {
        return attr;
      }
    }
  }

  return null;
}

export function formatCommandSignature(cmd: CommandSpec): string {
  const visibleParams = cmd.params.filter(
    (p) => p.name !== "self" && p.name !== "cls",
  );
  const formatted = visibleParams.slice(0, 6).map((p) => {
    const suffix = p.default_repr ? `=${p.default_repr}` : "";
    return `${p.name}${suffix}`;
  });
  if (visibleParams.length > 6) {
    formatted.push("...");
  }
  return `${cmd.id}(${formatted.join(", ")})`;
}

function formatParamDetail(
  param: ParamSpec,
  quantity?: QuantitySchemaEntry,
): string {
  const parts: string[] = [];
  const unit = param.unit ?? quantity?.unit;
  if (unit) parts.push(`[${unit}]`);
  const symbol = PHYSICS_SYMBOLS[param.name];
  if (symbol) parts.push(symbol);
  if (param.annotation) parts.push(param.annotation);
  if (param.default_repr !== undefined && param.default_repr !== null) {
    parts.push(`= ${param.default_repr}`);
  } else if (param.required) {
    parts.push("(required)");
  }
  return parts.join(" ");
}

function formatParamInfo(
  param: ParamSpec,
  quantity?: QuantitySchemaEntry,
): string {
  const lines: string[] = [];
  if (param.meaning) lines.push(param.meaning);
  if (quantity) {
    lines.push(`${quantity.label} [${quantity.unit}] — ${quantity.description}`);
  }
  if (param.validation) lines.push(`Validation: ${param.validation}`);
  const bounds: string[] = [];
  if (param.min !== undefined && param.min !== null) {
    bounds.push(param.exclusive_min ? `> ${param.min}` : `>= ${param.min}`);
  }
  if (param.max !== undefined && param.max !== null) {
    bounds.push(`<= ${param.max}`);
  }
  if (bounds.length > 0) lines.push(`Range: ${bounds.join(", ")}`);
  return lines.join("\n");
}

interface EnclosingCallContext {
  readonly callee: string;
  readonly argListStart: number;
  readonly usedKeywords: ReadonlySet<string>;
  readonly activeKwargValueFor: string | null;
  readonly prefixFrom: number;
  readonly prefix: string;
}

function collectUsedKeywords(argSlice: string): Set<string> {
  const used = new Set<string>();
  let depth = 0;
  let quote: string | null = null;
  let segmentStart = 0;

  const inspectSegment = (seg: string): void => {
    const match = /^\s*([A-Za-z_]\w*)\s*=(?!=)/.exec(seg);
    if (match?.[1]) {
      used.add(match[1]);
    }
  };

  for (let i = 0; i < argSlice.length; i += 1) {
    const ch = argSlice[i]!;
    if (quote) {
      if (ch === "\\" && i + 1 < argSlice.length) {
        i += 1;
        continue;
      }
      if (ch === quote) quote = null;
      continue;
    }
    if (ch === "'" || ch === '"') {
      quote = ch;
    } else if (ch === "(" || ch === "[" || ch === "{") {
      depth += 1;
    } else if (ch === ")" || ch === "]" || ch === "}") {
      depth = Math.max(0, depth - 1);
    } else if (ch === "," && depth === 0) {
      inspectSegment(argSlice.slice(segmentStart, i));
      segmentStart = i + 1;
    }
  }
  inspectSegment(argSlice.slice(segmentStart));
  return used;
}

function findEnclosingCallContext(
  state: EditorState,
  pos: number,
): EnclosingCallContext | null {
  const docText = state.doc.toString();

  // First try @lezer/python syntax tree for exact call boundary resolution.
  const tree = syntaxTree(state);
  let node: ReturnType<typeof tree.resolveInner> | null = tree.resolveInner(
    pos,
    -1,
  );
  let calleeFromTree: string | null = null;
  let argListStartFromTree: number | null = null;

  while (node) {
    if (node.name === "ArgList" && node.parent?.name === "CallExpression") {
      const hasClosingParen =
        node.to > node.from && docText[node.to - 1] === ")";
      const insideArgList = hasClosingParen
        ? pos > node.from && pos < node.to
        : pos > node.from && pos <= node.to;
      if (insideArgList) {
        const calleeNode = node.parent.firstChild;
        if (calleeNode && calleeNode.to <= node.from) {
          calleeFromTree = docText.slice(calleeNode.from, calleeNode.to).trim();
          argListStartFromTree = node.from;
          break;
        }
      }
    }
    node = node.parent;
  }

  let callee = calleeFromTree;
  let openParenPos = argListStartFromTree;

  // Error-tolerant backward scan fallback for unclosed incomplete calls like
  // `study.stages.add_relax(tol` where Lezer emits an error node.
  if (callee === null || openParenPos === null) {
    let parenDepth = 0;
    let bracketDepth = 0;
    let braceDepth = 0;
    let foundParen = -1;

    for (let i = pos - 1; i >= 0; i -= 1) {
      const ch = docText[i]!;
      if (ch === ")") parenDepth += 1;
      else if (ch === "(") {
        if (parenDepth === 0 && bracketDepth === 0 && braceDepth === 0) {
          foundParen = i;
          break;
        }
        parenDepth = Math.max(0, parenDepth - 1);
      } else if (ch === "]") bracketDepth += 1;
      else if (ch === "[") bracketDepth = Math.max(0, bracketDepth - 1);
      else if (ch === "}") braceDepth += 1;
      else if (ch === "{") braceDepth = Math.max(0, braceDepth - 1);
    }

    if (foundParen < 0) return null;

    const beforeParen = docText.slice(0, foundParen);
    const calleeMatch = /([A-Za-z_]\w*(?:\.[A-Za-z_]\w*)*)\s*$/.exec(
      beforeParen,
    );
    if (!calleeMatch?.[1]) return null;

    callee = calleeMatch[1];
    openParenPos = foundParen;
  }

  const insideBeforeCursor = docText.slice(openParenPos + 1, pos);
  const usedKeywords = collectUsedKeywords(insideBeforeCursor);

  // Extract current argument segment after the last top-level comma (quote-aware).
  let depth = 0;
  let quote: string | null = null;
  let lastComma = -1;
  for (let i = 0; i < insideBeforeCursor.length; i += 1) {
    const ch = insideBeforeCursor[i]!;
    if (quote) {
      if (ch === "\\" && i + 1 < insideBeforeCursor.length) {
        i += 1;
        continue;
      }
      if (ch === quote) quote = null;
      continue;
    }
    if (ch === "'" || ch === '"') {
      quote = ch;
    } else if (ch === "(" || ch === "[" || ch === "{") {
      depth += 1;
    } else if (ch === ")" || ch === "]" || ch === "}") {
      depth = Math.max(0, depth - 1);
    } else if (ch === "," && depth === 0) {
      lastComma = i;
    }
  }
  const currentSegment = insideBeforeCursor.slice(lastComma + 1);

  const kwargValueMatch = /^\s*([A-Za-z_]\w*)\s*=\s*["']?([\w.-]*)$/.exec(
    currentSegment,
  );
  if (kwargValueMatch?.[1]) {
    const prefix = kwargValueMatch[2] ?? "";
    const rawAfterEq = currentSegment.slice(currentSegment.indexOf("=") + 1);
    const trimmedOffset = rawAfterEq.length - rawAfterEq.trimStart().length;
    const eqIndex = currentSegment.indexOf("=");
    const segmentAbsStart = openParenPos + 1 + lastComma + 1;
    return {
      callee,
      argListStart: openParenPos,
      usedKeywords,
      activeKwargValueFor: kwargValueMatch[1],
      prefixFrom: segmentAbsStart + eqIndex + 1 + trimmedOffset,
      prefix,
    };
  }

  const kwargNameMatch = /^\s*([A-Za-z_]\w*)?$/.exec(currentSegment);
  if (kwargNameMatch) {
    const prefix = kwargNameMatch[1] ?? "";
    return {
      callee,
      argListStart: openParenPos,
      usedKeywords,
      activeKwargValueFor: null,
      prefixFrom: pos - prefix.length,
      prefix,
    };
  }

  return null;
}

function buildEnumValueCompletions(
  schema: DslSchema,
  param: ParamSpec,
  from: number,
): CompletionResult | null {
  const enumSpec = param.choices_ref
    ? schema.enums[param.choices_ref]
    : undefined;
  const rawValues =
    param.choices && param.choices.length > 0
      ? param.choices
      : (enumSpec?.values ?? []);

  if (rawValues.length === 0) return null;

  const options: Completion[] = rawValues.map((val) => {
    const rendered = typeof val === "string" ? `"${val}"` : String(val);
    const labelText = enumSpec?.labels?.[String(val)];
    return {
      label: rendered,
      type: "enum",
      detail: labelText ?? param.name,
      info: enumSpec?.description ?? param.meaning ?? undefined,
    };
  });

  return {
    from,
    options,
    validFor: /^["']?[\w.-]*["']?$/,
  };
}

function summarizeMaterialCatalogItem(item: ScriptMaterialCatalogItem): string {
  const props = item.properties ?? {};
  const parts: string[] = [];
  if (typeof props.Ms === "number" && Number.isFinite(props.Ms) && props.Ms > 0) {
    parts.push(`Ms=${(props.Ms / 1e3).toFixed(0)} kA/m`);
  }
  if (typeof props.Aex === "number" && Number.isFinite(props.Aex) && props.Aex > 0) {
    parts.push(`Aex=${(props.Aex * 1e12).toFixed(1)} pJ/m`);
  }
  if (typeof props.alpha === "number" && Number.isFinite(props.alpha)) {
    parts.push(`α=${props.alpha}`);
  }
  if (typeof props.density_kg_m3 === "number" && Number.isFinite(props.density_kg_m3) && parts.length === 0) {
    parts.push(`ρ=${props.density_kg_m3} kg/m³`);
  }
  return parts.join(" · ") || item.materialClass || item.kind;
}

function buildMaterialLibraryCompletions(
  normalizedReceiver: string,
  from: number,
  materials: readonly ScriptMaterialCatalogItem[],
): CompletionResult | null {
  if (materials.length === 0) return null;

  if (normalizedReceiver === "fm.materials") {
    const options: Completion[] = [
      {
        label: "builtins",
        type: "namespace",
        detail: "fm.materials.builtins.<family>",
        info: "Verified read-only built-in material catalog.",
        boost: 20,
      },
    ];
    const seenFamilies = new Set<string>(["builtins"]);
    for (const item of materials) {
      if (!item.family || seenFamilies.has(item.family)) continue;
      seenFamilies.add(item.family);
      options.push({
        label: item.family,
        type: "namespace",
        detail: `${item.name} (${summarizeMaterialCatalogItem(item)})`,
        info: item.summary ?? `Material family ${item.family} (use .v1 or published version).`,
        boost: 15,
      });
    }
    return { from, options, validFor: /^[\w]*$/ };
  }

  if (normalizedReceiver === "fm.materials.builtins") {
    const options: Completion[] = [];
    const seen = new Set<string>();
    for (const item of materials) {
      if (item.kind !== "builtin" || !item.family || seen.has(item.family)) continue;
      seen.add(item.family);
      options.push({
        label: item.family,
        type: "constant",
        detail: summarizeMaterialCatalogItem(item),
        info: `${item.name}${item.summary ? ` — ${item.summary}` : ""}`,
        boost: 16,
      });
    }
    return options.length > 0 ? { from, options, validFor: /^[\w]*$/ } : null;
  }

  if (normalizedReceiver.startsWith("fm.materials.")) {
    const family = normalizedReceiver.slice("fm.materials.".length);
    if (!family || family.includes(".")) return null;
    const options: Completion[] = [];
    const seenVersions = new Set<string>();
    for (const item of materials) {
      if (item.family !== family) continue;
      const versionKey = item.version ?? (item.kind === "builtin" ? "v1" : null);
      if (!versionKey || seenVersions.has(versionKey)) continue;
      seenVersions.add(versionKey);
      options.push({
        label: versionKey,
        type: "constant",
        detail: `${item.name} · ${summarizeMaterialCatalogItem(item)}`,
        info: item.summary ?? `Material version ${family}.${versionKey}`,
        boost: item.kind === "published" ? 18 : 14,
      });
    }
    return options.length > 0 ? { from, options, validFor: /^[\w]*$/ } : null;
  }

  return null;
}

function buildDotCompletions(
  schema: DslSchema,
  receiverExpr: string,
  from: number,
  symbols: DocumentSymbols,
  materials: readonly ScriptMaterialCatalogItem[] = [],
): CompletionResult | null {
  const normalizedReceiver = normalizeReceiverPath(receiverExpr, symbols);
  if (!normalizedReceiver) return null;

  const materialResult = buildMaterialLibraryCompletions(
    normalizedReceiver,
    from,
    materials,
  );
  if (materialResult) return materialResult;

  const prefixDot = `${normalizedReceiver}.`;
  const options: Completion[] = [];
  const seenLabels = new Set<string>();

  // 1. Direct child commands, aliases (e.g. MagnetHandle.mesh), and synthesized sub-namespaces
  const subNamespaces = new Set<string>();
  for (const cmd of Object.values(schema.commands)) {
    const matchingPaths = [cmd.id, ...(cmd.aliases ?? [])];
    for (const candidatePath of matchingPaths) {
      if (!candidatePath.startsWith(prefixDot)) continue;
      const remainder = candidatePath.slice(prefixDot.length);
      const nextDot = remainder.indexOf(".");
      if (nextDot > 0) {
        subNamespaces.add(remainder.slice(0, nextDot));
        continue;
      }
      if (seenLabels.has(remainder)) continue;
      seenLabels.add(remainder);
      options.push({
        label: remainder,
        type: /^[A-Z]/.test(remainder) ? "class" : "method",
        detail: formatCommandSignature(cmd),
        info: cmd.summary || undefined,
        boost: 10,
      });
    }
  }

  for (const ns of subNamespaces) {
    if (seenLabels.has(ns)) continue;
    seenLabels.add(ns);
    options.push({
      label: ns,
      type: "namespace",
      detail: `${normalizedReceiver}.${ns}.*`,
      info: `Fullmag ${ns} namespace`,
      boost: 15,
    });
  }

  if (normalizedReceiver === "fm" && materials.length > 0 && !seenLabels.has("materials")) {
    seenLabels.add("materials");
    options.push({
      label: "materials",
      type: "namespace",
      detail: "fm.materials.<family>.<version>",
      info: "Fullmag Material Library (verified built-ins and published user material versions).",
      boost: 16,
    });
  }

  // 2. Mutable handle attributes (e.g. MagnetHandle.Ms, SolidHandle.elasticity)
  for (const attr of Object.values(schema.attributes)) {
    if (attr.owner !== normalizedReceiver) continue;
    if (seenLabels.has(attr.name)) continue;
    seenLabels.add(attr.name);
    const quantity = findQuantity(schema, attr.quantity_id);
    const unit = attr.unit ?? quantity?.unit;
    const symbol = PHYSICS_SYMBOLS[attr.name];
    const detailParts = [
      unit ? `[${unit}]` : null,
      symbol ?? null,
      attr.annotation ?? null,
    ].filter(Boolean);
    options.push({
      label: attr.name,
      type: "property",
      detail: detailParts.join(" ") || attr.domain,
      info: attr.summary || undefined,
      boost: 12,
    });
  }

  if (options.length === 0) return null;

  // Return unfiltered options so CodeMirror handles prefix matching and
  // Backspace cache reuse cleanly under `validFor`.
  return {
    from,
    options,
    validFor: /^[\w]*$/,
  };
}

/**
 * Non-executing CodeMirror 6 completion source backed by `@lezer/python` and
 * `dsl_schema.v1`.
 */
export function createDslCompletionSource(
  getSchema: () => DslSchema | null,
  getMaterialLibrary?: () => readonly ScriptMaterialCatalogItem[],
): CompletionSource {
  return (context: CompletionContext): CompletionResult | null => {
    const schema = getSchema();
    if (!schema) return null;

    const docText = context.state.doc.toString();
    const symbols = inferDocumentSymbols(docText);

    // 1. Dot member completion (`fm.`, `fm.materials.`, `study.stages.add_`, `m.Ms`)
    const memberMatch = context.matchBefore(
      /[A-Za-z_]\w*(?:\.[A-Za-z_]\w*)*\.[A-Za-z_0-9]*/,
    );
    if (memberMatch) {
      const lastDot = memberMatch.text.lastIndexOf(".");
      const receiver = memberMatch.text.slice(0, lastDot);
      const result = buildDotCompletions(
        schema,
        receiver,
        memberMatch.from + lastDot + 1,
        symbols,
        getMaterialLibrary?.() ?? [],
      );
      if (result) return result;
    }

    // 2. Call-site keyword arguments & enum values (`fm.Box(size=...)`, `add_relax(tol...)`)
    const callCtx = findEnclosingCallContext(context.state, context.pos);
    if (callCtx) {
      const cmd = resolveCommandSpec(schema, callCtx.callee, symbols);
      if (cmd) {
        if (callCtx.activeKwargValueFor) {
          const param = cmd.params.find(
            (p) => p.name === callCtx.activeKwargValueFor,
          );
          if (param) {
            return buildEnumValueCompletions(schema, param, callCtx.prefixFrom);
          }
          return null;
        }

        if (callCtx.prefix.length > 0 || context.explicit) {
          const options: Completion[] = [];
          for (const param of cmd.params) {
            if (
              param.name === "self" ||
              param.name === "cls" ||
              param.kind === "var_keyword" ||
              param.kind === "var_positional"
            ) {
              continue;
            }
            if (callCtx.usedKeywords.has(param.name)) continue;
            const quantity = findQuantity(schema, param.quantity_id);
            options.push({
              label: param.name,
              apply: `${param.name}=`,
              type: "property",
              detail: formatParamDetail(param, quantity),
              info: formatParamInfo(param, quantity) || undefined,
              boost: param.required ? 25 : 10,
            });
          }
          if (options.length > 0) {
            return {
              from: callCtx.prefixFrom,
              options,
              validFor: /^[\w]*$/,
            };
          }
        }
      }
    }

    // 3. Bare identifier completion (flat API aliases + Fullmag SI scale constants)
    const word = context.matchBefore(/[A-Za-z_]\w*/);
    if (!word && !context.explicit) return null;
    if (word && word.text.length < 2 && !context.explicit) return null;

    const from = word ? word.from : context.pos;
    const options: Completion[] = [];
    const seen = new Set<string>();

    for (const cmd of Object.values(schema.commands)) {
      if (!cmd.id.startsWith("fm.")) continue;
      if (seen.has(cmd.name)) continue;
      seen.add(cmd.name);
      options.push({
        label: cmd.name,
        type: /^[A-Z]/.test(cmd.name) ? "class" : "function",
        detail: formatCommandSignature(cmd),
        info: cmd.summary || undefined,
        boost: 5,
      });
    }

    for (const unit of UNIT_CONSTANTS) {
      if (seen.has(unit.name)) continue;
      seen.add(unit.name);
      options.push({
        label: unit.name,
        type: "constant",
        detail: unit.detail,
        info: unit.info,
        boost: 4,
      });
    }

    if (options.length === 0) return null;
    return {
      from,
      options,
      validFor: /^[\w]*$/,
    };
  };
}

function findWordBounds(
  docText: string,
  pos: number,
): { readonly from: number; readonly to: number; readonly word: string } | null {
  const isIdent = (ch: string | undefined): boolean =>
    ch !== undefined && /[A-Za-z0-9_]/.test(ch);

  let start = pos;
  let end = pos;
  if (!isIdent(docText[start]) && start > 0 && isIdent(docText[start - 1])) {
    start -= 1;
    end = start;
  }
  if (!isIdent(docText[start])) return null;

  while (start > 0 && isIdent(docText[start - 1])) start -= 1;
  while (end < docText.length && isIdent(docText[end])) end += 1;
  return { from: start, to: end, word: docText.slice(start, end) };
}

/**
 * Pure hover metadata resolver used by `createDslHoverTooltip` and unit tests.
 */
export function resolveDslHoverInfo(
  state: EditorState,
  pos: number,
  schema: DslSchema,
): DslHoverInfo | null {
  const docText = state.doc.toString();
  const wordBounds = findWordBounds(docText, pos);
  if (!wordBounds) return null;

  const symbols = inferDocumentSymbols(docText);

  // 1. Check if hovering a keyword argument inside a known DSL call (`tolT=1e-4`)
  const afterWord = docText.slice(wordBounds.to);
  if (/^\s*=(?!=)/.test(afterWord)) {
    const callCtx = findEnclosingCallContext(state, wordBounds.from);
    if (callCtx) {
      const cmd = resolveCommandSpec(schema, callCtx.callee, symbols);
      const param = cmd?.params.find((p) => p.name === wordBounds.word);
      if (cmd && param) {
        const quantity = findQuantity(schema, param.quantity_id);
        return {
          from: wordBounds.from,
          to: wordBounds.to,
          kind: "param",
          title: `${cmd.id}.${param.name}`,
          signature: formatParamDetail(param, quantity),
          unit: param.unit ?? quantity?.unit ?? undefined,
          physicsSymbol: PHYSICS_SYMBOLS[param.name],
          domain: cmd.domain,
          summary:
            param.meaning ??
            quantity?.description ??
            `Parameter of ${cmd.id}`,
          detail: param.validation ?? undefined,
        };
      }
    }
  }

  // 2. Check dotted expression ending at `wordBounds.to` (e.g. `fm.Box`, `study.stages.add_relax`, `m.Ms`)
  let dottedStart = wordBounds.from;
  while (dottedStart > 0 && /[A-Za-z0-9_.]/.test(docText[dottedStart - 1]!)) {
    dottedStart -= 1;
  }
  const dottedExpr = docText.slice(dottedStart, wordBounds.to);

  const cmd = resolveCommandSpec(schema, dottedExpr, symbols);
  if (cmd) {
    return {
      from: dottedStart,
      to: wordBounds.to,
      kind: "command",
      title: cmd.id,
      signature: formatCommandSignature(cmd),
      domain: cmd.domain,
      summary: cmd.summary || `Fullmag DSL command ${cmd.id}`,
    };
  }

  const attr = resolveAttributeSpec(schema, dottedExpr, symbols);
  if (attr) {
    const quantity = findQuantity(schema, attr.quantity_id);
    return {
      from: dottedStart,
      to: wordBounds.to,
      kind: "attribute",
      title: attr.id,
      signature: attr.annotation ?? undefined,
      unit: attr.unit ?? quantity?.unit ?? undefined,
      physicsSymbol: PHYSICS_SYMBOLS[attr.name],
      domain: attr.domain,
      summary: attr.summary || quantity?.description || `Attribute ${attr.id}`,
    };
  }

  return null;
}

export function createDslHoverTooltip(
  getSchema: () => DslSchema | null,
): Extension {
  return hoverTooltip((view, pos): Tooltip | null => {
    const schema = getSchema();
    if (!schema) return null;

    const info = resolveDslHoverInfo(view.state, pos, schema);
    if (!info) return null;

    return {
      pos: info.from,
      end: info.to,
      above: true,
      create() {
        const dom = document.createElement("div");
        dom.className = "cm-fm-hover-tooltip";

        const header = document.createElement("div");
        header.className = "cm-fm-hover-header";

        const title = document.createElement("span");
        title.className = "cm-fm-hover-title";
        title.textContent = info.physicsSymbol
          ? `${info.title} (${info.physicsSymbol})`
          : info.title;
        header.appendChild(title);

        if (info.unit) {
          const unit = document.createElement("span");
          unit.className = "cm-fm-hover-unit";
          unit.textContent = `[${info.unit}]`;
          header.appendChild(unit);
        }
        dom.appendChild(header);

        if (info.signature) {
          const sig = document.createElement("div");
          sig.className = "cm-fm-hover-signature";
          sig.textContent = info.signature;
          dom.appendChild(sig);
        }

        const summary = document.createElement("div");
        summary.className = "cm-fm-hover-summary";
        summary.textContent = info.summary;
        dom.appendChild(summary);

        if (info.detail) {
          const detail = document.createElement("div");
          detail.className = "cm-fm-hover-signature";
          detail.textContent = info.detail;
          dom.appendChild(detail);
        }

        return { dom };
      },
    };
  });
}

export function createDslAutocompleteExtension(
  getSchema: () => DslSchema | null,
  getMaterialLibrary?: () => readonly ScriptMaterialCatalogItem[],
): Extension {
  return [
    autocompletion({
      override: [createDslCompletionSource(getSchema, getMaterialLibrary)],
      activateOnTyping: true,
    }),
    createDslHoverTooltip(getSchema),
  ];
}
