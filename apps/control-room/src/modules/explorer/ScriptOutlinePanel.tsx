import {
  AlertCircle,
  AlertTriangle,
  Bookmark,
  Code2,
  Hash,
  Info,
} from "lucide-react";
import { useMemo } from "react";

import { isCenterModuleVisible } from "@/kernel/layout/layoutTypes";
import type { KernelApi } from "@/kernel/types";
import {
  resolveEntityScriptSpan,
  scriptEditorStore,
  useScriptEditorState,
  utf16OffsetToUtf8ByteOffset,
  utf8ByteOffsetToUtf16Offset,
  type ByteRange,
  type CellSection,
  type ConstDefinition,
  type DiagnosticSeverity,
  type ScriptEditorState,
} from "@/modules/script-editor/public";
import { Button } from "@/shared/ui/Button";

import type { ExplorerNode } from "./explorerTypes";

export interface ScriptJumpTarget {
  readonly byteStart: number;
  readonly byteEnd?: number;
  readonly line?: number;
  readonly source: "outline" | "explorer";
}

export interface ModelNodeScriptTarget {
  readonly byteStart: number;
  readonly byteEnd: number;
  readonly line?: number;
}

interface FallbackCellItem {
  readonly index: number;
  readonly title: string;
  readonly line: number;
  readonly span: ByteRange;
}

interface FallbackConstItem {
  readonly name: string;
  readonly line: number;
  readonly span: ByteRange;
  readonly usageCount: number;
}

function lineNumberAtByte(source: string, byteOffset: number): number | undefined {
  if (!source) return undefined;
  try {
    const utf16 = utf8ByteOffsetToUtf16Offset(source, byteOffset);
    let line = 1;
    for (let i = 0; i < utf16; i += 1) {
      if (source.charCodeAt(i) === 10) line += 1;
    }
    return line;
  } catch {
    return undefined;
  }
}

/**
 * Ensures the `script-editor` center surface is visible without collapsing an
 * active Split-Screen companion, focuses the center slot, and jumps the
 * CodeMirror cursor to the requested byte/line span.
 */
export function activateAndJumpToScript(
  kernel: KernelApi,
  target: ScriptJumpTarget,
): void {
  const layout = kernel.layout.get();
  if (!isCenterModuleVisible(layout, "script-editor")) {
    kernel.layout.setActiveViewportMainModule("script-editor");
  } else if (layout.viewportCompanion?.moduleId === "script-editor") {
    kernel.layout.setFocusedCenterPane("companion");
  } else if (layout.viewportCompanion) {
    kernel.layout.setFocusedCenterPane("primary");
  }
  kernel.layout.setFocusedSlot("viewport-main");

  scriptEditorStore.requestJumpToLocation({
    byteStart: target.byteStart,
    byteEnd: target.byteEnd,
    line: target.line,
    focusEditor: true,
    source: target.source,
  });
}

/**
 * Resolves the primary script source span corresponding to a Model Explorer
 * tree node (for `Go to Script`). Returns `null` when the script buffer has
 * no analyzed binding for the node.
 */
export function resolveModelNodeScriptTarget(
  node: Pick<
    ExplorerNode,
    | "id"
    | "objectId"
    | "regionId"
    | "stageId"
    | "monitorId"
    | "observableId"
    | "couplingId"
  >,
  state: ScriptEditorState,
): ModelNodeScriptTarget | null {
  const candidates = [
    node.objectId,
    node.regionId,
    node.stageId,
    node.monitorId,
    node.observableId,
    node.couplingId,
    node.id,
  ];

  const seen = new Set<string>();
  for (const candidate of candidates) {
    if (!candidate || seen.has(candidate)) continue;
    seen.add(candidate);
    const span = resolveEntityScriptSpan(state, candidate);
    if (!span) continue;
    const matchedCmd = state.analysis?.commands.find(
      (cmd) => cmd.span.start === span.start && cmd.span.end === span.end,
    );
    return {
      byteStart: span.start,
      byteEnd: span.end,
      line: matchedCmd?.start.line ?? lineNumberAtByte(state.bufferSource, span.start),
    };
  }

  return null;
}

function scanFallbackCells(source: string): readonly FallbackCellItem[] {
  if (!source) return [];
  const items: FallbackCellItem[] = [];
  let offset = 0;
  let lineNum = 1;
  const lines = source.split("\n");
  for (const rawLine of lines) {
    const clean = rawLine.endsWith("\r") ? rawLine.slice(0, -1) : rawLine;
    const match = /^\s*#\s*%%(?:\s+(.*))?$/.exec(clean);
    if (match) {
      const byteStart = utf16OffsetToUtf8ByteOffset(source, offset);
      const byteEnd = utf16OffsetToUtf8ByteOffset(source, offset + clean.length);
      items.push({
        index: items.length,
        title: (match[1] ?? "").trim() || `Cell ${items.length + 1}`,
        line: lineNum,
        span: { start: byteStart, end: byteEnd },
      });
    }
    offset += rawLine.length + 1;
    lineNum += 1;
  }
  return items;
}

