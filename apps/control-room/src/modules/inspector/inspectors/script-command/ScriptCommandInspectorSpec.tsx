"use client";

import { ArrowUpRight, Braces, Database, Play, Plus } from "lucide-react";
import { useCallback, useMemo, useState } from "react";

import {
  isScriptCursorSelectionKind,
  type ScriptCursorSelectionKind,
} from "@/kernel/selection/selectionTypes";
import {
  formatPythonValuePreservingStyle,
  invokeScriptApplyToScene,
  ScriptEditRevisionMismatchError,
  scriptEditorStore,
  useScriptEditorState,
  utf8ByteOffsetToUtf16Offset,
  type ByteRange,
  type EditabilityClass,
  type ParamSpec,
  type ParsedCallArg,
} from "@/modules/script-editor/public";
import { Button } from "@/shared/ui/Button";

import {
  InspectorTemplate,
  useInspectorSpecController,
  type InspectorFact,
  type InspectorNotice,
  type InspectorPanelProps,
  type InspectorRowSpec,
  type InspectorSectionSpec,
  type InspectorSpec,
} from "../../shared";

import {
  NestedCommandJumpControl,
  OptionalParamsControls,
  QuantityOrAutoControl,
  ScriptMaterialLibrarySection,
  StringListControl,
  Vec2Control,
} from "./scriptCommandControls";
import {
  UNIT_CATALOG_BY_SI,
  buildDomainSelectionForScriptContext,
  describeProtectionReason,
  findActiveCell,
  findActiveCommand,
  findActiveConstant,
  findCommandOrAttributeSpecForCursor,
  findNestedCommandInSpan,
  isDirectlyEditable,
  isMaterialScriptContext,
  lineNumberForByteOffset,
  mapScriptDomainToInspectorDomain,
  parseLiteralDraftValue,
  parseNumericLiteral,
  parseStringListLiteral,
  parseVec2Literal,
  parseVec3Literal,
  resolveCursorRef,
  resolveEnumOptions,
  resolveParamSymbolInfo,
  resolveParamUnit,
  syncStateTone,
  type ScriptInspectorDraft,
} from "./scriptCommandHelpers";
import {
  buildCellSpec,
  buildConstantSpec,
  buildDocumentSpec,
  buildIncompleteCallSpec,
  type SecondaryScriptSpecContext,
} from "./scriptSecondarySpecs";

const EMPTY_DIRTY_FIELDS: ReadonlySet<string> = Object.freeze(new Set<string>());

