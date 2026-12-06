"use client";

import { Archive, BookOpen, Database, Plus, RefreshCw, Save, Search, Trash2, X } from "lucide-react";
import { useCallback, useEffect, useId, useLayoutEffect, useReducer, useRef, useState } from "react";

import type {
  MaterialAnisotropyReference,
  MaterialClass,
  MaterialElasticSymmetry,
  MaterialLibraryEntryResource,
  MaterialLibraryWriteRequest,
  MaterialMagnetoelasticKind,
  MaterialPropertiesResource,
  MaterialReferenceResource,
  PublishedMaterialVersion,
  SceneMaterialResource,
} from "@/kernel/api/apiTypes";
import { MODEL_SCENE_PATH } from "@/kernel/api/apiPaths";
import { ControlRoomApiError } from "@/kernel/api/ControlRoomApi";
import { invalidateAuthoringMutationDependents } from "@/kernel/authoring/authoringMutationInvalidation";
import { authoringWriteOptions, runAuthoringMutationWithHistory } from "@/kernel/authoring/authoringHistoryMutation";
import { useKernel } from "@/kernel/KernelContext";
import { publishCommittedSceneResource, resolveMaterialResourceKey, useSceneResource } from "@/kernel/resources/geometryLifecycleResources";
import {
  MATERIAL_LIBRARY_RESOURCE_KEY, useMaterialLibraryResource, useMaterialLibraryVersionMutations,
} from "@/kernel/resources/materialLibraryResources";
import { sessionRequestScopeKey } from "@/kernel/resources/sessionResourceIdentity";
import { useSessionResourceIdentity } from "@/kernel/resources/useSessionStatus";
import {
  ANISOTROPY_REFERENCE_LABELS,
  ELASTIC_SYMMETRIES,
  ELASTIC_SYMMETRY_LABELS,
  ELASTIC_SYMMETRY_OPTION_LABELS,
  MAGNETOELASTIC_KIND_LABELS,
  MATERIAL_CLASS_LABELS,
  MATERIAL_PROPERTY_FIELDS,
  assembleVoigt6x6FromProperties,
  copyMaterialSource,
  defaultVoigt21FromSymmetry,
  formatMaterialSourceChange,
  formatMechanicalDampingSummary,
  hasElasticProperties,
  hasMagnetoelasticProperties,
  materialCatalogSelectionSnapshot,
  materialClassPropertiesFromDraft,
  materialClassPropertiesToDraft,
  materialSourceChanges,
  normalizeElasticSymmetry,
  publicationRequirement,
  resolveMaterialClass,
  resolveMaterialMechanicalDamping,
  validateElasticBornStability,
  type MaterialCatalogSelection,
  type MaterialClassFilter,
  type MaterialClassPropertyDraft,
  type MaterialSourceSnapshot,
  type Matrix3x3,
} from "@/shared/domain/material/materialLibrary";
import { isElasticSolidRole, isMagneticRole } from "@/shared/domain/physics/objectMagneticModel";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { Checkbox } from "@/shared/ui/Checkbox";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/shared/ui/Dialog";
import { EmptyState } from "@/shared/ui/EmptyState";
import { Input } from "@/shared/ui/Input";
import {
  CrystalOrientationEditor,
  MechanicalDampingEditor,
  Voigt21MatrixEditor,
} from "@/shared/ui/material";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";
import { Textarea } from "@/shared/ui/Textarea";
import {
  MATERIAL_CATALOG_FILTERS, MATERIAL_CLASS_FILTERS, MATERIAL_KIND_LABELS as KIND_LABELS,
  MATERIAL_VERSION_KEY_PATTERN, builtinMaterialFamily, materialCatalogView, publishedMaterialKey,
  type MaterialCatalogFilter,
} from "./materialLibraryCatalog";

export interface MaterialLibraryDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onUseMaterial?: (selection: MaterialCatalogSelection) => Promise<void>;
  modelMaterial?: SceneMaterialResource;
  targetObjectRole?: string | null;
}

interface ReferenceDraft { key: string; label: string; url: string; citation: string }
interface EditorDraft {
  key: string;
  version: number;
  mode: "create" | "edit";
  id: string | null;
  baseRevision: number | null;
  materialClass: MaterialClass;
  name: string;
  summary: string;
  properties: MaterialClassPropertyDraft;
  references: ReferenceDraft[];
  source: MaterialSourceSnapshot | null;
  sourceProject: string | null;
  baseline: string;
  conflicted: boolean;
}
type VersionEditor =
  | {
      kind: "publish"; entry: MaterialLibraryEntryResource;
      family: string; initialFamily: string; version: string;
      displayName: string; sourceProject: string | null;
    }
  | { kind: "manage"; published: PublishedMaterialVersion; displayName: string; archived: boolean };

type FocusTarget = "name" | "detail-heading" | "search" | "version-display-name";

interface Feedback { kind: "error" | "success"; message: string; conflict?: boolean; field?: string }
type CatalogNavigation =
  | { kind: "back" | "close" | "refresh" | "cancel" }
  | { kind: "select"; id: string }
  | { kind: "draft"; draft: EditorDraft };
type Confirmation = { title: string; message: string } & (
  | { kind: "discard"; navigation: CatalogNavigation }
  | { kind: "delete"; entry: MaterialLibraryEntryResource }
);

function versionEditorDirty(editor: VersionEditor): boolean {
  if (editor.kind === "manage") {
    return editor.displayName !== editor.published.display_name || editor.archived !== editor.published.archived;
  }
  return editor.displayName !== editor.entry.name || editor.family !== editor.initialFamily || Boolean(editor.version);
}
function safeUuid(): string {
  return typeof globalThis.crypto?.randomUUID === "function"
    ? globalThis.crypto.randomUUID()
    : `${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 12)}`;
}
function referenceDraft(reference: MaterialReferenceResource = {}): ReferenceDraft {
  return { key: safeUuid(), label: reference.label ?? "", url: reference.url ?? "", citation: reference.citation ?? "" };
}
function signature(draft: Omit<EditorDraft, "baseline"> | EditorDraft): string {
  return JSON.stringify({
    materialClass: draft.materialClass,
    name: draft.name, summary: draft.summary, properties: draft.properties, source: draft.source,
    sourceProject: draft.sourceProject,
    references: draft.references.map(({ label, url, citation }) => ({ label, url, citation })),
  });
}
function makeDraft(input: {
  materialClass?: MaterialClass;
  name: string; summary?: string | null; properties: MaterialPropertiesResource;
  references?: readonly MaterialReferenceResource[] | null; source?: MaterialSourceSnapshot | null;
  entry?: MaterialLibraryEntryResource; sourceProject?: string | null;
}): EditorDraft {
  const materialClass = input.materialClass ?? resolveMaterialClass(input.entry ?? input.source);
  const draft: EditorDraft = {
    key: safeUuid(), version: 0, mode: input.entry ? "edit" : "create",
    id: input.entry?.id ?? null, baseRevision: input.entry?.revision ?? null,
    materialClass,
    name: input.name, summary: input.summary ?? "",
    properties: materialClassPropertiesToDraft(materialClass, input.properties),
    references: (input.references ?? []).map(referenceDraft), source: input.source ?? null,
    sourceProject: input.sourceProject ?? input.entry?.source_project ?? null, baseline: "", conflicted: false,
  };
  draft.baseline = signature(draft);
  return draft;
}
function sceneProperties(material: SceneMaterialResource): MaterialPropertiesResource {
  const properties = (material.properties ?? {}) as Record<string, unknown>;
  const optionalNumber = (key: string): number | null => {
    const value = properties[key];
    return typeof value === "number" && Number.isFinite(value) ? value : null;
  };
  const optionalString = <T extends string>(key: string, allowed: readonly T[]): T | null => {
    const value = properties[key];
    return typeof value === "string" && (allowed as readonly string[]).includes(value)
      ? (value as T)
      : null;
  };
  const materialClass = resolveMaterialClass(material);
  const rawSymmetry = normalizeElasticSymmetry(properties.elastic_symmetry);
  const base: MaterialPropertiesResource = {
    Ms: optionalNumber("Ms"),
    Aex: optionalNumber("Aex"),
    Dind: optionalNumber("Dind"),
    Dbulk: optionalNumber("Dbulk"),
    ...(materialClass !== "elastic_solid" ? { alpha: optionalNumber("alpha") ?? Number.NaN } : {}),
  };
  const density = optionalNumber("density_kg_m3");
  if (density !== null) base.density_kg_m3 = density;
  if (rawSymmetry !== null) base.elastic_symmetry = rawSymmetry;
  for (const key of [
    "youngs_modulus_pa", "poissons_ratio", "c11_pa", "c12_pa", "c44_pa",
    "c13_pa", "c33_pa", "c14_pa", "c22_pa", "c23_pa", "c55_pa", "c66_pa",
    "mechanical_damping_eta_m_per_s",
    "b1_j_m3", "b2_j_m3", "b3_j_m3", "b4_j_m3", "lambda_s", "lambda_100", "lambda_111",
  ] as const) {
    const num = optionalNumber(key);
    if (num !== null) base[key] = num;
  }
  if (
    Array.isArray(properties.voigt_21_pa) &&
    properties.voigt_21_pa.length === 21 &&
    properties.voigt_21_pa.every((v) => typeof v === "number" && Number.isFinite(v))
  ) {
    base.voigt_21_pa = [...properties.voigt_21_pa];
  }
  if (
    Array.isArray(properties.crystal_rotation_so3) &&
    properties.crystal_rotation_so3.length === 3 &&
    properties.crystal_rotation_so3.every(
      (row) =>
        Array.isArray(row) &&
        row.length === 3 &&
        row.every((v) => typeof v === "number" && Number.isFinite(v)),
    )
  ) {
    base.crystal_rotation_so3 = (properties.crystal_rotation_so3 as number[][]).map((row) => [...row]);
  }
  if (
    properties.mechanical_damping &&
    typeof properties.mechanical_damping === "object" &&
    !Array.isArray(properties.mechanical_damping)
  ) {
    base.mechanical_damping = properties.mechanical_damping as MaterialPropertiesResource["mechanical_damping"];
  }
  const melKind = optionalString("magnetoelastic_kind", ["isotropic", "cubic", "hexagonal"] as const);
  if (melKind !== null) base.magnetoelastic_kind = melKind;
  const anisoRef = optionalString("anisotropy_reference", ["clamped", "stress_free"] as const);
  if (anisoRef !== null) base.anisotropy_reference = anisoRef;
  if (typeof properties.include_lattice_rotation === "boolean") {
    base.include_lattice_rotation = properties.include_lattice_rotation;
  }
  return base;
}
function requestFromDraft(draft: EditorDraft): { request: MaterialLibraryWriteRequest } | { error: string; field: string } {
  const name = draft.name.trim();
  if (!name) return { error: "Material name is required.", field: "name" };
  const parsed = materialClassPropertiesFromDraft(draft.materialClass, draft.properties);
  if ("error" in parsed) return parsed;
  const references: MaterialReferenceResource[] = [];
  for (const [index, reference] of draft.references.entries()) {
    const label = reference.label.trim();
    const url = reference.url.trim();
    const citation = reference.citation.trim();
    if (url && !safeReferenceUrl(url)) return { error: `Reference ${index + 1} URL must use http or https.`, field: `reference-${reference.key}-url` };
    if (label || url || citation) references.push({ ...(label ? { label } : {}), ...(url ? { url } : {}), ...(citation ? { citation } : {}) });
  }
  return {
    request: {
      material_class: draft.materialClass,
      name, summary: draft.summary.trim() || null, properties: parsed.properties, references,
      source: draft.source ? copyMaterialSource(draft.source) : null,
      ...(draft.sourceProject ? { source_project: draft.sourceProject } : {}),
    },
  };
}