function scanFallbackConstants(source: string): readonly FallbackConstItem[] {
  if (!source) return [];
  const items: FallbackConstItem[] = [];
  let offset = 0;
  let lineNum = 1;
  const lines = source.split("\n");
  for (const rawLine of lines) {
    const clean = rawLine.endsWith("\r") ? rawLine.slice(0, -1) : rawLine;
    const match = /^([A-Z][A-Z0-9_]{1,})\s*=\s*(.+)$/.exec(clean);
    if (match && match[1]) {
      const name = match[1];
      const byteStart = utf16OffsetToUtf8ByteOffset(source, offset);
      const byteEnd = utf16OffsetToUtf8ByteOffset(source, offset + clean.length);
      const refMatches = source.match(new RegExp(`\\b${name}\\b`, "g"));
      const usageCount = Math.max(0, (refMatches?.length ?? 1) - 1);
      items.push({
        name,
        line: lineNum,
        span: { start: byteStart, end: byteEnd },
        usageCount,
      });
    }
    offset += rawLine.length + 1;
    lineNum += 1;
  }
  return items;
}

/**
 * Formats a DSL command label for the Outline list. `ParsedCommand.handle_var`
 * carries the receiver variable on method calls (`fm` for `fm.study`, `study`
 * for `study.engine`), so only prepend `${handleVar} = ` when `handleVar` is an
 * assigned target distinct from `callee`'s receiver prefix.
 */
export function formatOutlineCommandLabel(
  callee: string,
  handleVar?: string | null,
): string {
  if (
    handleVar &&
    callee !== handleVar &&
    !callee.startsWith(`${handleVar}.`)
  ) {
    return `${handleVar} = ${callee}`;
  }
  return callee;
}

function DiagnosticSeverityIcon({ severity }: { severity: DiagnosticSeverity }) {
  switch (severity) {
    case "error":
      return <AlertCircle size={12} aria-hidden="true" />;
    case "warning":
      return <AlertTriangle size={12} aria-hidden="true" />;
    case "info":
      return <Info size={12} aria-hidden="true" />;
  }
}

