"use client";

import {
  FileCode2,
  FoldVertical,
  Hash,
  Layers,
  Plus,
  ShieldAlert,
  Sparkles,
  Variable,
} from "lucide-react";

import type { ScriptCursorSelectionRef } from "@/kernel/selection/selectionTypes";
import {
  buildInsertKwargEdit,
  buildQuickInsertEdit,
  scriptEditorStore,
  type ByteRange,
  type CellSection,
  type CommandSpec,
  type ConstDefinition,
  type ParsedCommand,
  type ScriptEditorState,
  type ScriptQuickInsertKind,
} from "@/modules/script-editor/public";
import { Button } from "@/shared/ui/Button";

import type { InspectorDomain, InspectorSpec, InspectorTone } from "../../shared";

import {
  defaultSnippetForParam,
  describeProtectionReason,
  isDirectlyEditable,
  lineNumberForByteOffset,
  type ScriptInspectorDraft,
} from "./scriptCommandHelpers";

const QUICK_INSERT_ITEMS: ReadonlyArray<{
  readonly kind: ScriptQuickInsertKind;
  readonly label: string;
}> = [
  { kind: "geometry", label: "Add Geometry" },
  { kind: "material", label: "Add Material" },
  { kind: "relax_stage", label: "Add Relax Stage" },
  { kind: "field", label: "Add Field" },
  { kind: "cell", label: "Add Cell # %%" },
];

export interface SecondaryScriptSpecContext {
  readonly activeCell: CellSection | null;
  readonly activeCommand: ParsedCommand | null;
  readonly activeConstant: ConstDefinition | null;
  readonly activeSpan: ByteRange;
  readonly baseline: ScriptInspectorDraft;
  readonly commandSpec: CommandSpec | null;
  readonly commitBar: InspectorSpec<ScriptInspectorDraft>["commitBar"];
  readonly cursorRef: ScriptCursorSelectionRef | null;
  readonly domain: InspectorDomain;
  readonly editorState: ScriptEditorState;
  readonly jumpToSpan: (span: ByteRange, line?: number) => void;
  readonly pill: { readonly tone: InspectorTone; readonly label: string };
  readonly selectionLabel: string | null;
}

export function buildIncompleteCallSpec(
  ctx: SecondaryScriptSpecContext,
): InspectorSpec<ScriptInspectorDraft> {
  const { activeCommand, activeSpan, commandSpec, commitBar, cursorRef, domain, selectionLabel } =
    ctx;
  const calleeLabel =
    cursorRef?.callee ?? activeCommand?.callee ?? selectionLabel ?? "Call";
  const visibleParams = (commandSpec?.params ?? []).filter(
    (p) =>
      p.name !== "self" &&
      p.name !== "cls" &&
      p.kind !== "var_keyword" &&
      p.kind !== "var_positional",
  );
  const signature = commandSpec
    ? `${commandSpec.id}(${visibleParams.map((p) => p.name).join(", ")})`
    : `${calleeLabel}(...)`;

  return {
    id: "script-incomplete",
    header: {
      breadcrumbs: [
        { id: "script", label: "Script" },
        { id: "incomplete", label: calleeLabel },
      ],
      searchable: false,
    },
    identity: {
      domain,
      icon: Sparkles,
      title: () => calleeLabel,
      kindLabel: "Incomplete call",
      statePill: () => ({ tone: "info", label: "In progress" }),
    },
    facts: () => [
      { id: "line", label: "Line", value: cursorRef ? `L${cursorRef.line}` : null },
      { id: "params", label: "Schema params", value: String(visibleParams.length) },
    ],
    notices: () => [
      {
        id: "incomplete-call-guide",
        tone: "info",
        title: "Incomplete Python call",
        text:
          commandSpec?.summary ||
          "Insert required or optional keyword arguments to complete this call.",
      },
    ],
    sections: [
      {
        id: "script-incomplete-signature",
        title: "Signature & quick-insert",
        icon: Sparkles,
        live: true,
        rows: [
          {
            type: "readonly",
            label: "Signature",
            mono: true,
            format: () => signature,
          },
          {
            type: "custom",
            label: "Insert arguments",
            wide: true,
            render: () => (
              <div
                className="fm-script-inspector__actions"
                data-testid="incomplete-quick-insert"
              >
                {visibleParams.slice(0, 8).map((param) => (
                  <Button
                    key={`insert-${param.name}`}
                    size="sm"
                    type="button"
                    variant={param.required ? "primary" : "secondary"}
                    onClick={() => {
                      const snap = scriptEditorStore.getSnapshot();
                      if (
                        snap.analyzedBufferRevision === null ||
                        snap.analyzedBufferRevision !== snap.bufferRevision
                      ) {
                        return;
                      }
                      const edit = buildInsertKwargEdit(
                        snap.bufferSource,
                        activeSpan,
                        param.name,
                        defaultSnippetForParam(param),
                      );
                      if (edit) {
                        scriptEditorStore.applyInspectorTextPatch({
                          edits: [edit],
                          expectedBufferRevision: snap.analyzedBufferRevision,
                          requireFreshAnalysis: true,
                        });
                      }
                    }}
                  >
                    <Plus aria-hidden="true" size={12} />
                    <span>{`${param.name}${param.required ? " *" : ""}`}</span>
                  </Button>
                ))}
              </div>
            ),
          },
        ],
      },
    ],
    commitBar,
  };
}