function resolveUseInModelCompatibilityReason(
  materialClass: MaterialClass,
  targetObjectRole?: string | null,
): string | null {
  if (!targetObjectRole) return null;
  if (isElasticSolidRole(targetObjectRole)) {
    return materialClass !== "elastic_solid"
      ? "Requires an elastic_solid material for NonMagneticSolid objects"
      : null;
  }
  if (isMagneticRole(targetObjectRole)) {
    return materialClass === "elastic_solid"
      ? "Elastic solid materials apply to NonMagneticSolid objects"
      : null;
  }
  if (materialClass === "elastic_solid") {
    return "Elastic solid materials apply to NonMagneticSolid objects";
  }
  if (materialClass === "magnetoelastic") {
    return "Magnetoelastic materials require a magnetic object";
  }
  return null;
}

function draftElasticPropsForMath(p: MaterialClassPropertyDraft): MaterialPropertiesResource {
  const parseNum = (text: string): number | null => {
    const trimmed = text.trim();
    if (!trimmed) return null;
    const value = Number(trimmed);
    return Number.isFinite(value) ? value : null;
  };
  return {
    elastic_symmetry: p.elastic_symmetry,
    youngs_modulus_pa: parseNum(p.youngs_modulus_pa),
    poissons_ratio: parseNum(p.poissons_ratio),
    c11_pa: parseNum(p.c11_pa),
    c12_pa: parseNum(p.c12_pa),
    c44_pa: parseNum(p.c44_pa),
    c13_pa: parseNum(p.c13_pa),
    c33_pa: parseNum(p.c33_pa),
    c14_pa: parseNum(p.c14_pa),
    c22_pa: parseNum(p.c22_pa),
    c23_pa: parseNum(p.c23_pa),
    c55_pa: parseNum(p.c55_pa),
    c66_pa: parseNum(p.c66_pa),
    voigt_21_pa: p.voigt_21_pa,
  };
}

function liveDraftStiffness6x6(draft: EditorDraft): number[][] | null {
  if (draft.materialClass === "ferromagnet") return null;
  const assembled = assembleVoigt6x6FromProperties(draftElasticPropsForMath(draft.properties));
  return assembled.ok ? assembled.matrix : null;
}

function liveDraftBornError(draft: EditorDraft): string | null {
  if (draft.materialClass === "ferromagnet") return null;
  const p = draft.properties;
  const sym = p.elastic_symmetry;
  const parsed = draftElasticPropsForMath(p);
  if (sym === "isotropic") {
    if (parsed.youngs_modulus_pa === null && parsed.poissons_ratio === null) return null;
    return validateElasticBornStability(sym, parsed);
  }
  if (sym === "anisotropic") {
    return validateElasticBornStability(sym, parsed);
  }
  const hasAny = [
    parsed.c11_pa,
    parsed.c12_pa,
    parsed.c44_pa,
    parsed.c13_pa,
    parsed.c33_pa,
    parsed.c14_pa,
    parsed.c22_pa,
    parsed.c23_pa,
    parsed.c55_pa,
    parsed.c66_pa,
  ].some((v) => v !== null);
  if (!hasAny) return null;
  return validateElasticBornStability(sym, parsed);
}

function safeReferenceUrl(value: string): string | null {
  try {
    const url = new URL(value);
    return url.protocol === "https:" || url.protocol === "http:" ? url.href : null;
  } catch { return null; }
}

/** Scope changes retire drafts and late acknowledgements without touching the shared catalog. */
export function MaterialLibraryDialog(props: MaterialLibraryDialogProps) {
  const sessionScopeKey = sessionRequestScopeKey(useSessionResourceIdentity());
  const returnFocus = useRef<HTMLElement | null>(null);
  const captureReturnFocus = useCallback(() => {
    const active = document.activeElement;
    if (active instanceof HTMLElement && !active.closest(".fm-material-library")) {
      returnFocus.current = active;
    }
  }, []);
  const restoreReturnFocus = useCallback(() => {
    const target = returnFocus.current;
    if (target?.isConnected) target.focus();
  }, []);
  return <MaterialLibraryContent
    key={`${sessionScopeKey ?? "no-session"}:${props.modelMaterial?.id ?? "catalog"}:${props.open}`}
    {...props} captureReturnFocus={captureReturnFocus} restoreReturnFocus={restoreReturnFocus} sessionScopeKey={sessionScopeKey}
  />;
}

interface CatalogPosition {
  readonly filter: MaterialCatalogFilter;
  readonly classFilter: MaterialClassFilter;
  readonly query: string;
  readonly showArchived: boolean;
  readonly selectedId: string | null;
  readonly detailVisible: boolean;
}

type CatalogPositionAction =
  | { type: "filter"; filter: MaterialCatalogFilter }
  | { type: "classFilter"; classFilter: MaterialClassFilter }
  | { type: "query"; query: string }
  | { type: "toggleArchived" }
  | { type: "select"; selectedId: string | null }
  | { type: "selectSaved"; selectedId: string | null }
  | { type: "showDetail"; visible: boolean };

function updateCatalogPosition(
  position: CatalogPosition,
  action: CatalogPositionAction,
): CatalogPosition {
  switch (action.type) {
    case "filter": return { ...position, filter: action.filter };
    case "classFilter": return { ...position, classFilter: action.classFilter };
    case "query": return { ...position, query: action.query };
    case "toggleArchived": {
      const showArchived = !position.showArchived;
      const filter = showArchived && position.filter !== "published" ? "all" : position.filter;
      return { ...position, filter, showArchived };
    }
    case "select": return { ...position, selectedId: action.selectedId };
    case "selectSaved": return { ...position, selectedId: action.selectedId, query: "", filter: "all", classFilter: "all" };
    case "showDetail": return { ...position, detailVisible: action.visible };
  }
}