export function ScriptCommandInspectorPanel({
  selection,
}: InspectorPanelProps) {
  const editorState = useScriptEditorState((state) => state);
  const [localOverrideKeys, setLocalOverrideKeys] = useState<ReadonlySet<string>>(
    () => new Set(),
  );

  const cursorRef = resolveCursorRef(selection);
  const contextKind: ScriptCursorSelectionKind = isScriptCursorSelectionKind(
    selection.kind,
  )
    ? selection.kind
    : "script.document";

  const activeCommand = useMemo(
    () => findActiveCommand(editorState, cursorRef),
    [cursorRef, editorState],
  );
  const activeConstant = useMemo(
    () => findActiveConstant(editorState, cursorRef),
    [cursorRef, editorState],
  );
  const activeCell = useMemo(
    () => findActiveCell(editorState, cursorRef),
    [cursorRef, editorState],
  );

  const resolvedAttributeName =
    cursorRef?.attributeName ??
    activeCommand?.attribute_name ??
    editorState.analysis?.cursor_context.attribute_name ??
    null;

  const resolvedSpec = useMemo(
    () =>
      findCommandOrAttributeSpecForCursor(
        editorState.dslSchema,
        cursorRef?.commandId ??
          activeCommand?.command_id ??
          editorState.analysis?.cursor_context.command_id,
        cursorRef?.callee ??
          activeCommand?.callee ??
          editorState.analysis?.cursor_context.callee,
        editorState.analysis?.style.study_var,
        resolvedAttributeName,
      ),
    [
      activeCommand,
      cursorRef,
      editorState.analysis,
      editorState.dslSchema,
      resolvedAttributeName,
    ],
  );
  const commandSpec = resolvedSpec?.spec ?? null;
  const isAttributeSite = resolvedSpec?.isAttribute ?? Boolean(resolvedAttributeName);

  const parsedArgs: readonly ParsedCallArg[] = useMemo(() => {
    if (activeCommand?.args && activeCommand.args.length > 0) {
      return activeCommand.args;
    }
    const ctx = editorState.analysis?.cursor_context;
    if (
      ctx &&
      cursorRef &&
      ctx.span.start === cursorRef.byteStart &&
      ctx.span.end === cursorRef.byteEnd &&
      ctx.parsed_args &&
      ctx.parsed_args.length > 0
    ) {
      return ctx.parsed_args;
    }
    if (!activeCommand && ctx?.parsed_args && ctx.parsed_args.length > 0) {
      return ctx.parsed_args;
    }
    return [];
  }, [activeCommand, cursorRef, editorState.analysis]);

  const activeSpan: ByteRange = useMemo(() => {
    if (activeCommand) return activeCommand.span;
    if (cursorRef) {
      return { start: cursorRef.byteStart, end: cursorRef.byteEnd };
    }
    return { start: 0, end: 0 };
  }, [activeCommand, cursorRef]);

  const jumpToSpan = useCallback((span: ByteRange, line?: number) => {
    scriptEditorStore.requestJumpToLocation({
      byteStart: span.start,
      byteEnd: span.end,
      line,
      focusEditor: true,
      source: "inspector",
    });
  }, []);

  const { baseline, argMap } = useMemo(() => {
    const nextDraft: ScriptInspectorDraft = {};
    const nextArgMap = new Map<
      string,
      { readonly arg: ParsedCallArg; readonly param?: ParamSpec }
    >();

    if (contextKind === "script.command") {
      parsedArgs.forEach((arg, index) => {
        const paramName =
          arg.name ??
          commandSpec?.params[arg.positional_index ?? index]?.name ??
          `arg_${index}`;
        const param = commandSpec?.params.find((p) => p.name === paramName);
        nextDraft[paramName] = parseLiteralDraftValue(arg, param);
        nextArgMap.set(paramName, { arg, param });
      });
    } else if (contextKind === "script.constant" && activeConstant) {
      nextDraft.constValue =
        activeConstant.numeric_value_si ??
        parseNumericLiteral(
          activeConstant.value_text,
          activeConstant.value_editability,
        ) ??
        activeConstant.value_text;
    } else if (contextKind === "script.cell" && activeCell) {
      nextDraft.cellTitle = activeCell.title;
    }

    return { baseline: nextDraft, argMap: nextArgMap };
  }, [activeCell, activeConstant, commandSpec, contextKind, parsedArgs]);

  const handleFieldPatch = useCallback(
    (fieldKey: string, value: unknown) => {
      const snapshot = scriptEditorStore.getSnapshot();
      const analyzedRevision = snapshot.analyzedBufferRevision;
      if (
        analyzedRevision === null ||
        analyzedRevision !== snapshot.bufferRevision
      ) {
        return;
      }

      const applyGuardedPatch = (
        input: Parameters<typeof scriptEditorStore.applyInspectorTextPatch>[0],
      ) => {
        try {
          scriptEditorStore.applyInspectorTextPatch({
            ...input,
            expectedBufferRevision: analyzedRevision,
            requireFreshAnalysis: true,
          });
        } catch (error) {
          if (!(error instanceof ScriptEditRevisionMismatchError)) {
            throw error;
          }
        }
      };

      if (contextKind === "script.command") {
        const entry = argMap.get(fieldKey);
        if (!entry) return;
        const { arg, param } = entry;
        const overrideId = `${activeSpan.start}:${fieldKey}`;
        const overridden = localOverrideKeys.has(overrideId);
        if (!isDirectlyEditable(arg.editability) && !overridden) {
          return;
        }
        const effectiveEditability: EditabilityClass = overridden
          ? { kind: "literal" }
          : arg.editability;
        const formatted = formatPythonValuePreservingStyle(
          arg.value_text,
          value,
          effectiveEditability,
          param,
        );
        if (formatted === arg.value_text) return;
        applyGuardedPatch({
          edits: [
            {
              byte_start: arg.value_span.start,
              byte_end: arg.value_span.end,
              replacement: formatted,
            },
          ],
          coalesceKey: `script.command:${activeSpan.start}:${fieldKey}`,
        });
        return;
      }

      if (
        contextKind === "script.constant" &&
        activeConstant &&
        fieldKey === "constValue"
      ) {
        if (!isDirectlyEditable(activeConstant.value_editability)) return;
        const formatted = formatPythonValuePreservingStyle(
          activeConstant.value_text,
          value,
          activeConstant.value_editability,
        );
        if (formatted === activeConstant.value_text) return;
        applyGuardedPatch({
          edits: [
            {
              byte_start: activeConstant.value_span.start,
              byte_end: activeConstant.value_span.end,
              replacement: formatted,
            },
          ],
          coalesceKey: `script.constant:${activeConstant.name}`,
        });
        return;
      }

      if (contextKind === "script.cell" && activeCell && fieldKey === "cellTitle") {
        const nextTitle = String(value ?? "").trim();
        const replacement = nextTitle ? `# %% ${nextTitle}` : "# %%";
        const currentHeader = snapshot.bufferSource.slice(
          utf8ByteOffsetToUtf16Offset(
            snapshot.bufferSource,
            activeCell.header_span.start,
          ),
          utf8ByteOffsetToUtf16Offset(
            snapshot.bufferSource,
            activeCell.header_span.end,
          ),
        );
        if (currentHeader === replacement) return;
        applyGuardedPatch({
          edits: [
            {
              byte_start: activeCell.header_span.start,
              byte_end: activeCell.header_span.end,
              replacement,
            },
          ],
          coalesceKey: `script.cell:${activeCell.index}`,
        });
      }
    },
    [
      activeCell,
      activeConstant,
      activeSpan.start,
      argMap,
      contextKind,
      localOverrideKeys,
    ],
  );

  const spec = useMemo<InspectorSpec<ScriptInspectorDraft>>(() => {
    const pill = syncStateTone(editorState.syncState);
    const domain = mapScriptDomainToInspectorDomain(
      cursorRef?.domain ?? activeCommand?.domain ?? commandSpec?.domain,
    );

    const commitBar: InspectorSpec<ScriptInspectorDraft>["commitBar"] = {
      mode: "immediate",
      statusMessage: () =>
        editorState.syncState === "IN_SYNC"
          ? "Edits write atomically to the script buffer (Ctrl+Z)."
          : "Buffer has unapplied script edits — press Ctrl+Enter to apply.",
      actions: [
        {
          id: "script-inspector-apply",
          label: "Apply to Scene",
          icon: Play,
          variant: "primary",
          disabledReason: () =>
            editorState.runLocked
              ? (editorState.runLockedReason ??
                "Applying script edits is locked during an active run.")
              : null,
          onRun: async () => {
            await invokeScriptApplyToScene();
          },
        },
      ],
    };

    // ── Context 1: `script.command` (calls AND handle attribute assignments) ──
    if (contextKind === "script.command") {
      const notices: InspectorNotice<ScriptInspectorDraft>[] = [];
      const paramRows: InspectorRowSpec<ScriptInspectorDraft>[] = [];
      const usedParamNames = new Set<string>();
      const allCommands = editorState.analysis?.commands ?? [];

      if (commandSpec?.summary) {
        notices.push({
          id: "script-command-summary",
          tone: "info",
          title: commandSpec.id,
          text: commandSpec.summary,
        });
      }

      for (const [paramName, { arg, param }] of argMap.entries()) {
        usedParamNames.add(paramName);
        const overrideId = `${activeSpan.start}:${paramName}`;
        const overridden = localOverrideKeys.has(overrideId);
        const symbolInfo = resolveParamSymbolInfo(param, editorState.dslSchema);

        // Nested DSL call (e.g. `shape=fm.Box(...)`, `m=fm.texture.neel_skyrmion(...)`):
        // offer direct 1-click navigation into that nested call's interactive inspector!
        const nestedCommand = findNestedCommandInSpan(
          allCommands,
          arg.value_span,
          activeSpan,
        );
        if (nestedCommand && !isDirectlyEditable(arg.editability) && !overridden) {
          paramRows.push({
            type: "custom",
            label: paramName,
            hint: param?.meaning ?? undefined,
            symbolInfo,
            wide: true,
            render: () => (
              <NestedCommandJumpControl
                nestedCommand={nestedCommand}
                rawText={arg.value_text}
                onJump={(span, line) => jumpToSpan(span, line)}
              />
            ),
          });
          continue;
        }

        if (arg.editability.kind === "single_const_ref" && !overridden) {
          const constRef = arg.editability;
          notices.push({
            id: `option-a-const-${paramName}`,
            tone: "info",
            title: `Shared constant ${constRef.symbol}`,
            text: describeProtectionReason(constRef),
          });
          paramRows.push({
            type: "custom",
            label: paramName,
            hint: param?.meaning ?? undefined,
            symbolInfo,
            wide: true,
            render: () => (
              <div
                className="fm-script-inspector__actions"
                data-const-ref={constRef.symbol}
                data-param-name={paramName}
              >
                <Button
                  size="sm"
                  type="button"
                  variant="secondary"
                  onClick={() =>
                    jumpToSpan(
                      constRef.def_span,
                      lineNumberForByteOffset(
                        editorState.bufferSource,
                        constRef.def_span.start,
                      ),
                    )
                  }
                >
                  {`Edit ${constRef.symbol} (${constRef.usage_count} usages)`}
                </Button>
                <Button
                  size="sm"
                  type="button"
                  variant="ghost"
                  onClick={() => {
                    setLocalOverrideKeys((prev) => {
                      const next = new Set(prev);
                      next.add(overrideId);
                      return next;
                    });
                    const constDef = editorState.analysis?.constants.find(
                      (c) => c.name === constRef.symbol,
                    );
                    const numeric = parseNumericLiteral(
                      arg.value_text,
                      arg.editability,
                      arg.evaluated_value ?? constDef?.numeric_value_si,
                    );
                    const replacement =
                      constDef?.value_text.trim() ||
                      (numeric !== null
                        ? formatPythonValuePreservingStyle(
                            String(numeric),
                            numeric,
                            { kind: "literal" },
                          )
                        : null);
                    if (replacement) {
                      const snap = scriptEditorStore.getSnapshot();
                      if (
                        snap.analyzedBufferRevision !== null &&
                        snap.analyzedBufferRevision === snap.bufferRevision
                      ) {
                        scriptEditorStore.applyInspectorTextPatch({
                          edits: [
                            {
                              byte_start: arg.value_span.start,
                              byte_end: arg.value_span.end,
                              replacement,
                            },
                          ],
                          coalesceKey: `script.command:${activeSpan.start}:${paramName}:override`,
                          overrideArgEditability: true,
                          expectedBufferRevision: snap.analyzedBufferRevision,
                          requireFreshAnalysis: true,
                        });
                      }
                    }
                  }}
                >
                  Override locally
                </Button>
              </div>
            ),
          });
          continue;
        }

        if (!isDirectlyEditable(arg.editability) && !overridden) {
          notices.push({
            id: `option-a-protected-${paramName}`,
            tone: "warn",
            title: `${paramName} is protected (Option A)`,
            text: describeProtectionReason(arg.editability),
          });
          paramRows.push({
            type: "readonly",
            label: paramName,
            mono: true,
            symbolInfo,
            format: () => arg.value_text,
            hint: describeProtectionReason(arg.editability),
          });
          continue;
        }

        const controlKind = param?.control?.trim().toLowerCase() ?? "";
        const unitKey = resolveParamUnit(param, editorState.dslSchema);
        const unitOptions = unitKey ? UNIT_CATALOG_BY_SI[unitKey] : undefined;
        const enumOptions = resolveEnumOptions(param, editorState.dslSchema);
        const draftValue = baseline[paramName];

        if (
          controlKind === "quantity_or_auto" ||
          controlKind === "number_or_auto"
        ) {
          paramRows.push({
            type: "custom",
            label: paramName,
            hint: param?.meaning ?? undefined,
            symbolInfo,
            wide: true,
            render: () => (
              <QuantityOrAutoControl
                paramName={paramName}
                units={unitOptions}
                unitSuffix={unitKey}
                value={draftValue}
                onChange={(next) => handleFieldPatch(paramName, next)}
              />
            ),
          });
        } else if (
          controlKind === "string_list" ||
          (Array.isArray(draftValue) &&
            draftValue.every((item) => typeof item === "string"))
        ) {
          const currentItems =
            parseStringListLiteral(arg) ??
            (Array.isArray(draftValue)
              ? (draftValue as string[])
              : []);
          paramRows.push({
            type: "custom",
            label: paramName,
            hint: param?.meaning ?? undefined,
            symbolInfo,
            wide: true,
            render: () => (
              <StringListControl
                items={currentItems}
                options={enumOptions}
                paramName={paramName}
                onChange={(next) => handleFieldPatch(paramName, next)}
              />
            ),
          });
        } else if (enumOptions.length > 0) {
          paramRows.push({
            type: "select",
            key: paramName,
            label: paramName,
            hint: param?.meaning ?? undefined,
            symbolInfo,
            options: enumOptions,
          });
        } else if (typeof draftValue === "boolean") {
          paramRows.push({
            type: "switch",
            key: paramName,
            label: paramName,
            hint: param?.meaning ?? undefined,
            symbolInfo,
          });
        } else if (
          (controlKind === "vec3" ||
            controlKind === "vector3" ||
            (Array.isArray(draftValue) && draftValue.length === 3)) &&
          parseVec3Literal(arg) !== null
        ) {
          paramRows.push({
            type: "vector3",
            key: paramName,
            label: paramName,
            units: unitOptions,
            unitSuffix: !unitOptions && unitKey ? unitKey : undefined,
            hint: param?.meaning ?? undefined,
            symbolInfo,
          });
        } else if (
          (controlKind === "vec2" || controlKind === "vector2") &&
          parseVec2Literal(arg) !== null
        ) {
          const vec2 = parseVec2Literal(arg)!;
          paramRows.push({
            type: "custom",
            label: paramName,
            hint: param?.meaning ?? undefined,
            symbolInfo,
            wide: true,
            render: () => (
              <Vec2Control
                paramName={paramName}
                units={unitOptions}
                unitSuffix={unitKey}
                value={vec2}
                onChange={(next) => handleFieldPatch(paramName, next)}
              />
            ),
          });
        } else if (typeof draftValue === "number" && unitOptions) {
          paramRows.push({
            type: "quantity",
            key: paramName,
            label: paramName,
            units: unitOptions,
            min: param?.min ?? undefined,
            max: param?.max ?? undefined,
            minExclusive: param?.exclusive_min,
            hint: param?.meaning ?? undefined,
            symbolInfo,
          });
        } else if (typeof draftValue === "number") {
          paramRows.push({
            type: "number",
            key: paramName,
            label: paramName,
            integer: controlKind === "integer",
            unitSuffix: unitKey ?? undefined,
            min: param?.min ?? undefined,
            max: param?.max ?? undefined,
            hint: param?.meaning ?? undefined,
            symbolInfo,
          });
        } else {
          paramRows.push({
            type: "expression",
            key: paramName,
            label: paramName,
            hint: param?.meaning ?? undefined,
            symbolInfo,
          });
        }
      }

      if (
        activeCommand &&
        !isDirectlyEditable(activeCommand.editability) &&
        !notices.some((n) => n.id.startsWith("option-a-"))
      ) {
        notices.push({
          id: "option-a-command-protected",
          tone: "warn",
          title: "Protected command statement (Option A)",
          text: describeProtectionReason(activeCommand.editability),
        });
      }

      const optionalParams = isAttributeSite
        ? []
        : (commandSpec?.params ?? []).filter(
            (p) =>
              p.name !== "self" &&
              p.name !== "cls" &&
              p.kind !== "var_keyword" &&
              p.kind !== "var_positional" &&
              !usedParamNames.has(p.name),
          );
      const removableArgs = isAttributeSite
        ? []
        : parsedArgs.filter(
            (a) =>
              Boolean(a.name) &&
              !commandSpec?.params.find((p) => p.name === a.name)?.required,
          );

      const sections: InspectorSectionSpec<ScriptInspectorDraft>[] = [
        {
          id: "script-command-params",
          title: isAttributeSite ? "Attribute value" : "Parameters",
          icon: Braces,
          live: true,
          rows:
            paramRows.length > 0
              ? paramRows
              : [
                  {
                    type: "readonly",
                    label: isAttributeSite ? "Attribute" : "Call",
                    mono: true,
                    format: () =>
                      cursorRef?.callee ?? activeCommand?.callee ?? "DSL call",
                  },
                ],
        },
      ];

      if (
        isMaterialScriptContext(
          commandSpec,
          resolvedAttributeName,
          cursorRef?.callee ?? activeCommand?.callee,
        )
      ) {
        sections.push({
          id: "script-command-material-library",
          title: "Material Library",
          icon: Database,
          defaultOpen: true,
          live: true,
          rows: [
            {
              type: "custom",
              wide: true,
              render: () => (
                <ScriptMaterialLibrarySection
                  activeCommand={activeCommand}
                  analysis={editorState.analysis}
                  cursorRef={cursorRef}
                  entries={editorState.materialLibraryEntries}
                />
              ),
            },
          ],
        });
      }

      if (optionalParams.length > 0 || removableArgs.length > 0) {
        sections.push({
          id: "script-command-optional",
          title: `Optional parameters (${optionalParams.length})`,
          icon: Plus,
          defaultOpen: true,
          live: true,
          rows: [
            {
              type: "custom",
              wide: true,
              render: () => (
                <OptionalParamsControls
                  activeSpan={activeSpan}
                  optionalParams={optionalParams}
                  removableArgs={removableArgs}
                  schema={editorState.dslSchema}
                />
              ),
            },
          ],
        });
      }

      const calleeLabel =
        cursorRef?.callee ?? activeCommand?.callee ?? selection.label ?? "Command";
      const domainTarget = buildDomainSelectionForScriptContext(
        cursorRef,
        activeCommand,
        commandSpec,
      );
      const facts: InspectorFact[] = [
        { id: "line", label: "Line", value: cursorRef ? `L${cursorRef.line}` : null },
        { id: "domain", label: "Domain", value: domain },
        {
          id: "args",
          label: isAttributeSite ? "Kind" : "Arguments",
          value: isAttributeSite ? "Attribute" : String(parsedArgs.length),
        },
      ];

      return {
        id: "script-command",
        header: {
          breadcrumbs: [
            { id: "script", label: "Script" },
            { id: "command", label: calleeLabel },
          ],
          searchable: paramRows.length >= 4,
          ...(domainTarget
            ? {
                primaryHeaderAction: {
                  label: domainTarget.label,
                  icon: ArrowUpRight,
                  variant: "outline" as const,
                  onRun: (ctx) => {
                    ctx.selectNode(domainTarget.selection);
                  },
                },
              }
            : {}),
        },
        identity: {
          domain,
          icon: Braces,
          title: () => calleeLabel,
          kindLabel: isAttributeSite ? "Script attribute" : "Script command",
          entityId: cursorRef?.entityId ?? activeCommand?.entity_id ?? undefined,
          statePill: () => pill,
        },
        facts: () => facts,
        notices: () => notices,
        sections,
        commitBar,
      };
    }

    const secondaryCtx: SecondaryScriptSpecContext = {
      activeCell,
      activeCommand,
      activeConstant,
      activeSpan,
      baseline,
      commandSpec,
      commitBar,
      cursorRef,
      domain,
      editorState,
      jumpToSpan,
      pill,
      selectionLabel: selection.label,
    };

    if (contextKind === "script.incomplete") {
      return buildIncompleteCallSpec(secondaryCtx);
    }
    if (contextKind === "script.constant") {
      return buildConstantSpec(secondaryCtx);
    }
    if (contextKind === "script.cell") {
      return buildCellSpec(secondaryCtx);
    }
    return buildDocumentSpec(secondaryCtx);
  }, [
    activeCell,
    activeCommand,
    activeConstant,
    activeSpan,
    argMap,
    baseline,
    commandSpec,
    contextKind,
    cursorRef,
    editorState,
    handleFieldPatch,
    isAttributeSite,
    jumpToSpan,
    localOverrideKeys,
    parsedArgs,
    resolvedAttributeName,
    selection.label,
  ]);

  const controller = useInspectorSpecController(spec, selection, baseline);

  return (
    <InspectorTemplate
      activeModeTabId={controller.activeModeTabId}
      animationKey={controller.animationKey}
      appliedFlash={controller.appliedFlash}
      applyError={controller.applyError}
      applying={controller.applying}
      baseline={baseline}
      dirtyFields={EMPTY_DIRTY_FIELDS}
      displayUnits={controller.displayUnits}
      draft={baseline}
      forceShowErrors={controller.forceShowErrors}
      invalidFields={controller.invalidFields}
      selection={selection}
      spec={spec}
      touchedFields={controller.touchedFields}
      onActiveModeTabChange={controller.setActiveModeTabId}
      onApply={controller.requestApply}
      onDisplayUnitChange={controller.setDisplayUnit}
      onFieldChange={(key, value) => {
        handleFieldPatch(key, value);
      }}
      onFieldTouch={controller.touchField}
      onFocusField={(key) => controller.focusField(key)}
      onParseErrorChange={controller.setParseError}
      onPatchDraft={(partial) => {
        for (const [k, v] of Object.entries(partial)) {
          handleFieldPatch(k, v);
        }
      }}
      onRevertAll={controller.revertAll}
      onRevertField={controller.revertField}
    />
  );
}