export function buildConstantSpec(
  ctx: SecondaryScriptSpecContext,
): InspectorSpec<ScriptInspectorDraft> {
  const {
    activeConstant,
    baseline,
    commitBar,
    cursorRef,
    editorState,
    jumpToSpan,
    pill,
    selectionLabel,
  } = ctx;
  const constName =
    activeConstant?.name ?? cursorRef?.constName ?? selectionLabel ?? "Constant";
  const usageCount = activeConstant?.usage_count ?? 0;
  const editable = activeConstant
    ? isDirectlyEditable(activeConstant.value_editability)
    : false;
  const isNumeric = typeof baseline.constValue === "number";

  return {
    id: "script-constant",
    header: {
      breadcrumbs: [
        { id: "script", label: "Script" },
        { id: "constant", label: constName },
      ],
      searchable: false,
    },
    identity: {
      domain: "definition",
      icon: Variable,
      title: () => constName,
      kindLabel: "Top-level constant",
      statePill: () =>
        usageCount > 1 ? { tone: "warn", label: `${usageCount} usages` } : pill,
    },
    facts: () => [
      {
        id: "line",
        label: "Defined at",
        value: activeConstant
          ? `L${activeConstant.line}`
          : cursorRef
            ? `L${cursorRef.line}`
            : null,
      },
      { id: "usages", label: "References", value: String(usageCount) },
    ],
    notices: () =>
      usageCount > 1
        ? [
            {
              id: "shared-constant-warning",
              tone: "warn",
              title: `Shared across ${usageCount} sites`,
              text: `Editing ${constName} updates every referencing expression when applied.`,
            },
          ]
        : [],
    sections: [
      {
        id: "script-constant-definition",
        title: "Declaration",
        icon: Variable,
        live: true,
        rows: [
          editable
            ? isNumeric
              ? { type: "number", key: "constValue", label: constName }
              : { type: "expression", key: "constValue", label: constName }
            : {
                type: "readonly",
                label: constName,
                mono: true,
                format: () => activeConstant?.value_text ?? "Protected expression",
                hint: activeConstant
                  ? describeProtectionReason(activeConstant.value_editability)
                  : undefined,
              },
        ],
      },
      {
        id: "script-constant-usages",
        title: "Reference sites",
        icon: ShieldAlert,
        live: true,
        rows: [
          {
            type: "custom",
            wide: true,
            render: () => {
              const spans = activeConstant?.usage_spans ?? [];
              if (spans.length === 0) {
                return <span>No downstream references detected.</span>;
              }
              return (
                <div
                  className="fm-script-inspector__actions"
                  data-testid="constant-usage-links"
                >
                  {spans.map((span) => {
                    const ln = lineNumberForByteOffset(
                      editorState.bufferSource,
                      span.start,
                    );
                    return (
                      <Button
                        key={`usage-${span.start}-${span.end}`}
                        size="sm"
                        type="button"
                        variant="ghost"
                        onClick={() => jumpToSpan(span, ln)}
                      >
                        {`Line ${ln}`}
                      </Button>
                    );
                  })}
                </div>
              );
            },
          },
        ],
      },
    ],
    commitBar,
  };
}