function MaterialLibraryContent({
  open, onOpenChange, onUseMaterial, modelMaterial, targetObjectRole, captureReturnFocus, restoreReturnFocus, sessionScopeKey,
}: MaterialLibraryDialogProps & {
  captureReturnFocus: () => void;
  restoreReturnFocus: () => void;
  sessionScopeKey: string | null;
}) {
  const kernel = useKernel();
  const { api, resources, authoringHistory } = kernel;
  const library = useMaterialLibraryResource({ enabled: open });
  const versionMutations = useMaterialLibraryVersionMutations();
  const scene = useSceneResource({ enabled: open && !onUseMaterial });
  const prefix = useId();
  const searchRef = useRef<HTMLInputElement>(null);
  const alive = useRef(true);
  useEffect(() => { alive.current = true; return () => { alive.current = false; }; }, []);
  const [{ detailVisible, filter, classFilter, query, selectedId, showArchived }, moveCatalog] =
    useReducer(updateCatalogPosition, {
      detailVisible: false,
      filter: "all",
      classFilter: "all",
      query: "",
      selectedId: null,
      showArchived: false,
    });
  const [focusRequest, setFocusRequest] = useState(0);
  const focusTarget = useRef<FocusTarget | null>(null);
  useEffect(() => {
    if (focusTarget.current) document.getElementById(`${prefix}-${focusTarget.current}`)?.focus();
    focusTarget.current = null;
  }, [focusRequest, prefix]);
  const [draft, setDraft] = useState<EditorDraft | null>(null);
  const [versionEditor, setVersionEditor] = useState<VersionEditor | null>(null);
  const draftRef = useRef<EditorDraft | null>(null);
  const [feedback, setFeedback] = useState<Feedback | null>(null);
  const [confirmation, setConfirmation] = useState<Confirmation | null>(null);
  const pendingRef = useRef(new Set<string>());
  const [pending, setPending] = useState<ReadonlySet<string>>(new Set());
  const entries = library.data?.entries ?? [];
  const catalog = materialCatalogView(entries, library.data?.versions ?? [], filter, query, showArchived, classFilter);
  const filtered = catalog.groups.flatMap((group) => group.rows);
  const first = filtered[0];
  const selected = selectedId ? entries.find((entry) => entry.id === selectedId) : first && "entry" in first ? first.entry : undefined;
  const selectedVersion = selectedId ? catalog.visibleVersions.find(({ source }) => source.catalog_id === selectedId)
    : first && "published" in first ? first.published : undefined;
  const versionEditorId = versionEditor?.kind === "publish" ? versionEditor.entry.id : versionEditor?.published.source.catalog_id;
  const view = draft?.key ?? versionEditorId ?? selected?.id ?? selectedVersion?.source.catalog_id ?? "empty";
  const viewRef = useRef(view);
  const viewEpoch = useRef(0);
  useLayoutEffect(() => { viewRef.current = view; }, [view]);
  const dirty = Boolean(draft && signature(draft) !== draft.baseline);
  const saving = Boolean(draft && pending.has(`save:${draft.key}`));
  const savingVersion = Boolean(versionEditorId && pending.has(`version:${versionEditorId}`));
  const fieldId = (key: string) => `${prefix}-${key}`;
  function captureView(expectedView: string) {
    const epoch = viewEpoch.current;
    return () => alive.current && open && viewEpoch.current === epoch && viewRef.current === expectedView;
  }

  function focusAfterRender(target: FocusTarget) {
    focusTarget.current = target;
    setFocusRequest((value) => value + 1);
  }
  function replaceDraft(next: EditorDraft | null) {
    const previous = draftRef.current;
    draftRef.current = next;
    if (next) {
      viewRef.current = next.key;
      moveCatalog({ type: "showDetail", visible: true });
      if (previous?.key !== next.key) focusAfterRender("name");
    }
    setDraft(next);
  }
  function updateDraft(patch: Partial<EditorDraft>) {
    const current = draftRef.current;
    if (!current) return;
    replaceDraft({ ...current, ...patch, version: current.version + 1 });
    setFeedback(null);
  }
  function startPending(key: string): boolean {
    if (pendingRef.current.has(key)) return false;
    pendingRef.current.add(key);
    setPending(new Set(pendingRef.current));
    return true;
  }
  function finishPending(key: string) {
    pendingRef.current.delete(key);
    if (alive.current) setPending(new Set(pendingRef.current));
  }
  function applyNavigation(navigation: CatalogNavigation) {
    viewEpoch.current += 1;
    setVersionEditor(null);
    replaceDraft(navigation.kind === "draft" ? navigation.draft : null);
    setFeedback(null);
    switch (navigation.kind) {
      case "back":
        moveCatalog({ type: "showDetail", visible: false });
        focusAfterRender("search");
        break;
      case "close":
        viewRef.current = "closed";
        onOpenChange(false);
        break;
      case "refresh":
        library.refetch();
        focusAfterRender("search");
        break;
      case "cancel":
        if (selected || selectedVersion) focusAfterRender("detail-heading");
        else {
          moveCatalog({ type: "showDetail", visible: false });
          focusAfterRender("search");
        }
        break;
      case "select":
        viewRef.current = navigation.id;
        moveCatalog({ type: "select", selectedId: navigation.id });
        moveCatalog({ type: "showDetail", visible: true });
        focusAfterRender("detail-heading");
        break;
    }
  }
  function requestNavigation(navigation: CatalogNavigation) {
    if ((draftRef.current && signature(draftRef.current) !== draftRef.current.baseline) ||
      (versionEditor && versionEditorDirty(versionEditor))) {
      setConfirmation({
        kind: "discard", title: "Discard unsaved changes?", navigation,
        message: saving || savingVersion ? "Your draft has unsaved changes. A save already in progress can still complete." : "Your material draft has unsaved changes.",
      });
    } else applyNavigation(navigation);
  }
  function applyConfirmation() {
    setConfirmation(null);
    if (!confirmation || !alive.current || !open) return;
    if (confirmation.kind === "discard") applyNavigation(confirmation.navigation);
    else void deleteEntry(confirmation.entry);
  }
  function dismissConfirmation() {
    setConfirmation(null);
    if (draftRef.current || versionEditor) {
      moveCatalog({ type: "showDetail", visible: true });
      focusAfterRender(versionEditor ? "version-display-name" : "name");
    }
  }
  function newCustom() {
    requestNavigation({ kind: "draft", draft: makeDraft({
      materialClass: "ferromagnet",
      name: "", properties: { Ms: null, Aex: null, alpha: 0.01, Dind: null, Dbulk: null },
    }) });
  }
  function newVariant(selection: MaterialCatalogSelection) {
    const { name, source } = materialCatalogSelectionSnapshot(selection);
    const summary = "id" in selection ? selection.summary : null;
    const materialClass = resolveMaterialClass("id" in selection ? selection : source);
    requestNavigation({ kind: "draft", draft: makeDraft({
      materialClass,
      name: `${name} variant`, summary, properties: source.properties, references: source.references, source,
    }) });
  }
  function edit(entry: MaterialLibraryEntryResource) {
    requestNavigation({ kind: "draft", draft: makeDraft({ ...entry, materialClass: resolveMaterialClass(entry), source: entry.source ?? null, entry }) });
  }
  function copyModel() {
    if (!modelMaterial) return;
    const project = kernel.projectDocument?.getSnapshot();
    requestNavigation({ kind: "draft", draft: makeDraft({
      materialClass: resolveMaterialClass(modelMaterial),
      name: modelMaterial.name, properties: sceneProperties(modelMaterial),
      references: modelMaterial.references, source: modelMaterial.source ?? null,
      sourceProject: project?.state === "ready" ? project.resource.name : null,
    }) });
  }
  function reloadEntry() { requestNavigation({ kind: "refresh" }); }

  async function saveDraft(continueToPublish = false) {
    const snapshot = draftRef.current;
    if (!snapshot) return;
    if (snapshot.conflicted) {
      setFeedback({ kind: "error", message: "Reload the current catalog entry before saving again.", conflict: true });
      return;
    }
    const parsed = requestFromDraft(snapshot);
    if ("error" in parsed) {
      setFeedback({ kind: "error", message: parsed.error, field: parsed.field });
      document.getElementById(fieldId(parsed.field))?.focus();
      return;
    }
    if (continueToPublish) {
      const requirement = publicationRequirement({
        material_class: snapshot.materialClass,
        properties: parsed.request.properties,
      });
      if (requirement) {
        setFeedback({ kind: "error", ...requirement });
        document.getElementById(fieldId(requirement.field))?.focus();
        return;
      }
    }
    const operationKey = `save:${snapshot.key}`;
    const isCurrent = captureView(snapshot.key);
    if (!startPending(operationKey)) return;
    setFeedback(null);
    try {
      const saved = snapshot.mode === "edit" && snapshot.id !== null && snapshot.baseRevision !== null
        ? await api.workspace.updateMaterial(snapshot.id, { ...parsed.request, base_revision: snapshot.baseRevision })
        : await api.workspace.createMaterial(parsed.request);
      resources.invalidate(MATERIAL_LIBRARY_RESOURCE_KEY, saved.catalog_revision);
      if (!isCurrent()) return;
      const current = draftRef.current;
      if (!current || current.key !== snapshot.key) return;
      if (current.version === snapshot.version) {
        replaceDraft(null);
        moveCatalog({ type: "selectSaved", selectedId: saved.id });
        if (continueToPublish) beginPublish(saved);
        else setFeedback({ kind: "success", message: "Material saved to database." });
      } else {
        replaceDraft({ ...current, mode: "edit", id: saved.id, baseRevision: saved.revision, baseline: signature(snapshot) });
        setFeedback({ kind: "success", message: "Material saved to database; newer edits remain unsaved." });
      }
    } catch (error) {
      if (isCurrent()) {
        const conflict = error instanceof ControlRoomApiError && error.status === 409;
        const current = draftRef.current;
        if (conflict && current?.key === snapshot.key) replaceDraft({ ...current, conflicted: true });
        setFeedback({ kind: "error", message: error instanceof Error ? error.message : String(error), conflict });
      }
    } finally { finishPending(operationKey); }
  }

  async function deleteEntry(entry: MaterialLibraryEntryResource) {
    if (entry.kind === "builtin") return;
    const operationKey = `delete:${entry.id}`;
    const isCurrent = captureView(entry.id);
    if (!startPending(operationKey)) return;
    try {
      const deleted = await api.workspace.deleteMaterial(entry.id, { base_revision: entry.revision });
      resources.invalidate(MATERIAL_LIBRARY_RESOURCE_KEY, deleted.revision);
      if (!isCurrent()) return;
      moveCatalog({ type: "select", selectedId: null });
      setFeedback({ kind: "success", message: "Material removed from database. Model copies are unchanged." });
    } catch (error) {
      if (isCurrent()) setFeedback({ kind: "error", message: error instanceof Error ? error.message : String(error), conflict: error instanceof ControlRoomApiError && error.status === 409 });
    } finally { finishPending(operationKey); }
  }
  function confirmDelete(entry: MaterialLibraryEntryResource) {
    setConfirmation({
      kind: "delete", title: `Delete ${entry.name}?`, entry,
      message: "Copies already saved in models remain unchanged. This removes only the shared database entry.",
    });
  }

  async function importIntoModel(selection: MaterialCatalogSelection) {
    const id = "id" in selection ? selection.id : selection.source.catalog_id;
    const operationKey = `use:${id}`;
    const isCurrent = captureView(id);
    const { name, source } = materialCatalogSelectionSnapshot(selection);
    const materialClass = resolveMaterialClass("id" in selection ? selection : source);
    if (!startPending(operationKey)) return;
    setFeedback(null);
    try {
      if (onUseMaterial) {
        await onUseMaterial(selection);
        onOpenChange(false);
        return;
      }
      else {
        if (!sessionScopeKey) throw new Error("Open a model before using a database material.");
        const materialId = `mat:${safeUuid()}`;
        const historyGeneration = authoringHistory?.getGeneration?.();
        const isCurrentSessionScope = () => kernel.commands.getSessionScopeKey() === sessionScopeKey &&
          (historyGeneration === undefined || authoringHistory?.getGeneration?.() === historyGeneration);
        const response = await runAuthoringMutationWithHistory({
          api, authoringHistory,
          selection: kernel.selection,
          resourceData: { [MODEL_SCENE_PATH]: scene.data },
          sessionScopeKey, isCurrentSessionScope,
        }, `Use material ${name}`, async ({ baseRevision }) => api.model.createMaterial(
          materialId, name, source.properties, source.references ?? [],
          authoringWriteOptions(baseRevision ?? scene.data?.revision, sessionScopeKey),
          {
            source,
            ...(materialClass !== "ferromagnet" ? { materialClass } : {}),
          },
        ));
        if (isCurrentSessionScope()) {
          publishCommittedSceneResource(
            resources,
            response.committed_scene,
            response.scene_revision,
            undefined,
            true,
            sessionScopeKey,
            api.resourceCacheScope,
          );
          invalidateAuthoringMutationDependents(resources, "material", response.scene_revision);
          resources.invalidate(resolveMaterialResourceKey(materialId), response.scene_revision);
        }
      }
      if (isCurrent()) onOpenChange(false);
    } catch (error) {
      if (isCurrent()) setFeedback({ kind: "error", message: error instanceof Error ? error.message : String(error) });
    } finally { finishPending(operationKey); }
  }

  function beginPublish(entry: MaterialLibraryEntryResource) {
    const sourceProject = entry.source_project ?? entry.source?.version?.source_project ?? null;
    const family = entry.source?.version?.family ?? builtinMaterialFamily(entry.source?.catalog_id ?? entry.id) ?? "";
    setVersionEditor({
      kind: "publish", entry, family, initialFamily: family, version: "", displayName: entry.name, sourceProject,
    });
    setFeedback(null);
    moveCatalog({ type: "showDetail", visible: true });
    focusAfterRender("version-display-name");
  }

  function beginManage(published: PublishedMaterialVersion) {
    setVersionEditor({ kind: "manage", published, displayName: published.display_name, archived: published.archived });
    moveCatalog({ type: "showDetail", visible: true });
    setFeedback(null);
    focusAfterRender("version-display-name");
  }

  async function saveVersion() {
    if (!versionEditor || !versionEditorId) return;
    const displayName = versionEditor.displayName.trim();
    if (!displayName) {
      setFeedback({ kind: "error", field: "version-display-name", message: "Display name is required." });
      focusAfterRender("version-display-name");
      return;
    }
    const operationKey = `version:${versionEditorId}`;
    const isCurrent = captureView(versionEditorId);
    if (!startPending(operationKey)) return;
    setFeedback(null);
    try {
      let saved: PublishedMaterialVersion;
      if (versionEditor.kind === "publish") {
        saved = await versionMutations.publish({
          material_id: versionEditor.entry.id, base_revision: versionEditor.entry.revision,
          version: versionEditor.version, family: versionEditor.family, display_name: displayName,
          ...(versionEditor.sourceProject ? { source_project: versionEditor.sourceProject } : {}),
        });
      } else {
        const sourceVersion = versionEditor.published.source.version;
        if (!sourceVersion) throw new Error("This publication is missing its version key.");
        saved = await versionMutations.update(sourceVersion.family, sourceVersion.version, {
          base_revision: versionEditor.published.revision, display_name: displayName, archived: versionEditor.archived,
        });
      }
      if (!isCurrent()) return;
      setVersionEditor(null);
      moveCatalog({ type: "selectSaved", selectedId: saved.archived && !showArchived ? null : saved.source.catalog_id });
      setFeedback({ kind: "success", message: versionEditor.kind === "publish" ? "Material version published." : "Version details saved." });
      focusAfterRender("search");
    } catch (error) {
      if (isCurrent()) setFeedback({
        kind: "error", message: error instanceof Error ? error.message : String(error),
        conflict: error instanceof ControlRoomApiError && error.status === 409,
      });
    } finally { finishPending(operationKey); }
  }

  const source = draft ? draft.source : versionEditor?.kind === "publish" ? versionEditor.entry.source
    : selectedVersion ? selectedVersion.original : selected?.source;
  const publishedSource = selectedVersion?.source;
  const preview = versionEditor?.kind === "publish" ? versionEditor.entry : publishedSource ?? selected;
  const draftParsed = draft ? materialClassPropertiesFromDraft(draft.materialClass, draft.properties) : null;
  const shownProperties = draftParsed
    ? ("properties" in draftParsed ? draftParsed.properties : null)
    : preview?.properties;
  const shownReferences = draft
    ? draft.references.map(({ label, url, citation }) => ({ label: label.trim(), url: url.trim(), citation: citation.trim() }))
    : preview?.references;
  const differences = source && shownProperties ? materialSourceChanges(shownProperties, shownReferences, source) : [];
  const catalogChanged = Boolean(draft?.mode === "edit" && entries.find((entry) => entry.id === draft.id)?.revision !== draft.baseRevision);
  const selectedClass = selected ? resolveMaterialClass(selected) : "ferromagnet";
  const selectedVersionClass = selectedVersion ? resolveMaterialClass(selectedVersion.source) : "ferromagnet";
  const publishBlock = selected ? publicationRequirement(selected) : null;
  const selectedUseBlock = selected ? resolveUseInModelCompatibilityReason(selectedClass, targetObjectRole) : null;
  const selectedVersionUseBlock = selectedVersion ? resolveUseInModelCompatibilityReason(selectedVersionClass, targetObjectRole) : null;
  const draftBornError = draft ? liveDraftBornError(draft) : null;

  return <>
    <Dialog open={open} onOpenChange={(next) => { if (!next) requestNavigation({ kind: "close" }); else onOpenChange(true); }}>
      <DialogContent className="fm-material-library" aria-describedby={fieldId("description")}
        onOpenAutoFocus={(event) => {
          captureReturnFocus();
          event.preventDefault(); searchRef.current?.focus();
        }}
        onCloseAutoFocus={(event) => { event.preventDefault(); restoreReturnFocus(); }}>
        <DialogHeader className="fm-material-library__header">
          <div className="fm-material-library__title-row">
            <span className="fm-material-library__title-icon" aria-hidden="true">
              <Database size={16} />
            </span>
            <div className="fm-material-library__title-copy">
              <DialogTitle>Material database</DialogTitle>
              <DialogDescription id={fieldId("description")}>Shared across projects. Models keep independent copies of their parameters and sources.</DialogDescription>
            </div>
          </div>
          <Button className="fm-material-library__close" size="icon" variant="ghost" type="button" aria-label="Close material database" onClick={() => requestNavigation({ kind: "close" })}><X aria-hidden="true" size={16} /></Button>
        </DialogHeader>
        <div className="fm-material-library__layout" data-detail-open={detailVisible ? "true" : "false"}>
          <section className="fm-material-library__catalog" aria-label="Material catalog">
            <div className="fm-material-library__toolbar">
              <label className="sr-only" htmlFor={fieldId("search")}>Search materials</label>
              <div className="fm-material-library__search">
                <Search className="fm-material-library__search-icon" aria-hidden="true" size={14} />
                <Input id={fieldId("search")} ref={searchRef} type="search" placeholder="Search materials, families, or keys…" value={query} onChange={(event) => { if (!draftRef.current && !versionEditor) viewEpoch.current += 1; moveCatalog({ type: "query", query: event.target.value }); }} />
              </div>
              <SegmentedControl aria-label="Material origin" columns={3} options={MATERIAL_CATALOG_FILTERS} value={filter} onValueChange={(value) => { if (!draftRef.current && !versionEditor) viewEpoch.current += 1; moveCatalog({ type: "filter", filter: value }); }} />
              <SegmentedControl aria-label="Material class" columns={2} options={MATERIAL_CLASS_FILTERS} value={classFilter} onValueChange={(value) => { if (!draftRef.current && !versionEditor) viewEpoch.current += 1; moveCatalog({ type: "classFilter", classFilter: value }); }} />
              <div className="fm-material-library__catalog-actions">
                <Button size="sm" type="button" variant="primary" onClick={newCustom}><Plus data-icon="inline-start" aria-hidden="true" size={13} />New material</Button>
                <Button size="sm" type="button" variant="ghost" onClick={() => library.refetch()}><RefreshCw data-icon="inline-start" aria-hidden="true" size={12} />Refresh</Button>
                <Button size="sm" type="button" variant="ghost" aria-pressed={showArchived} onClick={() => {
                  moveCatalog({ type: "toggleArchived" });
                }}><Archive data-icon="inline-start" aria-hidden="true" size={12} />Show archived versions</Button>
              </div>
              {modelMaterial ? <Button className="fm-material-library__model-copy" size="sm" type="button" variant="secondary" onClick={copyModel}><Save data-icon="inline-start" aria-hidden="true" size={13} />Save model copy to database</Button> : null}
              <p className="fm-material-library__count">{filtered.length} {filtered.length === 1 ? "material" : "materials"}</p>
            </div>
            {library.error || library.refreshError ? <div className="fm-material-library__notice fm-material-library__notice--sidebar" role="alert">Could not load the material database. {(library.error ?? library.refreshError)?.message}<Button type="button" size="sm" onClick={() => library.refetch()}>Retry</Button></div> : null}
            <div className="fm-material-library__list" aria-busy={library.status === "loading" || library.status === "stale"}>
              {catalog.groups.map(({ family, title, rows }) => (
                <div key={family ?? rows[0]?.id} className={family ? "fm-material-library__group" : undefined} role={family ? "group" : undefined}
                  aria-label={family ? `${title} materials` : undefined} data-material-family={family ?? undefined}>
                  {family ? <h3 className="fm-material-library__family">{title}</h3> : null}
                  {rows.map((row) => {
                    const published = "published" in row ? row.published : null;
                    const entry = "entry" in row ? row.entry : null;
                    const rowClass = resolveMaterialClass(published ? published.source : entry);
                    const active = view === row.id && !draft && !versionEditor;
                    return <Button key={row.id} type="button" variant="ghost" className="fm-material-library__item"
                      data-material-id={row.id} data-material-class={rowClass} data-active={active ? "true" : undefined}
                      data-version={published ? "true" : undefined} aria-pressed={active}
                      onClick={() => requestNavigation({ kind: "select", id: row.id })}>
                      <span className="fm-material-library__item-title">
                        <strong>{published?.display_name ?? entry?.name}</strong>
                        <span className="fm-material-library__item-badges">
                          <MaterialClassBadge materialClass={rowClass} />
                          <Badge variant={published ? (published.archived ? "default" : "accent") : "secondary"}>{published ? (published.archived ? "Archived" : "Published") : entry && KIND_LABELS[entry.kind]}</Badge>
                        </span>
                      </span>
                      <span className={published ? "fm-material-library__item-subtitle fm-material-library__item-subtitle--mono" : "fm-material-library__item-subtitle"}>{published ? publishedMaterialKey(published) : entry?.summary || `Revision ${entry?.revision}`}</span>
                    </Button>;
                  })}
                </div>
              ))}
              {!library.data && library.status === "loading" ? <p className="fm-material-library__empty" role="status">Loading material database…</p> : null}
              {library.data && !filtered.length ? <EmptyState size="compact" heading="No matching materials" description="Change the search, class, or origin filter, or add a material." /> : null}
            </div>
          </section>
          <section className="fm-material-library__detail" aria-label={draft || versionEditor ? "Material editor" : "Material details"}>
            <div className="fm-material-library__detail-body">
              <Button className="fm-material-library__back" type="button" size="sm" onClick={() => requestNavigation({ kind: "back" })}>Back to materials</Button>
              {versionEditor ? (
                <form id={fieldId("version-form")} className="fm-material-library__form"
                  onSubmit={(event) => { event.preventDefault(); void saveVersion(); }} aria-busy={savingVersion}>
                  <div className="fm-material-library__detail-header">
                    <h3 className="fm-material-library__form-title">{versionEditor.kind === "publish" ? "Publish a material version" : "Manage published version"}</h3>
                    <p className="fm-material-library__note">
                      {versionEditor.kind === "publish" ? "Publishing freezes these parameters and references under a stable key."
                        : "The display name and archive status can change. The published key and snapshot stay fixed."}
                    </p>
                  </div>
                  <div className="fm-material-library__card">
                    <div className="fm-material-library__field">
                      <label htmlFor={fieldId("version-display-name")}>Display name</label>
                      <Input id={fieldId("version-display-name")} value={versionEditor.displayName} required disabled={savingVersion}
                        aria-invalid={feedback?.field === "version-display-name" || undefined}
                        aria-describedby={feedback?.field === "version-display-name" ? fieldId("feedback") : undefined}
                        onChange={(event) => {
                          setVersionEditor({ ...versionEditor, displayName: event.target.value });
                          if (feedback?.field) setFeedback(null);
                        }} />
                    </div>
                    {versionEditor.kind === "publish" ? <>
                      <div className="fm-material-library__grid">
                        <div className="fm-material-library__field">
                          <label htmlFor={fieldId("family")}>Family key</label>
                          <Input id={fieldId("family")} value={versionEditor.family} required disabled={savingVersion}
                            pattern={MATERIAL_VERSION_KEY_PATTERN} list={fieldId("families")} aria-describedby={fieldId("key-hint")}
                            autoCapitalize="none" spellCheck={false}
                            onChange={(event) => setVersionEditor({ ...versionEditor, family: event.target.value })} />
                          <datalist id={fieldId("families")}>{catalog.families.map((family) => <option key={family} value={family} />)}</datalist>
                        </div>
                        <div className="fm-material-library__field">
                          <label htmlFor={fieldId("version")}>Version key</label>
                          <Input id={fieldId("version")} value={versionEditor.version} required disabled={savingVersion}
                            pattern={MATERIAL_VERSION_KEY_PATTERN} aria-describedby={fieldId("key-hint")}
                            autoCapitalize="none" spellCheck={false}
                            onChange={(event) => setVersionEditor({ ...versionEditor, version: event.target.value })} />
                        </div>
                      </div>
                      <p id={fieldId("key-hint")} className="fm-material-library__note">Start each key with a lowercase ASCII letter. Use up to 48 lowercase letters, digits, and underscores.</p>
                      {versionEditor.family && versionEditor.version ? <p className="fm-material-library__note">Python key <code className="fm-material-library__code">{`fm.materials.${versionEditor.family}.${versionEditor.version}`}</code></p> : null}
                      {versionEditor.sourceProject ? <p className="fm-material-library__note">Copied from project <strong>{versionEditor.sourceProject}</strong></p> : null}
                    </> : <>
                      <p className="fm-material-library__note">Python key <code className="fm-material-library__code">{`fm.materials.${publishedMaterialKey(versionEditor.published)}`}</code></p>
                      <label className="fm-material-library__check">
                        <Checkbox checked={versionEditor.archived} disabled={savingVersion}
                          onChange={(event) => setVersionEditor({ ...versionEditor, archived: event.target.checked })} />
                        Archived
                      </label>
                      <p className="fm-material-library__note">Archived versions stay available to scripts and are hidden from the default catalog view.</p>
                    </>}
                  </div>
                  {versionEditor.kind === "publish" ? <>
                    <MaterialProperties
                      materialClass={resolveMaterialClass(versionEditor.entry)}
                      properties={versionEditor.entry.properties}
                    />
                    <MaterialReferences references={versionEditor.entry.references ?? []} />
                  </> : null}
                </form>
              ) : draft ? <form id={fieldId("editor-form")} className="fm-material-library__form" onSubmit={(event) => { event.preventDefault(); void saveDraft(); }} aria-busy={saving}>
                <div className="fm-material-library__detail-header">
                  <div className="fm-material-library__section-heading">
                    <h3>{draft.mode === "edit" ? "Edit database entry" : "New database entry"}</h3>
                    <span className="fm-material-library__item-badges">
                      <MaterialClassBadge materialClass={draft.materialClass} />
                      <Badge variant="accent">{draft.source ? "Modified" : "Custom"}</Badge>
                    </span>
                  </div>
                  <p className="fm-material-library__note">{dirty ? "Unsaved changes" : "Editing a database entry"}. Saving here does not change any model.</p>
                </div>
                <div className="fm-material-library__card">
                  <div className="fm-material-library__grid">
                    <div className="fm-material-library__field fm-material-library__wide"><label htmlFor={fieldId("name")}>Material name</label><Input id={fieldId("name")} value={draft.name} aria-invalid={feedback?.field === "name" || undefined} aria-describedby={feedback?.field === "name" ? fieldId("feedback") : undefined} onChange={(event) => updateDraft({ name: event.target.value })} /></div>
                    <div className="fm-material-library__field fm-material-library__wide">
                      <label htmlFor={fieldId("material-class")}>Material class</label>
                      <select
                        id={fieldId("material-class")}
                        className="fm-material-library__select"
                        value={draft.materialClass}
                        onChange={(event) => {
                          const nextClass = event.target.value as MaterialClass;
                          updateDraft({ materialClass: nextClass });
                        }}
                      >
                        <option value="ferromagnet">Ferromagnet</option>
                        <option value="magnetoelastic">Magnetoelastic</option>
                        <option value="elastic_solid">Elastic Solid</option>
                      </select>
                    </div>
                    <div className="fm-material-library__field fm-material-library__wide"><label htmlFor={fieldId("summary")}>Summary</label><Textarea id={fieldId("summary")} value={draft.summary} onChange={(event) => updateDraft({ summary: event.target.value })} /></div>
                    {draft.materialClass !== "elastic_solid" ? MATERIAL_PROPERTY_FIELDS.map(({ key, label, unit }) => <div className="fm-material-library__field" key={key} data-invalid={feedback?.field === key || undefined}>
                      <label htmlFor={fieldId(key)}>{label} ({unit})</label><Input id={fieldId(key)} inputMode="decimal" value={draft.properties[key]} aria-invalid={feedback?.field === key || undefined} aria-describedby={feedback?.field === key ? fieldId("feedback") : undefined} onChange={(event) => updateDraft({ properties: { ...draft.properties, [key]: event.target.value } })} />
                    </div>) : null}
                  </div>
                  {draft.materialClass !== "elastic_solid" ? (
                    <p className="fm-material-library__note">
                      {draft.materialClass === "magnetoelastic"
                        ? "Magnetoelastic entries require Ms > 0, Aex >= 0, alpha >= 0, Born-stable stiffness, and coupling constants."
                        : "Blank Ms, Aex, or DMI remains unset. Alpha is required; signed DMI is allowed."}
                    </p>
                  ) : null}
                </div>
                {draft.materialClass !== "ferromagnet" ? (
                  <fieldset className="fm-material-library__card fm-material-library__fieldset" aria-label="Mechanical and elasticity parameters">
                    <div className="fm-material-library__card-head">
                      <h4>Mechanical &amp; elasticity parameters</h4>
                      <span className="fm-material-library__note">SI units (Pa, kg/m³)</span>
                    </div>
                    <div className="fm-material-library__grid">
                      <div className="fm-material-library__field" data-invalid={feedback?.field === "density_kg_m3" || undefined}>
                        <label htmlFor={fieldId("density_kg_m3")}>Density ρ (kg/m³)</label>
                        <Input id={fieldId("density_kg_m3")} inputMode="decimal" value={draft.properties.density_kg_m3}
                          aria-invalid={feedback?.field === "density_kg_m3" || undefined}
                          onChange={(event) => updateDraft({ properties: { ...draft.properties, density_kg_m3: event.target.value } })} />
                      </div>
                      <div className="fm-material-library__field" data-invalid={feedback?.field === "elastic_symmetry" || undefined}>
                        <label htmlFor={fieldId("elastic_symmetry")}>Elastic symmetry</label>
                        <select
                          id={fieldId("elastic_symmetry")}
                          className="fm-material-library__select"
                          value={draft.properties.elastic_symmetry}
                          onChange={(event) => {
                            const nextSym = event.target.value as MaterialElasticSymmetry;
                            const nextVoigt =
                              nextSym === "anisotropic"
                                ? defaultVoigt21FromSymmetry(draftElasticPropsForMath(draft.properties))
                                : draft.properties.voigt_21_pa;
                            updateDraft({
                              properties: {
                                ...draft.properties,
                                elastic_symmetry: nextSym,
                                voigt_21_pa: nextVoigt,
                              },
                            });
                          }}
                        >
                          {ELASTIC_SYMMETRIES.map((sym) => (
                            <option key={sym} value={sym}>
                              {ELASTIC_SYMMETRY_OPTION_LABELS[sym]}
                            </option>
                          ))}
                        </select>
                      </div>
                      {draft.properties.elastic_symmetry === "isotropic" ? <>
                        <div className="fm-material-library__field" data-invalid={feedback?.field === "youngs_modulus_pa" || undefined}>
                          <label htmlFor={fieldId("youngs_modulus_pa")}>Young&apos;s modulus E (Pa)</label>
                          <Input id={fieldId("youngs_modulus_pa")} inputMode="decimal" value={draft.properties.youngs_modulus_pa}
                            aria-invalid={feedback?.field === "youngs_modulus_pa" || undefined}
                            onChange={(event) => updateDraft({ properties: { ...draft.properties, youngs_modulus_pa: event.target.value } })} />
                        </div>
                        <div className="fm-material-library__field" data-invalid={feedback?.field === "poissons_ratio" || undefined}>
                          <label htmlFor={fieldId("poissons_ratio")}>Poisson&apos;s ratio ν (1)</label>
                          <Input id={fieldId("poissons_ratio")} inputMode="decimal" value={draft.properties.poissons_ratio}
                            aria-invalid={feedback?.field === "poissons_ratio" || undefined}
                            onChange={(event) => updateDraft({ properties: { ...draft.properties, poissons_ratio: event.target.value } })} />
                        </div>
                      </> : draft.properties.elastic_symmetry === "anisotropic" ? null : <>
                        <div className="fm-material-library__field" data-invalid={feedback?.field === "c11_pa" || undefined}>
                          <label htmlFor={fieldId("c11_pa")}>C11 (Pa)</label>
                          <Input id={fieldId("c11_pa")} inputMode="decimal" value={draft.properties.c11_pa}
                            aria-invalid={feedback?.field === "c11_pa" || undefined}
                            onChange={(event) => updateDraft({ properties: { ...draft.properties, c11_pa: event.target.value } })} />
                        </div>
                        <div className="fm-material-library__field" data-invalid={feedback?.field === "c12_pa" || undefined}>
                          <label htmlFor={fieldId("c12_pa")}>C12 (Pa)</label>
                          <Input id={fieldId("c12_pa")} inputMode="decimal" value={draft.properties.c12_pa}
                            aria-invalid={feedback?.field === "c12_pa" || undefined}
                            onChange={(event) => updateDraft({ properties: { ...draft.properties, c12_pa: event.target.value } })} />
                        </div>
                        <div className="fm-material-library__field" data-invalid={feedback?.field === "c44_pa" || undefined}>
                          <label htmlFor={fieldId("c44_pa")}>C44 (Pa)</label>
                          <Input id={fieldId("c44_pa")} inputMode="decimal" value={draft.properties.c44_pa}
                            aria-invalid={feedback?.field === "c44_pa" || undefined}
                            onChange={(event) => updateDraft({ properties: { ...draft.properties, c44_pa: event.target.value } })} />
                        </div>
                        {(draft.properties.elastic_symmetry === "hexagonal" ||
                          draft.properties.elastic_symmetry === "trigonal_3m" ||
                          draft.properties.elastic_symmetry === "tetragonal_4mmm" ||
                          draft.properties.elastic_symmetry === "orthorhombic") ? <>
                          <div className="fm-material-library__field" data-invalid={feedback?.field === "c13_pa" || undefined}>
                            <label htmlFor={fieldId("c13_pa")}>C13 (Pa)</label>
                            <Input id={fieldId("c13_pa")} inputMode="decimal" value={draft.properties.c13_pa}
                              aria-invalid={feedback?.field === "c13_pa" || undefined}
                              onChange={(event) => updateDraft({ properties: { ...draft.properties, c13_pa: event.target.value } })} />
                          </div>
                          <div className="fm-material-library__field" data-invalid={feedback?.field === "c33_pa" || undefined}>
                            <label htmlFor={fieldId("c33_pa")}>C33 (Pa)</label>
                            <Input id={fieldId("c33_pa")} inputMode="decimal" value={draft.properties.c33_pa}
                              aria-invalid={feedback?.field === "c33_pa" || undefined}
                              onChange={(event) => updateDraft({ properties: { ...draft.properties, c33_pa: event.target.value } })} />
                          </div>
                        </> : null}
                        {draft.properties.elastic_symmetry === "trigonal_3m" ? (
                          <div className="fm-material-library__field" data-invalid={feedback?.field === "c14_pa" || undefined}>
                            <label htmlFor={fieldId("c14_pa")}>C14 (Pa)</label>
                            <Input id={fieldId("c14_pa")} inputMode="decimal" value={draft.properties.c14_pa}
                              aria-invalid={feedback?.field === "c14_pa" || undefined}
                              onChange={(event) => updateDraft({ properties: { ...draft.properties, c14_pa: event.target.value } })} />
                          </div>
                        ) : null}
                        {(draft.properties.elastic_symmetry === "tetragonal_4mmm" ||
                          draft.properties.elastic_symmetry === "orthorhombic") ? (
                          <div className="fm-material-library__field" data-invalid={feedback?.field === "c66_pa" || undefined}>
                            <label htmlFor={fieldId("c66_pa")}>C66 (Pa)</label>
                            <Input id={fieldId("c66_pa")} inputMode="decimal" value={draft.properties.c66_pa}
                              aria-invalid={feedback?.field === "c66_pa" || undefined}
                              onChange={(event) => updateDraft({ properties: { ...draft.properties, c66_pa: event.target.value } })} />
                          </div>
                        ) : null}
                        {draft.properties.elastic_symmetry === "orthorhombic" ? <>
                          <div className="fm-material-library__field" data-invalid={feedback?.field === "c22_pa" || undefined}>
                            <label htmlFor={fieldId("c22_pa")}>C22 (Pa)</label>
                            <Input id={fieldId("c22_pa")} inputMode="decimal" value={draft.properties.c22_pa}
                              aria-invalid={feedback?.field === "c22_pa" || undefined}
                              onChange={(event) => updateDraft({ properties: { ...draft.properties, c22_pa: event.target.value } })} />
                          </div>
                          <div className="fm-material-library__field" data-invalid={feedback?.field === "c23_pa" || undefined}>
                            <label htmlFor={fieldId("c23_pa")}>C23 (Pa)</label>
                            <Input id={fieldId("c23_pa")} inputMode="decimal" value={draft.properties.c23_pa}
                              aria-invalid={feedback?.field === "c23_pa" || undefined}
                              onChange={(event) => updateDraft({ properties: { ...draft.properties, c23_pa: event.target.value } })} />
                          </div>
                          <div className="fm-material-library__field" data-invalid={feedback?.field === "c55_pa" || undefined}>
                            <label htmlFor={fieldId("c55_pa")}>C55 (Pa)</label>
                            <Input id={fieldId("c55_pa")} inputMode="decimal" value={draft.properties.c55_pa}
                              aria-invalid={feedback?.field === "c55_pa" || undefined}
                              onChange={(event) => updateDraft({ properties: { ...draft.properties, c55_pa: event.target.value } })} />
                          </div>
                        </> : null}
                      </>}
                    </div>
                    {draft.properties.elastic_symmetry === "anisotropic" ? (
                      <Voigt21MatrixEditor
                        mode="stiffness"
                        value={draft.properties.voigt_21_pa}
                        onChange={(next) =>
                          updateDraft({
                            properties: { ...draft.properties, voigt_21_pa: next },
                          })
                        }
                      />
                    ) : null}
                    <CrystalOrientationEditor
                      value={draft.properties.crystal_rotation_so3}
                      onChange={(next) =>
                        updateDraft({
                          properties: { ...draft.properties, crystal_rotation_so3: next },
                        })
                      }
                    />
                    <MechanicalDampingEditor
                      stiffness6x6={liveDraftStiffness6x6(draft)}
                      value={draft.properties.mechanical_damping}
                      onChange={(next) =>
                        updateDraft({
                          properties: {
                            ...draft.properties,
                            mechanical_damping: next,
                            mechanical_damping_eta_m_per_s:
                              next.kind === "mass_proportional" && next.eta_m_per_s > 0
                                ? String(next.eta_m_per_s)
                                : "",
                          },
                        })
                      }
                    />
                    {draftBornError ? (
                      <p className="fm-material-library__callout" data-born-status="invalid" role="status">
                        {draftBornError}
                      </p>
                    ) : null}
                  </fieldset>
                ) : null}
                {draft.materialClass === "magnetoelastic" ? (
                  <fieldset className="fm-material-library__card fm-material-library__fieldset" aria-label="Magnetoelastic coupling parameters">
                    <div className="fm-material-library__card-head">
                      <h4>Magnetoelastic coupling parameters</h4>
                      <span className="fm-material-library__note">SI units (J/m³)</span>
                    </div>
                    <div className="fm-material-library__grid">
                      <div className="fm-material-library__field">
                        <label htmlFor={fieldId("magnetoelastic_kind")}>Coupling law</label>
                        <select
                          id={fieldId("magnetoelastic_kind")}
                          className="fm-material-library__select"
                          value={draft.properties.magnetoelastic_kind}
                          onChange={(event) =>
                            updateDraft({
                              properties: {
                                ...draft.properties,
                                magnetoelastic_kind: event.target.value as MaterialMagnetoelasticKind,
                              },
                            })
                          }
                        >
                          <option value="isotropic">Isotropic</option>
                          <option value="cubic">Cubic</option>
                          <option value="hexagonal">Hexagonal</option>
                        </select>
                      </div>
                      <div className="fm-material-library__field">
                        <label htmlFor={fieldId("anisotropy_reference")}>Anisotropy reference</label>
                        <select
                          id={fieldId("anisotropy_reference")}
                          className="fm-material-library__select"
                          value={draft.properties.anisotropy_reference}
                          onChange={(event) =>
                            updateDraft({
                              properties: {
                                ...draft.properties,
                                anisotropy_reference: event.target.value as MaterialAnisotropyReference,
                              },
                            })
                          }
                        >
                          <option value="stress_free">Stress-free</option>
                          <option value="clamped">Clamped</option>
                        </select>
                      </div>
                      {draft.properties.magnetoelastic_kind === "isotropic" ? (
                        <div className="fm-material-library__field" data-invalid={feedback?.field === "lambda_s" || undefined}>
                          <label htmlFor={fieldId("lambda_s")}>Saturation magnetostriction λ_s (1)</label>
                          <Input id={fieldId("lambda_s")} inputMode="decimal" value={draft.properties.lambda_s}
                            onChange={(event) => updateDraft({ properties: { ...draft.properties, lambda_s: event.target.value } })} />
                        </div>
                      ) : draft.properties.magnetoelastic_kind === "cubic" ? <>
                        <div className="fm-material-library__field" data-invalid={feedback?.field === "b1_j_m3" || undefined}>
                          <label htmlFor={fieldId("b1_j_m3")}>B1 (J/m³)</label>
                          <Input id={fieldId("b1_j_m3")} inputMode="decimal" value={draft.properties.b1_j_m3}
                            onChange={(event) => updateDraft({ properties: { ...draft.properties, b1_j_m3: event.target.value } })} />
                        </div>
                        <div className="fm-material-library__field" data-invalid={feedback?.field === "b2_j_m3" || undefined}>
                          <label htmlFor={fieldId("b2_j_m3")}>B2 (J/m³)</label>
                          <Input id={fieldId("b2_j_m3")} inputMode="decimal" value={draft.properties.b2_j_m3}
                            onChange={(event) => updateDraft({ properties: { ...draft.properties, b2_j_m3: event.target.value } })} />
                        </div>
                        <div className="fm-material-library__field" data-invalid={feedback?.field === "lambda_100" || undefined}>
                          <label htmlFor={fieldId("lambda_100")}>λ_100 (1, alt. to B1)</label>
                          <Input id={fieldId("lambda_100")} inputMode="decimal" value={draft.properties.lambda_100}
                            onChange={(event) => updateDraft({ properties: { ...draft.properties, lambda_100: event.target.value } })} />
                        </div>
                        <div className="fm-material-library__field" data-invalid={feedback?.field === "lambda_111" || undefined}>
                          <label htmlFor={fieldId("lambda_111")}>λ_111 (1, alt. to B2)</label>
                          <Input id={fieldId("lambda_111")} inputMode="decimal" value={draft.properties.lambda_111}
                            onChange={(event) => updateDraft({ properties: { ...draft.properties, lambda_111: event.target.value } })} />
                        </div>
                      </> : <>
                        <div className="fm-material-library__field" data-invalid={feedback?.field === "b1_j_m3" || undefined}>
                          <label htmlFor={fieldId("b1_j_m3")}>B1 (J/m³)</label>
                          <Input id={fieldId("b1_j_m3")} inputMode="decimal" value={draft.properties.b1_j_m3}
                            onChange={(event) => updateDraft({ properties: { ...draft.properties, b1_j_m3: event.target.value } })} />
                        </div>
                        <div className="fm-material-library__field" data-invalid={feedback?.field === "b2_j_m3" || undefined}>
                          <label htmlFor={fieldId("b2_j_m3")}>B2 (J/m³)</label>
                          <Input id={fieldId("b2_j_m3")} inputMode="decimal" value={draft.properties.b2_j_m3}
                            onChange={(event) => updateDraft({ properties: { ...draft.properties, b2_j_m3: event.target.value } })} />
                        </div>
                        <div className="fm-material-library__field" data-invalid={feedback?.field === "b3_j_m3" || undefined}>
                          <label htmlFor={fieldId("b3_j_m3")}>B3 (J/m³)</label>
                          <Input id={fieldId("b3_j_m3")} inputMode="decimal" value={draft.properties.b3_j_m3}
                            onChange={(event) => updateDraft({ properties: { ...draft.properties, b3_j_m3: event.target.value } })} />
                        </div>
                        <div className="fm-material-library__field" data-invalid={feedback?.field === "b4_j_m3" || undefined}>
                          <label htmlFor={fieldId("b4_j_m3")}>B4 (J/m³)</label>
                          <Input id={fieldId("b4_j_m3")} inputMode="decimal" value={draft.properties.b4_j_m3}
                            onChange={(event) => updateDraft({ properties: { ...draft.properties, b4_j_m3: event.target.value } })} />
                        </div>
                      </>}
                    </div>
                    <label className="fm-material-library__check">
                      <Checkbox checked={draft.properties.include_lattice_rotation}
                        onChange={(event) => updateDraft({ properties: { ...draft.properties, include_lattice_rotation: event.target.checked } })} />
                      Include lattice rotation (ω_rot)
                    </label>
                  </fieldset>
                ) : null}
                <fieldset className="fm-material-library__references"><legend>Literature references</legend>
                  {draft.references.map((reference, index) => <fieldset className="fm-material-library__reference" key={reference.key}><legend>Reference {index + 1}</legend>
                    <div className="fm-material-library__grid">{(["label", "url", "citation"] as const).map((key) => <div className="fm-material-library__field fm-material-library__wide" key={key}>
                      <label htmlFor={fieldId(`reference-${reference.key}-${key}`)}>{key === "url" ? "URL" : key === "label" ? "Label" : "Citation"} — reference {index + 1}</label>
                      <Input id={fieldId(`reference-${reference.key}-${key}`)} value={reference[key]} aria-invalid={feedback?.field === `reference-${reference.key}-${key}` || undefined} aria-describedby={feedback?.field === `reference-${reference.key}-${key}` ? fieldId("feedback") : undefined} onChange={(event) => updateDraft({ references: draft.references.map((row) => row.key === reference.key ? { ...row, [key]: event.target.value } : row) })} />
                    </div>)}</div>
                    <Button size="sm" variant="ghost" type="button" onClick={() => updateDraft({ references: draft.references.filter((row) => row.key !== reference.key) })} aria-label={`Remove reference ${index + 1}`}><Trash2 data-icon="inline-start" aria-hidden="true" />Remove reference</Button>
                  </fieldset>)}
                  <Button size="sm" type="button" onClick={() => updateDraft({ references: [...draft.references, referenceDraft()] })}><Plus data-icon="inline-start" aria-hidden="true" />Add reference</Button>
                </fieldset>
                {(draft.conflicted || catalogChanged) ? <div className="fm-material-library__notice"><p>The catalog entry changed. Your draft is preserved. Reload before editing the current revision.</p><Button type="button" size="sm" onClick={reloadEntry}>Reload catalog entry</Button></div> : null}
              </form> : selectedVersion ? <>
                <div className="fm-material-library__detail-header">
                  <div className="fm-material-library__section-heading">
                    <h3 id={fieldId("detail-heading")} tabIndex={-1}>{selectedVersion.display_name}</h3>
                    <span className="fm-material-library__item-badges">
                      <MaterialClassBadge materialClass={selectedVersionClass} />
                      <Badge variant={selectedVersion.archived ? "default" : "accent"}>{selectedVersion.archived ? "Archived" : "Published"}</Badge>
                    </span>
                  </div>
                  <div className="fm-material-library__meta-row">
                    <span className="fm-material-library__note">Python key <code className="fm-material-library__code">{`fm.materials.${publishedMaterialKey(selectedVersion)}`}</code></span>
                    {selectedVersion.display_name !== selectedVersion.source.name ? <span className="fm-material-library__note">Published as <strong>{selectedVersion.source.name}</strong></span> : null}
                    {publishedSource?.version?.source_project ? <span className="fm-material-library__note">Copied from project <strong>{publishedSource.version.source_project}</strong></span> : null}
                    {publishedSource?.version?.copied_from_family ? <span className="fm-material-library__note">Copied from family <code className="fm-material-library__code">{publishedSource.version.copied_from_family}</code></span> : null}
                  </div>
                </div>
                <MaterialProperties materialClass={selectedVersionClass} properties={selectedVersion.source.properties} />
                {selectedVersionUseBlock ? <p className="fm-material-library__callout">{selectedVersionUseBlock}</p> : null}
                <MaterialReferences references={selectedVersion.source.references ?? []} />
                {!selectedVersion.original ? <p className="fm-material-library__note">No original is available for this family.</p> : null}
              </> : selected ? <>
                <div className="fm-material-library__detail-header">
                  <div className="fm-material-library__section-heading">
                    <h3 id={fieldId("detail-heading")} tabIndex={-1}>{selected.name}</h3>
                    <span className="fm-material-library__item-badges">
                      <MaterialClassBadge materialClass={selectedClass} />
                      <Badge variant="secondary">{KIND_LABELS[selected.kind]}</Badge>
                    </span>
                  </div>
                  <p className="fm-material-library__note">Revision {selected.revision}{selected.kind === "builtin" ? " · Read-only original" : " · Shared database entry"}</p>
                  {selected.summary ? <p className="fm-material-library__summary">{selected.summary}</p> : null}
                </div>
                <MaterialProperties materialClass={selectedClass} properties={selected.properties} />
                {selectedClass !== "elastic_solid" && (selected.properties.Ms == null || selected.properties.Aex == null) ? (
                  <p className="fm-material-library__callout">Incomplete parameters: {[selected.properties.Ms == null ? "Ms" : null, selected.properties.Aex == null ? "Aex" : null].filter(Boolean).join(", ")}. Model readiness is checked before Compute.</p>
                ) : selectedClass === "elastic_solid" && publishBlock ? (
                  <p className="fm-material-library__callout">{publishBlock.message}</p>
                ) : null}
                {selectedUseBlock ? <p className="fm-material-library__callout">{selectedUseBlock}</p> : null}
                <MaterialReferences references={selected.references ?? []} />
                {selected.kind === "builtin" ? <p className="fm-material-library__note">Seed parameters are starting values. Check them for your sample and experimental conditions.</p> : null}
              </> : <EmptyState size="compact" icon={<BookOpen aria-hidden="true" />} heading="Choose a material" description="Browse reference parameters or create your own database entry." />}
              {source ? <section className="fm-material-library__source" aria-label="Material source">
                <div className="fm-material-library__card-head">
                  <h4>{selectedVersion && !versionEditor ? `Compared with original · ${source.name}` : `Source: ${source.name}`}</h4>
                  <span className="fm-material-library__note">{KIND_LABELS[source.kind]} · revision {source.catalog_revision}</span>
                </div>
                {!shownProperties ? <p className="fm-material-library__note">Enter valid SI values to compare this draft with its source.</p> : differences.length ? <ul className="fm-material-library__differences">{differences.map((change) => <li key={change.key}>{formatMaterialSourceChange(change)}</li>)}</ul> : <p className="fm-material-library__note">No parameter or reference changes from this source.</p>}
                <details><summary>Saved source parameters and references</summary><MaterialProperties materialClass={resolveMaterialClass(source)} properties={source.properties} /><MaterialReferences references={source.references ?? []} /></details>
              </section> : null}
              {feedback ? <p id={fieldId("feedback")} className="fm-material-library__feedback" data-kind={feedback.kind} role={feedback.kind === "error" ? "alert" : "status"} aria-live={feedback.kind === "error" ? "assertive" : "polite"}>{feedback.message}</p> : null}
              {!draft && feedback?.conflict ? <Button type="button" size="sm" onClick={reloadEntry}>Reload catalog entry</Button> : null}
            </div>
            {(versionEditor || draft || selectedVersion || selected) ? (
              <div className="fm-material-library__footer">
                {versionEditor ? (
                  <div className="fm-material-library__actions">
                    <Button type="button" variant="ghost" onClick={() => requestNavigation({ kind: "cancel" })}>Cancel</Button>
                    <Button type="submit" form={fieldId("version-form")} variant="primary" disabled={savingVersion}>
                      {savingVersion ? "Saving…" : versionEditor.kind === "publish" ? "Publish version" : "Save version details"}
                    </Button>
                  </div>
                ) : draft ? (
                  <div className="fm-material-library__actions">
                    <Button type="button" variant="ghost" onClick={() => requestNavigation({ kind: "cancel" })}>
                      Cancel editing
                    </Button>
                    <Button type="button" disabled={saving || draft.conflicted} onClick={() => void saveDraft(true)}>
                      Save and continue to publish
                    </Button>
                    <Button type="submit" form={fieldId("editor-form")} variant="primary" disabled={saving || draft.conflicted}>
                      <Save data-icon="inline-start" aria-hidden="true" />
                      {saving ? "Saving…" : "Save to database"}
                    </Button>
                  </div>
                ) : selectedVersion ? (
                  <div className="fm-material-library__actions">
                    <Button type="button" disabled={library.status !== "ready"} onClick={() => beginManage(selectedVersion)}>Manage version</Button>
                    {!selectedVersion.archived ? <>
                      <Button type="button" onClick={() => newVariant(selectedVersion)}>Create variant</Button>
                      <Button type="button" variant="primary"
                        disabled={pending.has(`use:${selectedVersion.source.catalog_id}`) || (!onUseMaterial && !sessionScopeKey) || selectedVersionUseBlock !== null}
                        disabledReason={selectedVersionUseBlock ?? (!onUseMaterial && !sessionScopeKey ? "Open a model first." : undefined)}
                        onClick={() => void importIntoModel(selectedVersion)}>
                        {pending.has(`use:${selectedVersion.source.catalog_id}`) ? "Using material…" : "Use in model"}
                      </Button>
                    </> : null}
                  </div>
                ) : selected ? (
                  <>
                    {selected.kind !== "builtin" ? (
                      <div className="fm-material-library__delete">
                        <Button type="button" variant="danger" size="sm" disabled={pending.has(`delete:${selected.id}`)} onClick={() => confirmDelete(selected)}>
                          <Trash2 data-icon="inline-start" aria-hidden="true" />Delete entry
                        </Button>
                        <span>Existing model copies are kept.</span>
                      </div>
                    ) : <span />}
                    <div className="fm-material-library__actions">
                      {selected.kind !== "builtin" ? (
                        <Button type="button" disabled={library.status !== "ready"}
                          disabledReason="Wait for the current catalog revision." onClick={() => edit(selected)}>
                          Edit entry
                        </Button>
                      ) : null}
                      {selected.kind !== "builtin" ? (
                        <Button type="button" disabled={library.status !== "ready" || publishBlock !== null}
                          disabledReason={publishBlock?.message ?? "Wait for the current catalog revision."} onClick={() => beginPublish(selected)}>
                          Publish version
                        </Button>
                      ) : null}
                      <Button type="button" onClick={() => newVariant(selected)}>Create variant</Button>
                      <Button type="button" variant="primary"
                        disabled={pending.has(`use:${selected.id}`) || (!onUseMaterial && !sessionScopeKey) || selectedUseBlock !== null}
                        disabledReason={selectedUseBlock ?? (!onUseMaterial && !sessionScopeKey ? "Open a model first." : undefined)}
                        onClick={() => void importIntoModel(selected)}>
                        {pending.has(`use:${selected.id}`) ? "Using material…" : "Use in model"}
                      </Button>
                    </div>
                  </>
                ) : null}
              </div>
            ) : null}
          </section>
        </div>
      </DialogContent>
    </Dialog>
    <Dialog open={Boolean(confirmation)} onOpenChange={(next) => { if (!next) dismissConfirmation(); }}>
      <DialogContent role="alertdialog" aria-describedby={fieldId("confirmation-description")} className="fm-material-library__confirmation">
        <DialogHeader><DialogTitle>{confirmation?.title}</DialogTitle><DialogDescription id={fieldId("confirmation-description")}>{confirmation?.message}</DialogDescription></DialogHeader>
        <DialogFooter><Button type="button" autoFocus onClick={dismissConfirmation}>{confirmation?.kind === "delete" ? "Keep material" : "Keep editing"}</Button><Button type="button" variant="danger" onClick={applyConfirmation}>{confirmation?.kind === "delete" ? "Delete from database" : "Discard changes"}</Button></DialogFooter>
      </DialogContent>
    </Dialog>
  </>;
}