export function ScriptOutlinePanel({ kernel }: { kernel: KernelApi }) {
  const analysis = useScriptEditorState((state) => state.analysis);
  const bufferSource = useScriptEditorState((state) => state.bufferSource);

  const cells = useMemo<readonly FallbackCellItem[]>(() => {
    if (analysis) {
      return analysis.cells.map((cell: CellSection) => ({
        index: cell.index,
        title: cell.title.trim() || `Cell ${cell.index + 1}`,
        line: cell.start_line,
        span: cell.header_span,
      }));
    }
    return scanFallbackCells(bufferSource);
  }, [analysis, bufferSource]);

  const constants = useMemo<readonly FallbackConstItem[]>(() => {
    if (analysis) {
      return analysis.constants.map((c: ConstDefinition) => ({
        name: c.name,
        line: c.line,
        span: c.def_span,
        usageCount: c.usage_count,
      }));
    }
    return scanFallbackConstants(bufferSource);
  }, [analysis, bufferSource]);

  const commands = analysis?.commands ?? [];
  const diagnostics = analysis?.diagnostics ?? [];

  return (
    <div
      className="fm-script-outline"
      data-slot="script-outline-panel"
      aria-label="Script Outline"
    >
      <section className="fm-script-outline__section" data-outline-section="cells">
        <header className="fm-script-outline__heading">
          <span>
            <Bookmark size={12} aria-hidden="true" /> Cells (# %%)
          </span>
          <span className="fm-script-outline__meta">{cells.length}</span>
        </header>
        {cells.length === 0 ? (
          <p className="fm-script-outline__empty">No # %% cells in script.</p>
        ) : (
          <ul className="fm-script-outline__list">
            {cells.map((cell) => (
              <li key={`cell-${cell.index}-${cell.span.start}`}>
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  className="fm-script-outline__item"
                  data-outline-item={`cell:${cell.index}`}
                  onClick={() =>
                    activateAndJumpToScript(kernel, {
                      byteStart: cell.span.start,
                      byteEnd: cell.span.end,
                      line: cell.line,
                      source: "outline",
                    })
                  }
                >
                  <span
                    className="fm-script-outline__label"
                    title={`${cell.title} (line ${cell.line})`}
                  >
                    {cell.title}
                  </span>
                  <span className="fm-script-outline__meta">L{cell.line}</span>
                </Button>
              </li>
            ))}
          </ul>
        )}
      </section>

      <section className="fm-script-outline__section" data-outline-section="constants">
        <header className="fm-script-outline__heading">
          <span>
            <Hash size={12} aria-hidden="true" /> Constants
          </span>
          <span className="fm-script-outline__meta">{constants.length}</span>
        </header>
        {constants.length === 0 ? (
          <p className="fm-script-outline__empty">No constants detected.</p>
        ) : (
          <ul className="fm-script-outline__list">
            {constants.map((constant) => (
              <li key={`const-${constant.name}-${constant.span.start}`}>
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  className="fm-script-outline__item"
                  data-outline-item={`constant:${constant.name}`}
                  onClick={() =>
                    activateAndJumpToScript(kernel, {
                      byteStart: constant.span.start,
                      byteEnd: constant.span.end,
                      line: constant.line,
                      source: "outline",
                    })
                  }
                >
                  <span
                    className="fm-script-outline__label"
                    title={`${constant.name} (×${constant.usageCount}, line ${constant.line})`}
                  >
                    {constant.name}
                  </span>
                  <span className="fm-script-outline__meta">
                    ×{constant.usageCount} · L{constant.line}
                  </span>
                </Button>
              </li>
            ))}
          </ul>
        )}
      </section>

      <section className="fm-script-outline__section" data-outline-section="commands">
        <header className="fm-script-outline__heading">
          <span>
            <Code2 size={12} aria-hidden="true" /> Commands
          </span>
          <span className="fm-script-outline__meta">{commands.length}</span>
        </header>
        {commands.length === 0 ? (
          <p className="fm-script-outline__empty">No DSL commands analyzed yet.</p>
        ) : (
          <ul className="fm-script-outline__list">
            {commands.map((cmd, idx) => {
              const label = formatOutlineCommandLabel(cmd.callee, cmd.handle_var);
              const tooltip = cmd.domain
                ? `${label} (${cmd.domain} · L${cmd.start.line})`
                : `${label} (L${cmd.start.line})`;
              return (
                <li key={`cmd-${cmd.span.start}-${cmd.span.end}-${cmd.callee}`}>
                  <Button
                    type="button"
                    variant="ghost"
                    size="sm"
                    className="fm-script-outline__item"
                    data-outline-item={`command:${idx}`}
                    onClick={() =>
                      activateAndJumpToScript(kernel, {
                        byteStart: cmd.span.start,
                        byteEnd: cmd.span.end,
                        line: cmd.start.line,
                        source: "outline",
                      })
                    }
                  >
                    <span className="fm-script-outline__label" title={tooltip}>
                      {label}
                    </span>
                    <span className="fm-script-outline__meta">
                      L{cmd.start.line}
                    </span>
                  </Button>
                </li>
              );
            })}
          </ul>
        )}
      </section>

      <section className="fm-script-outline__section" data-outline-section="diagnostics">
        <header className="fm-script-outline__heading">
          <span>
            <AlertTriangle size={12} aria-hidden="true" /> Diagnostics
          </span>
          <span className="fm-script-outline__meta">{diagnostics.length}</span>
        </header>
        {diagnostics.length === 0 ? (
          <p className="fm-script-outline__empty">No script diagnostics.</p>
        ) : (
          <ul className="fm-script-outline__list">
            {diagnostics.map((diag, idx) => (
              <li
                key={`diag-${diag.code}-${diag.span.start}-${diag.span.end}-${diag.message}`}
              >
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  className="fm-script-outline__item"
                  data-outline-item={`diagnostic:${idx}`}
                  data-severity={diag.severity}
                  onClick={() =>
                    activateAndJumpToScript(kernel, {
                      byteStart: diag.span.start,
                      byteEnd: diag.span.end,
                      line: diag.start.line,
                      source: "outline",
                    })
                  }
                >
                  <span
                    className="fm-script-outline__label fm-script-outline__label--diag"
                    title={`${diag.message} (L${diag.start.line})`}
                  >
                    <DiagnosticSeverityIcon severity={diag.severity} />
                    <span className="fm-script-outline__diag-text">
                      {diag.message}
                    </span>
                  </span>
                  <span className="fm-script-outline__meta">L{diag.start.line}</span>
                </Button>
              </li>
            ))}
          </ul>
        )}
      </section>
    </div>
  );
}