export function buildCellSpec(
  ctx: SecondaryScriptSpecContext,
): InspectorSpec<ScriptInspectorDraft> {
  const {
    activeCell,
    commitBar,
    cursorRef,
    editorState,
    jumpToSpan,
    pill,
    selectionLabel,
  } = ctx;
  const cellTitle =
    activeCell?.title ?? cursorRef?.cellTitle ?? selectionLabel ?? "Cell";
  const startLine = activeCell?.start_line ?? cursorRef?.line ?? 1;
  const endLine = activeCell?.end_line ?? startLine;
  const commandsInCell = (editorState.analysis?.commands ?? []).filter(
    (cmd) => cmd.start.line >= startLine && cmd.start.line <= endLine,
  );

  return {
    id: "script-cell",
    header: {
      breadcrumbs: [
        { id: "script", label: "Script" },
        { id: "cell", label: cellTitle },
      ],
      searchable: false,
    },
    identity: {
      domain: "study",
      icon: Hash,
      title: () => `# %% ${cellTitle}`,
      kindLabel: "Script cell",
      statePill: () => pill,
    },
    facts: () => [
      { id: "lines", label: "Lines", value: `L${startLine}–L${endLine}` },
      {
        id: "commands",
        label: "Commands",
        value: String(activeCell?.command_count ?? commandsInCell.length),
      },
    ],
    sections: [
      {
        id: "script-cell-meta",
        title: "Cell header",
        icon: Hash,
        live: true,
        rows: [
          ...(activeCell
            ? [{ type: "text" as const, key: "cellTitle", label: "Title" }]
            : []),
          {
            type: "custom",
            label: "Folding",
            wide: true,
            render: () => (
              <Button
                size="sm"
                type="button"
                variant="secondary"
                onClick={() => {
                  scriptEditorStore.requestToggleFoldAtLine(startLine);
                }}
              >
                <FoldVertical aria-hidden="true" size={14} />
                <span>Fold / Unfold cell</span>
              </Button>
            ),
          },
        ],
      },
      {
        id: "script-cell-commands",
        title: "Commands in cell",
        icon: Layers,
        live: true,
        rows: [
          {
            type: "custom",
            wide: true,
            render: () =>
              commandsInCell.length === 0 ? (
                <span>No parsed commands inside this cell.</span>
              ) : (
                <div
                  className="fm-script-inspector__actions"
                  data-testid="cell-command-links"
                >
                  {commandsInCell.map((cmd) => (
                    <Button
                      key={`cell-cmd-${cmd.span.start}-${cmd.span.end}-${cmd.callee}`}
                      size="sm"
                      type="button"
                      variant="ghost"
                      onClick={() => jumpToSpan(cmd.span, cmd.start.line)}
                    >
                      {`L${cmd.start.line}: ${cmd.callee}`}
                    </Button>
                  ))}
                </div>
              ),
          },
        ],
      },
    ],
    commitBar,
  };
}

export function buildDocumentSpec(
  ctx: SecondaryScriptSpecContext,
): InspectorSpec<ScriptInspectorDraft> {
  const { commitBar, editorState, pill } = ctx;
  const surfaceLabel =
    editorState.analysis?.surface === "def_build"
      ? "def build()"
      : editorState.analysis?.surface === "flat_module"
        ? "Flat module"
        : "StudyBuilder";

  return {
    id: "script-document",
    header: {
      breadcrumbs: [{ id: "script", label: "Script Document" }],
      searchable: false,
    },
    identity: {
      domain: "study",
      icon: FileCode2,
      title: () => editorState.scriptPath || "Python Script",
      kindLabel: "Script document",
      statePill: () => pill,
    },
    facts: () => [
      { id: "surface", label: "Surface", value: surfaceLabel },
      { id: "origin", label: "Origin", value: editorState.origin },
      {
        id: "eol",
        label: "Line endings",
        value: editorState.analysis?.style.line_ending === "crlf" ? "CRLF" : "LF",
      },
      {
        id: "lines",
        label: "Lines",
        value: String(
          editorState.analysis?.line_count ??
            Math.max(1, editorState.bufferSource.split("\n").length),
        ),
      },
    ],
    sections: [
      {
        id: "script-document-quick-insert",
        title: "Quick-Insert",
        icon: Plus,
        live: true,
        rows: [
          {
            type: "custom",
            wide: true,
            render: () => (
              <div
                className="fm-script-inspector__actions"
                data-testid="document-quick-insert"
              >
                {QUICK_INSERT_ITEMS.map((item) => (
                  <Button
                    key={item.kind}
                    size="sm"
                    type="button"
                    variant="secondary"
                    onClick={() => {
                      const snapshot = scriptEditorStore.getSnapshot();
                      const edit = buildQuickInsertEdit(
                        snapshot.bufferSource,
                        item.kind,
                        snapshot.analysis?.style,
                      );
                      scriptEditorStore.applyInspectorTextPatch({
                        edits: [edit],
                        expectedBufferRevision: snapshot.bufferRevision,
                      });
                    }}
                  >
                    <Plus aria-hidden="true" size={12} />
                    <span>{item.label}</span>
                  </Button>
                ))}
              </div>
            ),
          },
        ],
      },
    ],
    commitBar,
  };
}