function MaterialClassBadge({ materialClass }: { materialClass: MaterialClass }) {
  const variant =
    materialClass === "magnetoelastic"
      ? "accent"
      : materialClass === "elastic_solid"
        ? "default"
        : "secondary";
  return (
    <Badge
      className="fm-material-library__class-badge"
      data-material-class={materialClass}
      variant={variant}
    >
      {MATERIAL_CLASS_LABELS[materialClass]}
    </Badge>
  );
}

function formatGpa(pa: number | null | undefined): string | null {
  if (typeof pa !== "number" || !Number.isFinite(pa)) return null;
  return `${Number((pa / 1e9).toPrecision(4))}`;
}

function formatMjPerM3(jm3: number | null | undefined): string | null {
  if (typeof jm3 !== "number" || !Number.isFinite(jm3)) return null;
  return `${Number((jm3 / 1e6).toPrecision(4))}`;
}

function MaterialProperties({
  materialClass = "ferromagnet",
  properties,
}: {
  materialClass?: MaterialClass;
  properties: Readonly<MaterialPropertiesResource>;
}) {
  const showMagnetic = materialClass !== "elastic_solid";
  const showMechanical = materialClass !== "ferromagnet" || hasElasticProperties(properties);
  // Strictly gated on magnetoelastic class (or explicit magnetoelastic constants) so
  // pure ferromagnet views never display J/m³ magnetoelastic units.
  const showMagnetoelastic = materialClass === "magnetoelastic" || hasMagnetoelasticProperties(properties);
  const symmetry = normalizeElasticSymmetry(properties.elastic_symmetry);
  const melKind = properties.magnetoelastic_kind;
  const resolvedDamping = resolveMaterialMechanicalDamping(properties);
  const crystalRotation: Matrix3x3 | null =
    Array.isArray(properties.crystal_rotation_so3) &&
    properties.crystal_rotation_so3.length === 3 &&
    properties.crystal_rotation_so3.every((row) => Array.isArray(row) && row.length === 3)
      ? [
          [
            properties.crystal_rotation_so3[0]![0]!,
            properties.crystal_rotation_so3[0]![1]!,
            properties.crystal_rotation_so3[0]![2]!,
          ],
          [
            properties.crystal_rotation_so3[1]![0]!,
            properties.crystal_rotation_so3[1]![1]!,
            properties.crystal_rotation_so3[1]![2]!,
          ],
          [
            properties.crystal_rotation_so3[2]![0]!,
            properties.crystal_rotation_so3[2]![1]!,
            properties.crystal_rotation_so3[2]![2]!,
          ],
        ]
      : null;

  return (
    <>
      {showMagnetic ? (
        <section className="fm-material-library__card" aria-label="Material parameters">
          <div className="fm-material-library__card-head">
            <h4>Micromagnetic parameters</h4>
            <span className="fm-material-library__note">SI units</span>
          </div>
          <dl className="fm-material-library__properties">{MATERIAL_PROPERTY_FIELDS.map(({ key, label, unit }) => <div key={key}><dt>{label} <span>({unit})</span></dt><dd>{properties[key] == null ? <span className="fm-material-library__missing">Not set</span> : String(properties[key])}</dd></div>)}</dl>
        </section>
      ) : null}
      {showMechanical ? (
        <section className="fm-material-library__card" aria-label="Mechanical and elasticity parameters">
          <div className="fm-material-library__card-head">
            <h4>Mechanical &amp; elasticity</h4>
            <span className="fm-material-library__note">SI / GPa</span>
          </div>
          <dl className="fm-material-library__properties">
            <div>
              <dt>Density ρ <span>(kg/m³)</span></dt>
              <dd>{properties.density_kg_m3 == null ? <span className="fm-material-library__missing">Not set</span> : String(properties.density_kg_m3)}</dd>
            </div>
            <div>
              <dt>Symmetry</dt>
              <dd>{symmetry ? (ELASTIC_SYMMETRY_LABELS[symmetry] ?? symmetry) : <span className="fm-material-library__missing">Not set</span>}</dd>
            </div>
            {symmetry === "isotropic" ? <>
              <div>
                <dt>E <span>(GPa)</span></dt>
                <dd>{formatGpa(properties.youngs_modulus_pa) ?? <span className="fm-material-library__missing">Not set</span>}</dd>
              </div>
              <div>
                <dt>ν <span>(1)</span></dt>
                <dd>{properties.poissons_ratio == null ? <span className="fm-material-library__missing">Not set</span> : String(properties.poissons_ratio)}</dd>
              </div>
            </> : symmetry === "anisotropic" ? null : <>
              <div>
                <dt>C₁₁ <span>(GPa)</span></dt>
                <dd>{formatGpa(properties.c11_pa) ?? <span className="fm-material-library__missing">Not set</span>}</dd>
              </div>
              <div>
                <dt>C₁₂ <span>(GPa)</span></dt>
                <dd>{formatGpa(properties.c12_pa) ?? <span className="fm-material-library__missing">Not set</span>}</dd>
              </div>
              <div>
                <dt>C₄₄ <span>(GPa)</span></dt>
                <dd>{formatGpa(properties.c44_pa) ?? <span className="fm-material-library__missing">Not set</span>}</dd>
              </div>
              {(symmetry === "hexagonal" || symmetry === "trigonal_3m" || symmetry === "tetragonal_4mmm" || symmetry === "orthorhombic") ? <>
                <div>
                  <dt>C₁₃ <span>(GPa)</span></dt>
                  <dd>{formatGpa(properties.c13_pa) ?? <span className="fm-material-library__missing">Not set</span>}</dd>
                </div>
                <div>
                  <dt>C₃₃ <span>(GPa)</span></dt>
                  <dd>{formatGpa(properties.c33_pa) ?? <span className="fm-material-library__missing">Not set</span>}</dd>
                </div>
              </> : null}
              {symmetry === "trigonal_3m" ? (
                <div>
                  <dt>C₁₄ <span>(GPa)</span></dt>
                  <dd>{formatGpa(properties.c14_pa) ?? <span className="fm-material-library__missing">Not set</span>}</dd>
                </div>
              ) : null}
              {(symmetry === "tetragonal_4mmm" || symmetry === "orthorhombic") ? (
                <div>
                  <dt>C₆₆ <span>(GPa)</span></dt>
                  <dd>{formatGpa(properties.c66_pa) ?? <span className="fm-material-library__missing">Not set</span>}</dd>
                </div>
              ) : null}
              {symmetry === "orthorhombic" ? <>
                <div>
                  <dt>C₂₂ <span>(GPa)</span></dt>
                  <dd>{formatGpa(properties.c22_pa) ?? <span className="fm-material-library__missing">Not set</span>}</dd>
                </div>
                <div>
                  <dt>C₂₃ <span>(GPa)</span></dt>
                  <dd>{formatGpa(properties.c23_pa) ?? <span className="fm-material-library__missing">Not set</span>}</dd>
                </div>
                <div>
                  <dt>C₅₅ <span>(GPa)</span></dt>
                  <dd>{formatGpa(properties.c55_pa) ?? <span className="fm-material-library__missing">Not set</span>}</dd>
                </div>
              </> : null}
            </>}
            {resolvedDamping.kind !== "none" || properties.mechanical_damping != null || properties.mechanical_damping_eta_m_per_s != null ? (
              <div>
                <dt>Mechanical damping</dt>
                <dd>{formatMechanicalDampingSummary(properties)}</dd>
              </div>
            ) : null}
          </dl>
          {symmetry === "anisotropic" && Array.isArray(properties.voigt_21_pa) ? (
            <Voigt21MatrixEditor
              mode="stiffness"
              readOnly
              value={properties.voigt_21_pa}
              onChange={() => {}}
            />
          ) : null}
          {crystalRotation ? (
            <CrystalOrientationEditor
              readOnly
              value={crystalRotation}
              onChange={() => {}}
            />
          ) : null}
          {resolvedDamping.kind === "kelvin_voigt" && Array.isArray(resolvedDamping.viscosity_voigt_pa_s) ? (
            <Voigt21MatrixEditor
              mode="viscosity"
              readOnly
              value={resolvedDamping.viscosity_voigt_pa_s}
              onChange={() => {}}
            />
          ) : null}
          {resolvedDamping.kind === "combined" ? (
            <Voigt21MatrixEditor
              mode="viscosity"
              readOnly
              value={resolvedDamping.viscosity_voigt_pa_s}
              onChange={() => {}}
            />
          ) : null}
        </section>
      ) : null}
      {showMagnetoelastic ? (
        <section className="fm-material-library__card" aria-label="Magnetoelastic coupling parameters">
          <div className="fm-material-library__card-head">
            <h4>Magnetoelastic coupling</h4>
            <span className="fm-material-library__note">MJ/m³</span>
          </div>
          <dl className="fm-material-library__properties">
            <div>
              <dt>Coupling law</dt>
              <dd>{melKind ? (MAGNETOELASTIC_KIND_LABELS[melKind] ?? melKind) : <span className="fm-material-library__missing">Not set</span>}</dd>
            </div>
            {melKind === "isotropic" ? (
              <div>
                <dt>λ_s <span>(1)</span></dt>
                <dd>{properties.lambda_s == null ? <span className="fm-material-library__missing">Not set</span> : String(properties.lambda_s)}</dd>
              </div>
            ) : melKind === "cubic" ? <>
              {properties.b1_j_m3 != null || properties.lambda_100 == null ? (
                <div>
                  <dt>B₁ <span>(MJ/m³)</span></dt>
                  <dd>{formatMjPerM3(properties.b1_j_m3) ?? <span className="fm-material-library__missing">Not set</span>}</dd>
                </div>
              ) : (
                <div>
                  <dt>λ₁₀₀ <span>(1)</span></dt>
                  <dd>{String(properties.lambda_100)}</dd>
                </div>
              )}
              {properties.b2_j_m3 != null || properties.lambda_111 == null ? (
                <div>
                  <dt>B₂ <span>(MJ/m³)</span></dt>
                  <dd>{formatMjPerM3(properties.b2_j_m3) ?? <span className="fm-material-library__missing">Not set</span>}</dd>
                </div>
              ) : (
                <div>
                  <dt>λ₁₁₁ <span>(1)</span></dt>
                  <dd>{String(properties.lambda_111)}</dd>
                </div>
              )}
            </> : melKind === "hexagonal" ? <>
              <div>
                <dt>B₁ <span>(MJ/m³)</span></dt>
                <dd>{formatMjPerM3(properties.b1_j_m3) ?? <span className="fm-material-library__missing">Not set</span>}</dd>
              </div>
              <div>
                <dt>B₂ <span>(MJ/m³)</span></dt>
                <dd>{formatMjPerM3(properties.b2_j_m3) ?? <span className="fm-material-library__missing">Not set</span>}</dd>
              </div>
              <div>
                <dt>B₃ <span>(MJ/m³)</span></dt>
                <dd>{formatMjPerM3(properties.b3_j_m3) ?? <span className="fm-material-library__missing">Not set</span>}</dd>
              </div>
              <div>
                <dt>B₄ <span>(MJ/m³)</span></dt>
                <dd>{formatMjPerM3(properties.b4_j_m3) ?? <span className="fm-material-library__missing">Not set</span>}</dd>
              </div>
            </> : null}
            <div>
              <dt>Anisotropy reference</dt>
              <dd>{properties.anisotropy_reference ? ANISOTROPY_REFERENCE_LABELS[properties.anisotropy_reference] : "Stress-free"}</dd>
            </div>
            <div>
              <dt>Lattice rotation</dt>
              <dd>{properties.include_lattice_rotation === false ? "Disabled" : "Enabled"}</dd>
            </div>
          </dl>
        </section>
      ) : null}
    </>
  );
}
function MaterialReferences({ references }: { references: readonly MaterialReferenceResource[] }) {
  const occurrences = new Map<string, number>();
  return (
    <section className="fm-material-library__literature" aria-label="Literature references">
      <h4>Literature references</h4>
      {references.length ? <ol>{references.map((reference) => {
        const identity = JSON.stringify([reference.label, reference.url, reference.citation]);
        const occurrence = (occurrences.get(identity) ?? 0) + 1;
        occurrences.set(identity, occurrence);
        const link = reference.url ? safeReferenceUrl(reference.url) : null;
        return (
          <li key={`${identity}:${occurrence}`}>
            {reference.label ? <strong>{reference.label}</strong> : null}
            {link ? <a href={link} target="_blank" rel="noopener noreferrer">{reference.url}</a>
              : reference.url ? <span>{reference.url}</span> : null}
            {reference.citation ? <p>{reference.citation}</p> : null}
          </li>
        );
      })}</ol> : <p className="fm-material-library__note">No literature reference supplied.</p>}
    </section>
  );
}
