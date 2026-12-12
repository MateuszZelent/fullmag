# FullMagValid v4 — UI Stage Recorder, GuardianSuite & Portal UX Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Zbudować kompletny podsystem automatycznych testów UI Fullmaga — obejmujący deterministyczne seedowanie sesji OpenAPI v2 i korelację `FullmagV2UiTargetObserverAdapter` na Playwright `1.65.2`, zunifikowany rejestrator etapów `Ctrl + Click` (`Stage Recorder` Mode A + Mode B) z kompilatorem `ui_stages[] → scenario.spec.ts`, pięciosilnikowy strażnik czytelności i responsywności `@testlab/playwright` `GuardianSuite` (`visual_hygiene`), narzędzie `@testlab/cli` v4 oraz pełną naprawę defektów danych, ergonomii i WCAG 2.2 AA w portalu FullMagValid.

**Architecture:** Plan łączy natywne zasoby OpenAPI v2 Control Room (`/v2/sessions`, `/v2/sessions/current/status`, `/model/script/apply`, `/persistence/imports|exports`, `/simulation/commands`) z wykonawcą `PlaywrightUiExecutor` i jednym wspólnym jądrem nagrywania (`FullmagRecorderAgent` + `<StageRecorderRail>`) działającym zarówno przez wychodzący tunel WSS z `runner-ui` za NAT (Mode B wbudowany w portal), jak i przez lokalny multiplekser HTTP/WS tego samego originu zgodny z `CSP: frame-ancestors 'self'` (Mode A 60 FPS). Każdy etap `ui_stages[]` opiera się na deterministycznych barierach rewizji API v2 (zero `waitForTimeout`) i przechodzi walidację `GuardianSuite(target: Page | Frame)` zwracającą ortogonalny werdykt `visual_hygiene: "clean" | "warning" | "failed"`.

**Tech Stack:** TypeScript 5.8, Node.js `>= 22.13.0` (`node --test`, `node:sqlite` `DatabaseSync`), Playwright `1.65.2`, `@axe-core/playwright`, CDP (`Page.startScreencast`, `Input.dispatchMouseEvent`, `Input.dispatchKeyEvent`), React 19, CodeMirror 6 (`@codemirror/lang-javascript`, `@codemirror/lang-python`), Vitest 5 (w `apps/control-room`).

**Spec:** `docs/superpowers/specs/2026-12-12-fullmagvalid-v4-production-and-stage-recorder-design.md` (§2.4–2.6, §3.1–3.5, §4.1–4.3, §6.5.4, §6.6; audyt bazowy: `docs/audits/2026-12-12-fullmagvalid-ui-ux-and-authoring-audit.md`; plany sąsiednie: `docs/superpowers/plans/2026-12-12-fullmagvalid-hub-infra-and-ops-plan.md` oraz `docs/superpowers/plans/2026-12-12-fullmagvalid-physics-and-4lane-validators-plan.md`).

## Global Constraints

- **Wersja Playwrighta:** dokładnie `1.65.2` (`@playwright/test@1.65.2`, `playwright@1.65.2`, obraz `mcr.microsoft.com/playwright:v1.65.2-noble`) z `init: true` oraz `shm_size: "2gb"` w usługach `runner-ui` (`testlab/deploy/compose.yaml` i `testlab/deploy/remote-runner/compose.yaml`).
- **Zakaz sztucznych opóźnień i cichych fallbacków:** zero wywołań `page.waitForTimeout(...)` w kompilatorze i pomocnikach `@testlab/playwright`; zero cichego fallbacku z profilu `nvidia_egl` do `swiftshader` (wymagany ciąg `NVIDIA` w `UNMASKED_RENDERER_WEBGL`).
- **Niezmienniki Control Room (`.agents/instructions/frontend.md`, `AGENTS.md`):** zero prywatnych endpointów testowych w `crates/fullmag-api`; `window.__FULLMAG_TEST_HOOKS__` aktywne wyłącznie przy `window.__FULLMAG_CONFIG__?.enableTestHooks === true` lub `NODE_ENV === "development"`; pełne poszanowanie stabilności korzenia DOM `.fm-inspector` podczas zatwierdzania `staged` `Apply` (`Ctrl+Enter`) oraz polityki `Content-Security-Policy: frame-ancestors 'self'`.
- **Kontrakt ze sąsiednim planem Hub/Infra (`2026-12-12-fullmagvalid-hub-infra-and-ops-plan.md`):** niniejszy plan konsumuje tabelę `ui_recorder_sessions`, kolumny `ui_seed_json`, `ui_stages_json`, `ui_guardian_policy_json`, `webgl_profile`, `functional_verdict`, `visual_hygiene`, `guardian_summary_json` z migracji `012_fullmagvalid_v4_platform_and_stage_recorder`, paginowane `GET /api/runs?limit=50&cursor=...` oraz strumieniowy `PUT /api/workers/attempts/:id/artifacts-stream` — nie tworzy duplikatu migracji `012`.
- **Dyscyplina worktree, budowania i commitów (`AGENTS.md`):** implementacja odbywa się wyłącznie w zarejestrowanym worktree `worktrees/<task-id>`; testy `testlab/` uruchamiane przez `npm --prefix testlab ...` / `node --test`; przed każdym commitem obowiązkowe sprawdzenie `git diff --cached --name-only` w osobnym poleceniu.

## Review Focus

1. **Faza 0 („na brudno”) z już zbudowaną siatką FEM / ukończonym przebiegiem solvera + pierwszy `Ctrl + Click` na kontrolce Radix UI lub `<canvas>` WebGL:** zrzut samego `auto_seed.py` zgubiłby siatkę i wyniki, a syntetyczny `targetEl.click()` po asynchronicznym zrzucie nie otworzyłby `<Select>` Radixa (`onPointerDown` wymaga `button === 0 && !ctrlKey`) ani raycastingu Three.js — `captureStage0AutoSeed()` musi eksportować `.fms` (`restore_mode: "resume"`) przez `POST /v2/sessions/current/persistence/exports` i odtwarzać zaufany klik silnika przeglądarki z `modifiers: 0` bez wpadania w rekurencję `Stage 2` *(przypięte testem w **Task 8**)*.
2. **Zmiana lub zamknięcie sesji w trakcie testu UI (`empty_workspace` → `New Project` → `Open Project` → `Close Project`):** początkowe `GET /v2/sessions/current/status` zwraca `404` (`scope = null`), a kolejne operacje zmieniają `session_id` i `session_epoch` — `SessionScopeTracker` musi dynamicznie aktualizować nagłówek `x-fullmag-session-scope` i linię rodowodu sesji, zamiast zawodzić błędem `409 request_scope_changed` lub gubić `target_execution_id` *(przypięte testem w **Task 5**)*.
3. **Ponowna kompilacja `ui_stages[]` po dograniu etapu lub usunięciu etapu zawierającego ręczny blok `// @testlab-custom-start:<stage_id>`:** kompilator musi zachować istniejący kod TypeScript użytkownika co do znaku przy edycji innych etapów oraz rzucić błąd `CUSTOM_BLOCK_ORPHANED` przy próbie usunięcia etapu z niepustym blokiem bez jawnej flagi `allowDropCustomBlocks: true` *(przypięte testem w **Task 9**)*.
4. **Fałszywe alarmy `GuardianSuite` na spoczynkowych sondach `404` Control Room, celowych elipsach `[data-slot="overflow-text"]` oraz przesunięciu współrzędnych `<iframe>` w Mode A:** `GuardianSuite(target: Page | Frame)` musi honorować białą listę spoczynkowych `404` (`/simulation/preparation` $\le 2$, `/simulation/runs/current` $\le 1$, `/v2/sessions/current` w `empty_workspace`), odróżniać dostępny `OverflowText` (`title` + widoczność $\ge 55\%$) od niezamierzonego ucięcia oraz przesuwać wycinek `clip` samplera szkła o `(iframeRect.left, iframeRect.top)` *(przypięte testem w **Task 6**)*.
5. **Utrata plików pakietu przy `Nowa wersja`, kasowanie ręcznych tolerancji `.mx3` przy dopisaniu komentarza oraz utrata fokusu co znak w polu `ID` kryterium:** zapis nowej wersji bez `package_files` musi dziedziczyć `scenario.spec.ts` / `fixtures/*` z wersji bazowej, edycja tekstu `reference.mx3` musi oznaczać kryteria jako `stale` zamiast wywoływać `discardSourceCriteria()`, a wiersze tabeli kryteriów muszą mieć niezmienny `rowKey` *(przypięte testami w **Task 2** i **Task 3**)*.

---

## Mapa Struktury Plików (File Structure)

- **Kontrakty, walidacja schematu i werdykt UI (`testlab/contracts/`, `testlab/portal/verification/`):**
  - `testlab/contracts/src/ui-stages.ts` *(nowy)* — typy `UiSeedSpec`, `UiStageSpec`, `UiActionSpec`, `SemanticTargetLocator`, `StageBarrierSpec`, `UiGuardianPolicy`, `VisualHygieneStatus`, `GuardianFinding`, `GuardianReport`.
  - `testlab/contracts/src/types.ts`, `testlab/contracts/src/validation.ts`, `testlab/contracts/scenario-v1.schema.json` *(modyfikacja)* — addytywne wpięcie pól `ui_seed`, `ui_stages`, `ui_guardian_policy`, `webgl_profile`, `functional_verdict`, `visual_hygiene`.
  - `testlab/portal/verification/src/ui-verdict.ts` *(nowy)* + `src/index.ts` *(modyfikacja)* — `composeUiAttemptVerdict(...)`.
- **Haki testowe w Control Room (`apps/control-room/`):**
  - `apps/control-room/src/kernel/testing/installFullmagTestHooks.ts` *(nowy)* + wpięcie warunkowe w `src/kernel/KernelProvider.tsx` — tylko-do-odczytu/kamery/CodeMirror adapter `window.__FULLMAG_TEST_HOOKS__`.
- **Wykonawca `runner-ui`, seedowanie OpenAPI v2 i obserwator `FullmagV2UiTargetObserverAdapter` (`testlab/workers/ui/`, `testlab/deploy/`):**
  - `testlab/workers/ui/src/session-seeder.ts` *(nowy)* — `seedControlRoomSession`, `SessionScopeTracker`, `assertActiveWorktreeSessionSafe`.
  - `testlab/workers/ui/src/readiness.ts` *(nowy)* — `awaitFiveGateReadiness`, `buildWebGlChromiumArgs`, `attestWebGlRenderer`.
  - `testlab/workers/ui/src/fullmag-v2-observer.ts` *(nowy)* — `FullmagV2UiTargetObserverAdapter`.
  - `testlab/workers/ui/src/index.ts`, `testlab/deploy/Dockerfile.runner-ui`, `testlab/deploy/compose.yaml`, `testlab/deploy/remote-runner/compose.yaml` *(modyfikacja)* — aktualizacja do Playwright `1.65.2`, `init: true`, `shm_size: "2gb"`, `trace: "retain-on-failure"`.
- **Biblioteka `@testlab/playwright` — Strażnik `GuardianSuite`, bariery i kompilator (`testlab/workers/playwright/`):**
  - `testlab/workers/playwright/src/guardian/` *(nowe moduły: `GuardianSuite.ts`, `contrastGlass.ts`, `textCollision.ts`, `layoutOcclusion.ts`, `viewportHealth.ts`, `runtimeHygiene.ts`, `heatmapOverlay.ts`)*.
  - `testlab/workers/playwright/src/stages/` *(nowe moduły: `locators.ts`, `barriers.ts`, `actions.ts`, `compiler.ts`)*.
  - `testlab/workers/playwright/src/recorder/` *(nowe moduły: `protocol.ts`, `injectedAgent.ts`, `sessionHost.ts`)*.
- **Transport Mode B WSS Relay oraz `UI Stage Studio` + naprawa UI/UX/WCAG 2.2 AA w Portalu (`testlab/portal/`):**
  - `testlab/portal/api/src/ui-recorder-relay.ts` *(nowy)* + `testlab/portal/api/src/server.ts` *(modyfikacja)* — sesje Mode B i parowanie tuneli WSS `runner-ui` ↔ przeglądarka autora.
  - `testlab/portal/web/src/components/StageRecorderRail.tsx` *(nowy)*, `RemoteRecorderCanvas.tsx` *(nowy)*, `UiStageStudioTab.tsx` *(nowy)*, `NumericDraftInput.tsx` *(nowy)*.
  - `testlab/portal/orchestration/src/store.ts`, `testlab/portal/web/src/App.tsx`, `src/model/*`, `src/editor/cmLanguages.ts`, `src/components/*`, `src/styles/testlab.css`, `src/styles/index.css` *(modyfikacja; usunięcie martwego `CommandRibbon.tsx`)*.
- **CLI v4 + Mode A Loopback Multiplexer oraz kanoniczny pakiet Git (`testlab/authoring/cli/`, `testlab/catalog/`, `testlab/adapters/fullmag-scenarios/`):**
  - `testlab/authoring/cli/src/auth-client.ts` *(nowy)*, `src/mode-a-multiplexer.ts` *(nowy)*, `src/ui-record.ts` *(nowy)*, `src/cli.ts`, `src/validate.ts`, `src/publish.ts` *(modyfikacja)*.
  - `testlab/adapters/fullmag-scenarios/fullmag-control-room-smoke/*`, `testlab/adapters/fullmag-scenarios/control-room-workspace-e2e/*` *(nowy)* + `testlab/catalog/repo-suites.json` *(modyfikacja)*.

---

### Task 1: Kontrakty v4 dla `ui_seed`, `ui_stages[]`, `GuardianSuite` i ortogonalnego werdyktu `visual_hygiene`

**Files:**
- Create: `testlab/contracts/src/ui-stages.ts`
- Create: `testlab/portal/verification/src/ui-verdict.ts`
- Modify: `testlab/contracts/src/types.ts`
- Modify: `testlab/contracts/src/validation.ts`
- Modify: `testlab/contracts/scenario-v1.schema.json`
- Modify: `testlab/portal/verification/src/index.ts`
- Test: `testlab/contracts/test/ui-stages.test.ts`
- Test: `testlab/portal/verification/test/ui-verdict.test.ts`

**Interfaces:**
- Consumes: istniejący `ScenarioManifestV1`, `ScenarioDraftInput`, `ValidationIssue`, `ExecutionStatus`, `RunVerdict` z `testlab/contracts/src/types.ts` oraz `validateScenarioDraftInput` z `testlab/contracts/src/validation.ts`.
- Produces:
  - `WebGlProfile = "swiftshader" | "nvidia_egl"`
  - `VisualHygieneVerdict = "clean" | "warning" | "failed" | "not_applicable"` (oraz alias `VisualHygieneStatus = VisualHygieneVerdict` zgodny z `hub-infra-and-ops-plan.md` Task 1)
  - `FunctionalVerdict = "passed" | "failed" | "incomplete"`
  - `UiSeedSpec` (`empty_workspace` | `python_script` | `fms_archive` z `restore_mode?: "replace_project" | "resume"` i `workspace_state_path?: string`)
  - `SemanticTargetLocator` (strategie: `"action_id" | "command_id" | "scene_node" | "scoped_testid" | "aria_role" | "form_label" | "css_fallback"`)
  - `UiActionSpec`, `StageBarrierSpec` (6 wariantów z §3.4), `UiStageAssertionSpec`, `UiStageSpec`, `UiGuardianPolicy`, `GuardianFinding`, `GuardianReport`
  - `validateUiStagesManifest(manifest: Partial<ScenarioManifestV1>): { ok: boolean; errors: ValidationIssue[] }` (wywoływane również wewnątrz `validateScenarioDraftInput`)
  - `composeUiAttemptVerdict(input: { executionStatus: ExecutionStatus; functionalVerdict: FunctionalVerdict; visualHygiene: VisualHygieneVerdict; failOnWarning?: boolean }): { verdict: RunVerdict; reasonCodes: string[] }`

- [ ] **Step 1: Write the failing contract & verdict tests**

```ts
// testlab/contracts/test/ui-stages.test.ts
import test from "node:test";
import assert from "node:assert/strict";
import { validateScenarioDraftInput, validateUiStagesManifest } from "../dist/index.js";

test("accepts valid v4 UI manifest with ui_seed, ui_stages, and ui_guardian_policy", () => {
  const res = validateScenarioDraftInput({
    scenario_id: "control-room-fem-inspector",
    title: "Inspector FEM E2E",
    goal: "Verify staged Ms edit, mesh build, and FEM solve in Control Room.",
    author: "qa-engineer",
    mode: "ui",
    ui_scope: "interface_and_solver",
    target: "fullmag-control-room",
    profile: "fullmag-chromium",
    timeout_s: 240,
    webgl_profile: "swiftshader",
    ui_seed: {
      kind: "fms_archive",
      archive_path: "fixtures/auto_seed.fms",
      restore_mode: "resume",
      workspace_state_path: "fixtures/auto_seed.workspace.json",
    },
    ui_guardian_policy: {
      quick_on_every_stage: true,
      full_matrix_stages: ["stage_1"],
      viewports: ["1440x900", "1024x768"],
      themes: ["dark", "light"],
      check_reduced_transparency: true,
      fail_on_warning: false,
    },
    steps: [{ step_id: "stage_1", action: "Apply Ms in Inspector" }],
    assertions: [{ assertion_id: "a1", step_id: "stage_1", kind: "solver.completed" }],
    ui_stages: [
      {
        stage_id: "stage_1",
        title: "Apply Ms in Inspector",
        setup_actions: [
          {
            kind: "numeric_commit",
            target: { strategy: "form_label", scope: "#fm-inspector", label: "Ms" },
            value: "860e3",
            commit_via: "Enter",
          },
        ],
        seal_action: {
          kind: "inspector_apply",
          target: { strategy: "scoped_testid", scope: "#fm-inspector", testid: "inspector-apply-button" },
          assert_dom_root_preserved: true,
        },
        barriers: [{ kind: "scene_revision_advance", min_delta: 1 }],
        assertions: [],
        guardian_checkpoint: "full_matrix",
      },
    ],
  } as any);
  assert.equal(res.ok, true, JSON.stringify(res.errors));
});

test("rejects path traversal in ui_seed", () => {
  const res = validateUiStagesManifest({
    scenario_id: "bad-ui",
    mode: "ui",
    ui_scope: "interface_only",
    ui_seed: { kind: "python_script", script_path: "../outside.py" },
    ui_stages: [],
  } as any);
  assert.equal(res.ok, false);
  assert.ok(res.errors.some((e) => e.field.includes("script_path")));
});
```

```ts
// testlab/portal/verification/test/ui-verdict.test.ts
import test from "node:test";
import assert from "node:assert/strict";
import { composeUiAttemptVerdict } from "../dist/index.js";

test("visual_hygiene warning keeps overall verdict passed when failOnWarning is false", () => {
  const out = composeUiAttemptVerdict({
    executionStatus: "completed",
    functionalVerdict: "passed",
    visualHygiene: "warning",
    failOnWarning: false,
  });
  assert.equal(out.verdict, "passed");
  assert.deepEqual(out.reasonCodes, ["VISUAL_HYGIENE_WARNING"]);
});

test("visual_hygiene failed forces overall verdict failed", () => {
  const out = composeUiAttemptVerdict({
    executionStatus: "completed",
    functionalVerdict: "passed",
    visualHygiene: "failed",
  });
  assert.equal(out.verdict, "failed");
  assert.ok(out.reasonCodes.includes("VISUAL_HYGIENE_FAILED"));
});
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `npm --prefix testlab run test:contracts && npm --prefix testlab run test:verification`
Expected: FAIL (`Cannot find module '../src/ui-verdict.js'` oraz odrzucenie nieznanych kluczy `ui_seed` / `ui_stages`).

- [ ] **Step 3: Implement `ui-stages.ts`, `scenario-v1.schema.json` extensions, and `composeUiAttemptVerdict`**

Zdefiniuj typy w `testlab/contracts/src/ui-stages.ts` i wyeksportuj z `src/types.ts`; w `src/validation.ts` oraz `scenario-v1.schema.json` dodaj walidację bezpiecznych ścieżek względnych wewnątrz pakietu (`!path.startsWith("/") && !path.includes("..")`), unikalności `stage_id`, poprawnych rozdzielczości `WxH` oraz zakazu nieznanych typów barier. W `testlab/portal/verification/src/ui-verdict.ts` zaimplementuj regułę złożenia z §4.3.2 specyfikacji (`executionStatus !== "completed"` → `executionStatus`; `functionalVerdict !== "passed"` → `functionalVerdict`; `visualHygiene === "failed"` lub `(visualHygiene === "warning" && failOnWarning)` → `"failed"`).

- [ ] **Step 4: Run tests to verify they pass**

Run: `npm --prefix testlab run test:contracts && npm --prefix testlab run test:verification`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add testlab/contracts/src/ui-stages.ts testlab/contracts/src/types.ts testlab/contracts/src/validation.ts testlab/contracts/scenario-v1.schema.json testlab/contracts/test/ui-stages.test.ts testlab/portal/verification/src/ui-verdict.ts testlab/portal/verification/src/index.ts testlab/portal/verification/test/ui-verdict.test.ts
git diff --cached --name-only
git commit -m "feat(testlab-contracts): add v4 ui_stages, ui_seed, guardian schema and visual_hygiene verdict"
```

---

### Task 2: Naprawa integralności danych na żywo, dziedziczenia `package_files` oraz stronicowania 750+ przebiegów w Portalu (`B-01`, `B-04`, `B-05`, `B-06`, `B-07`)

**Files:**
- Modify: `testlab/portal/orchestration/src/store.ts:716-743, 1943-1998, 10331-10416, 12970-13005`
- Modify: `testlab/portal/web/src/model/draftFormModel.ts:39-52, 157-234, 356-374`
- Modify: `testlab/portal/web/src/App.tsx:376-425, 580-600, 1087-1145, 1880`
- Modify: `testlab/portal/web/src/components/ConvergenceChartsView.tsx:875, 921-938`
- Modify: `testlab/portal/web/src/components/CheckoutHistoryTab.tsx:520-535`
- Modify: `testlab/portal/web/src/components/ScenarioHistoryTab.tsx:268-308`
- Modify: `testlab/portal/web/src/components/RegressionMatrixView.tsx:81-134`
- Modify: `testlab/portal/web/src/components/StudyWizard.tsx:1542-1557, 2036-2069`
- Modify: `testlab/portal/web/src/components/QueueView.tsx:128-242`
- Modify: `testlab/portal/web/src/components/LeftNavigationPanel.tsx:464-508`
- Test: `testlab/portal/web/test/draftFormModel.test.ts`
- Test: `testlab/portal/web/test/liveDataFixes.test.ts`
- Test: `testlab/portal/orchestration/test/version-inheritance-and-device.test.ts`

**Interfaces:**
- Consumes: paginowane `GET /api/runs?limit=50&cursor=<cursor>&view=summary` (`store.listRunsPage`) ze sąsiedniego planu Hub/Infra (`Task 5` w `docs/superpowers/plans/2026-12-12-fullmagvalid-hub-infra-and-ops-plan.md`).
- Produces:
  - `resolveEffectiveRunDevice(run: LabRunSummary, attempt?: AttemptSummary | null): { device: "cpu" | "gpu"; gpuLabel: string | null }`
  - `formatCheckoutGroupBadge(groupKey: string): string` (usuwa podwójny prefiks `run:run_`)
  - `buildDraftPayloadFromForm(form: DraftFormState)` przenoszące `base_version_id`, `entrypoint_source` oraz `package_files`
  - Dziedziczenie niemutowanych `package_files` z `base_version_id` w `TestLabStore.createScenarioVersion` gdy `input.package_files === undefined` *(Review Focus #5)*

- [ ] **Step 1: Write the failing tests for package inheritance, GPU badge resolution, `run:run_` formatting, and Oracle exclusion in regression banner**

```ts
// testlab/portal/web/test/liveDataFixes.test.ts
import test from "node:test";
import assert from "node:assert/strict";
import { formatCheckoutGroupBadge, resolveEffectiveRunDevice } from "../src/model/v3Helpers.ts";
import { buildDraftPayloadFromForm, formStateFromVersion } from "../src/model/draftFormModel.ts";

test("resolveEffectiveRunDevice detects GPU from resolved/requested spec or non-zero VRAM", () => {
  const out = resolveEffectiveRunDevice(
    { device: null, requested_solver_spec: { device: "gpu" }, resolved_solver_spec: null, confirmed_gpu_model: null } as any,
    { telemetry: { vram_peak_bytes: 1_410_000_000 }, confirmed_gpu_model: "NVIDIA GeForce RTX 4090" } as any,
  );
  assert.equal(out.device, "gpu");
  assert.equal(out.gpuLabel, "NVIDIA GeForce RTX 4090");
});

test("formatCheckoutGroupBadge strips duplicate run: prefix", () => {
  assert.equal(formatCheckoutGroupBadge("run:run_8f3a19c4b2e10999"), "run_8f3a19c4b2…");
  assert.equal(formatCheckoutGroupBadge("02b0677f99aa11223344"), "02b0677f");
});

test("formStateFromVersion -> buildDraftPayloadFromForm preserves package_files and entrypoint_source (RF-5)", () => {
  const files = { "scenario.spec.ts": "import { test } from '@playwright/test';", "fixtures/seed.py": "import fullmag as fm" };
  const form = formStateFromVersion({ scenario_id: "ui-smoke", mode: "ui", ui_scope: "interface_only" } as any, { version_id: "ver_1", manifest: { steps: [{ step_id: "s1", action: "open" }], assertions: [{ assertion_id: "a1", step_id: "s1", kind: "ui.visible", locator: { role: "main" }, expected: true }] } } as any, files);
  const payload = buildDraftPayloadFromForm(form);
  assert.equal(payload.base_version_id, "ver_1");
  assert.equal(payload.package_files?.["scenario.spec.ts"], files["scenario.spec.ts"]);
  assert.equal(payload.package_files?.["fixtures/seed.py"], files["fixtures/seed.py"]);
});
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `npm --prefix testlab run test:web`
Expected: FAIL (`resolveEffectiveRunDevice is not exported`, `payload.package_files` is `undefined`).

- [ ] **Step 3: Implement package inheritance, GPU/regression/freshness data fixes, paginated run list, and `502` error surfacing**

1. W `store.ts`: (a) w `createScenarioVersion` (`L716-743, 1943-1998`), gdy `input.package_files === undefined` i podano `base_version_id` (lub scenariusz ma `latest_version_id`), skopiuj słownik plików poprzedniej wersji przed nałożeniem zmienionego `entrypoint_source`; (b) w `store.ts:12974, 12994-12995` oraz `ConvergenceChartsView.tsx:921-938` użyj kolejności `resolved_solver_spec?.device ?? run.device ?? requested_solver_spec?.device ?? (vram_peak_bytes > 0 ? "gpu" : "cpu")`; (c) w `store.ts:10331-10416` wyklucz `solver_engine = 'mumax3'` z detektora regresji Fullmaga i grupuj po `(variant_id, resolved_lane)`.
2. W `draftFormModel.ts` i `App.tsx:1087-1145` pobieraj `GET /api/versions/:id/files` przy `handleEditAsNewVersion`, zachowuj `package_files`, w `App.tsx:418-420` raportuj błąd HTTP (`502`) przez `BannerNotice` (`tone: "danger"`), a w `App.tsx:583`, `QueueView.tsx` i `LeftNavigationPanel.tsx` ładuj strony po `50` przebiegów z przyciskiem `Załaduj starsze` i oknem wirtualizacji wierszy.
3. W `CheckoutHistoryTab.tsx:525`, `ScenarioHistoryTab.tsx:276-305`, `RegressionMatrixView.tsx:81-134` (przekazanie `freshnessSummary` z `App.tsx`) oraz `StudyWizard.tsx:1542-1557, 2036-2069` zastosuj formatowanie skrótów bez `run:run_` i wiszących kropek oraz spójne liczniki blokad plannera i etykiet `{envName} · {worker_hint}`.

- [ ] **Step 4: Run tests to verify they pass**

Run: `npm --prefix testlab run test:web && npm --prefix testlab run test:orchestration`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add testlab/portal/orchestration/src/store.ts testlab/portal/orchestration/test/version-inheritance-and-device.test.ts testlab/portal/web/src/model/draftFormModel.ts testlab/portal/web/src/model/v3Helpers.ts testlab/portal/web/src/App.tsx testlab/portal/web/src/components/ConvergenceChartsView.tsx testlab/portal/web/src/components/CheckoutHistoryTab.tsx testlab/portal/web/src/components/ScenarioHistoryTab.tsx testlab/portal/web/src/components/RegressionMatrixView.tsx testlab/portal/web/src/components/StudyWizard.tsx testlab/portal/web/src/components/QueueView.tsx testlab/portal/web/src/components/LeftNavigationPanel.tsx testlab/portal/web/test/draftFormModel.test.ts testlab/portal/web/test/liveDataFixes.test.ts
git diff --cached --name-only
git commit -m "fix(testlab-portal): preserve package_files on version draft and fix live GPU/regression/pagination bugs"
```

---

### Task 3: Naprawa kontrastu WCAG 2.2 AA, semantyki alertów, dostępności klawiaturowej/ARIA i budżetu przestrzeni roboczej (`B-02`, `B-08..B-12`, `M-01..M-07`, `P-01..04`)

**Files:**
- Create: `testlab/portal/web/src/components/NumericDraftInput.tsx`
- Delete: `testlab/portal/web/src/components/CommandRibbon.tsx`
- Modify: `testlab/portal/web/src/styles/index.css:9-15`
- Modify: `testlab/portal/web/src/styles/testlab.css`
- Modify: `testlab/portal/web/src/model/studyDefinitionDraft.ts`
- Modify: `testlab/portal/web/src/App.tsx`
- Modify: `testlab/portal/web/src/components/StudyDefinitionTab.tsx`
- Modify: `testlab/portal/web/src/components/StudyVariantsCampaignTab.tsx`
- Modify: `testlab/portal/web/src/components/StudyWizard.tsx`
- Modify: `testlab/portal/web/src/components/ScenarioCard.tsx`
- Modify: `testlab/portal/web/src/components/FreshnessBadge.tsx`
- Modify: `testlab/portal/web/src/components/BottomDock.tsx`
- Modify: `testlab/portal/web/src/components/SweepDagGraph.tsx`
- Modify: `testlab/portal/web/src/components/RunPipelineView.tsx`
- Modify: `testlab/portal/web/src/components/FullmagCodeEditor.tsx`
- Modify: `testlab/portal/web/src/components/AuthGateAndTokens.tsx`
- Modify: `testlab/portal/web/src/components/HubUpdateModal.tsx`
- Modify: `testlab/portal/web/src/components/CommandPalette.tsx`
- Modify: `testlab/portal/web/src/components/RightInspectorPanel.tsx`
- Modify: `testlab/portal/web/src/components/ScenarioDraftForm.tsx`, `SuitesPipelinesView.tsx`, `SchedulesView.tsx`, `EnvironmentsView.tsx`, `AppHeader.tsx`
- Test: `testlab/portal/web/test/wcagAndAuthoringHygiene.test.ts`

**Interfaces:**
- Consumes: tokeny Catppuccin Mocha/Latte z `testlab/portal/web/src/styles/control-room/theme.css`.
- Produces:
  - `BannerNotice = { tone: "ok" | "warn" | "danger"; message: string }`
  - `EditableAssertionRow` ze stabilnym `readonly rowKey: string` oraz flagą `staleFromMx3?: boolean` *(Review Focus #5)*
  - `NumericDraftInput(props: { id?: string; value: number; min?: number; max?: number; ariaLabel?: string; onCommit: (next: number) => void })` (swobodny Backspace, commit na `Enter`/`onBlur`, ucieczka `Escape`)
  - `formatPolishCount(n: number, forms: [one: string, few: string, many: string]): string`

- [ ] **Step 1: Write the failing tests for contrast ratios, stable `rowKey`, non-destructive `.mx3` stale criteria, OAuth `return_to`, and Polish flexion**

```ts
// testlab/portal/web/test/wcagAndAuthoringHygiene.test.ts
import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { applyMx3SourceEditToCriteria, createEditableAssertionRow } from "../src/model/studyDefinitionDraft.ts";
import { buildGitHubOAuthStartHref, formatPolishCount } from "../src/model/v2Helpers.ts";

test("EditableAssertionRow keeps identical rowKey when assertion_id changes (B-02, RF-5)", () => {
  const row = createEditableAssertionRow({ assertion_id: "m1", kind: "numeric.close" } as any);
  const updated = { ...row, assertion_id: "demag_energy_err" };
  assert.ok(row.rowKey.length >= 8);
  assert.equal(updated.rowKey, row.rowKey);
});

test("editing reference.mx3 marks extracted criteria stale without erasing hand-tuned atol/rtol (M-03, RF-5)", () => {
  const existing = [{ ...createEditableAssertionRow({ assertion_id: "mx", atol: 2e-5, rtol: 1e-4 } as any), sourceOrigin: "mx3_expect" as const }];
  const afterComment = applyMx3SourceEditToCriteria(existing, "// comment added\nexpect(\"mx\", m.Comp(0).Average(), 0, 1e-3)");
  assert.equal(afterComment.length, 1);
  assert.equal(afterComment[0].atol, 2e-5);
  assert.equal(afterComment[0].rtol, 1e-4);
  assert.equal(afterComment[0].staleFromMx3, true);
});

test("testlab.css contains zero raw low-contrast Tailwind status hexes and defines .tl-alert--warn (B-08, B-09)", () => {
  const css = readFileSync(new URL("../src/styles/testlab.css", import.meta.url), "utf8");
  for (const forbidden of ["#fbbf24", "#4ade80", "#38bdf8", "#f87171"]) {
    assert.equal(css.includes(forbidden), false, `Forbidden low-contrast hex ${forbidden} still in testlab.css`);
  }
  assert.ok(css.includes(".tl-alert--warn"));
  assert.ok(css.includes(".tl-alert--danger"));
});

test("OAuth deep-link preserves query string and Polish flexion formats counts (M-02, M-06)", () => {
  assert.equal(
    buildGitHubOAuthStartHref("/?scenario=mx3-demagcube&tab=variants"),
    "/api/auth/github/start?return_to=%2F%3Fscenario%3Dmx3-demagcube%26tab%3Dvariants",
  );
  assert.equal(formatPolishCount(4, ["symulację", "symulacje", "symulacji"]), "4 symulacje");
});
```

- [ ] **Step 2: Run test to verify it fails**

Run: `npm --prefix testlab run test:web`
Expected: FAIL (`applyMx3SourceEditToCriteria is not exported` oraz obecność `#fbbf24` w `testlab.css`).

- [ ] **Step 3: Implement WCAG 2.2 AA tokens, `BannerNotice`, keyboard/ARIA fixes, `NumericDraftInput`, and workspace vertical budget**

1. **Kolory i alerty (`B-08`, `B-09`):** w `testlab.css` wprowadź `.tl-alert--danger`, `.tl-alert--warn`, `.tl-alert--info`, zamień `#fbbf24/#4ade80/#38bdf8/#f87171` na `var(--fm-warning-text | --fm-success-text | --fm-accent-text | --fm-danger-text)` oraz `var(--fm-text-inverse)` na pełnym `--fm-danger` (`SweepDagGraph.tsx:492-511` analogicznie); usuń 5 niezdefiniowanych tokenów (`--fm-bg-base` → `--fm-bg-canvas`, `--fm-surface-subtle` → `--fm-surface-1`, `--fm-accent-border` → `color-mix(in srgb, var(--fm-accent) 45%, transparent)`, `--fm-ok` → `--fm-success-text`, `--fm-space-2-5` → `10px`); w `App.tsx` przełącz wszystkie 11 wywołań błędów na `tone: "danger"` (`role="alert"`).
2. **Authoring fizyczny (`B-02`, `M-03`):** użyj `<tr key={row.rowKey}>` w `StudyDefinitionTab.tsx:1656`, zastąp `discardSourceCriteria()` funkcją `applyMx3SourceEditToCriteria`, podmień pola `Number(v) || default` w `StudyVariantsCampaignTab` i `StudyWizard` na `<NumericDraftInput />` oraz odsłoń zakładkę `observables.py`, kolumnę `rtol`, `custom sweep` i selektor integratora w `StudyWizard`.
3. **WCAG 2.2 AA — nazwy, klawiatura, modale (`B-10`, `B-11`, `P-01..04`):** dodaj `aria-label` / `htmlFor` we wszystkich wskazanych polach; w `FullmagCodeEditor.tsx:124` ładuj `indentWithTab` tylko gdy `!readOnly` i dodaj `Escape` zwalniające fokus; przenieś `ApiTokensModal` i `HubUpdateModal` na natywny `<dialog>.showModal()`; osadź `<button>` w klikalnych wierszach `<tr>`; dodaj `ArrowUp/Down/Enter` w `CommandPalette`, `role="group"` + kartę oblanych asercji/`stderr` w `SweepDagGraph` + `← Wróć do badania` w `RunPipelineView`, `useToolbarRovingFocus` na `role="tablist"` i `aria-sort` w historii.
4. **Budżet pionowy, responsywność i spójność (`B-12`, `M-01`, `M-02`, `M-04..M-07`):** skondensuj `.tl-studio-header` do `44 px` z `Cel: <ref> ▾` i CTA `Uruchom`, zwiń `<FreshnessBadge>` do `34 px` i `BottomDock` domyślnie do `32 px` (`>= 580 px` sceny na `1440×900`), obniż `@container study-stage` dla `.tl-split-editor` do `600px`, wprowadź szuflady `position: fixed` poniżej `960px` i `@media (pointer: coarse)` `44×44px`, przekaż `?return_to=` w OAuth i pełną synchronizację `URLSearchParams` (`focus`, `version`, `campaign`, `view`), napraw fleksję/etykiety i usuń martwy `CommandRibbon.tsx` oraz import `ribbon.css` w `styles/index.css`, adaptując `.fm-inspector` w `RightInspectorPanel.tsx`.

- [ ] **Step 4: Run tests and production bundle build to verify**

Run: `npm --prefix testlab run test:web && npm --prefix testlab run build -w @testlab/web`
Expected: PASS i czysty build TypeScript + Vite.

- [ ] **Step 5: Commit**

```bash
git rm testlab/portal/web/src/components/CommandRibbon.tsx
git add testlab/portal/web/src/ testlab/portal/web/test/wcagAndAuthoringHygiene.test.ts
git diff --cached --name-only
git commit -m "fix(testlab-web): remediate WCAG 2.2 AA contrast, keyboard accessibility, authoring focus and 1440x900 workspace budget"
```

---

### Task 4: Minimalny mostek haków testowych `window.__FULLMAG_TEST_HOOKS__` w Control Room

**Files:**
- Create: `apps/control-room/src/kernel/testing/installFullmagTestHooks.ts`
- Modify: `apps/control-room/src/kernel/KernelProvider.tsx`
- Modify: `apps/control-room/src/modules/script-editor/ScriptEditorModule.tsx`
- Modify: `apps/control-room/src/modules/viewport-3d/Viewport3DModule.tsx`
- Test: `apps/control-room/src/kernel/testing/installFullmagTestHooks.test.ts`

**Interfaces:**
- Consumes: istniejący rejestr kamery `__FULLMAG_READ_VIEWPORT_3D_CAMERA_CONTROLS__`, zasób sesji kernelu i instancję `EditorView` CodeMirror 6.
- Produces:
  - `FullmagControlRoomTestHooks` (`version: "1.0.0"`, `getSessionScope()`, `getSceneRevision()`, `getViewport3DCamera()`, `setViewport3DCamera(pose)`, `getWebGLHealth()`, `getCodeMirrorView(slotId)`)
  - `installFullmagTestHooksIfEnabled(targetWindow: Window, deps: TestHookProviders): () => void` (no-op w produkcyjnym bundle bez `window.__FULLMAG_CONFIG__?.enableTestHooks === true`)

- [ ] **Step 1: Write the failing Vitest unit test**

```ts
// apps/control-room/src/kernel/testing/installFullmagTestHooks.test.ts
import { describe, expect, it } from "vitest";
import { installFullmagTestHooksIfEnabled } from "./installFullmagTestHooks";

describe("installFullmagTestHooksIfEnabled", () => {
  it("does not expose hooks in production when enableTestHooks is false", () => {
    const fakeWin = { __FULLMAG_CONFIG__: { enableTestHooks: false } } as unknown as Window;
    const cleanup = installFullmagTestHooksIfEnabled(fakeWin, {
      isDev: false,
      getSessionScope: () => ({ session_id: "s1", session_epoch: "1", request_scope_epoch: "api:1" }),
      getSceneRevision: () => 4,
      getViewport3DCamera: () => null,
      setViewport3DCamera: async () => {},
      getWebGLHealth: () => null,
      getCodeMirrorView: () => null,
    });
    expect((fakeWin as any).__FULLMAG_TEST_HOOKS__).toBeUndefined();
    cleanup();
  });

  it("exposes read/camera/editor hooks when enableTestHooks is true and cleans up on unmount", () => {
    const fakeWin = { __FULLMAG_CONFIG__: { enableTestHooks: true } } as unknown as Window;
    const cleanup = installFullmagTestHooksIfEnabled(fakeWin, {
      isDev: false,
      getSessionScope: () => ({ session_id: "s1", session_epoch: "2", request_scope_epoch: "api:2" }),
      getSceneRevision: () => 7,
      getViewport3DCamera: () => ({ position: [0, 0, 1], target: [0, 0, 0], up: [0, 1, 0], zoom: 1, projection: "perspective" }),
      setViewport3DCamera: async () => {},
      getWebGLHealth: () => ({ hasContext: true, isContextLost: false, renderer: "ANGLE (SwiftShader)", drawingBuffer: [1440, 900] }),
      getCodeMirrorView: () => null,
    });
    expect((fakeWin as any).__FULLMAG_TEST_HOOKS__.getSceneRevision()).toBe(7);
    expect((fakeWin as any).__FULLMAG_TEST_HOOKS__.getSessionScope()?.session_epoch).toBe("2");
    cleanup();
    expect((fakeWin as any).__FULLMAG_TEST_HOOKS__).toBeUndefined();
  });
});
```

- [ ] **Step 2: Run test in the worktree's Docker Compose `frontend` container to verify it fails (`AGENTS.md`)**

Run: `docker compose -p fullmag-worktree-<task_id> exec -T frontend pnpm --dir /workspace/apps/control-room exec vitest run src/kernel/testing/installFullmagTestHooks.test.ts`
Expected: FAIL (`Cannot find module './installFullmagTestHooks'`).

- [ ] **Step 3: Implement `installFullmagTestHooks.ts` and wire providers in `KernelProvider`, `Viewport3DModule`, and `ScriptEditorModule`**

Zaimplementuj lekki rejestr dostawców (mapa `slotId -> EditorView` z `ScriptEditorModule`, odczyt `gl.getParameter(debugInfo.UNMASKED_RENDERER_WEBGL)` + `gl.isContextLost()` + `[gl.drawingBufferWidth, gl.drawingBufferHeight]` i `setViewport3DCamera` z `2 × requestAnimationFrame` w `Viewport3DModule`, oraz aktualny zakres sesji i `scene_revision` w `KernelProvider`). Zachowaj 100% zgodność ze `scripts/check-architecture-hygiene.mjs` oraz `scripts/check-api-hygiene.mjs`.

- [ ] **Step 4: Run test and architecture hygiene gates inside the worktree's `frontend` container**

Run: `docker compose -p fullmag-worktree-<task_id> exec -T frontend sh -lc "cd /workspace/apps/control-room && pnpm exec vitest run src/kernel/testing/installFullmagTestHooks.test.ts && pnpm run check:architecture-hygiene && pnpm run check:api-hygiene"`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add apps/control-room/src/kernel/testing/installFullmagTestHooks.ts apps/control-room/src/kernel/testing/installFullmagTestHooks.test.ts apps/control-room/src/kernel/KernelProvider.tsx apps/control-room/src/modules/script-editor/ScriptEditorModule.tsx apps/control-room/src/modules/viewport-3d/Viewport3DModule.tsx
git diff --cached --name-only
git commit -m "feat(control-room): expose opt-in window.__FULLMAG_TEST_HOOKS__ for automated UI verification"
```

---

### Task 5: Seedowanie OpenAPI v2, `SessionScopeTracker`, Playwright `1.65.2` Dual-WebGL, 5-Gate Readiness i `FullmagV2UiTargetObserverAdapter`

**Files:**
- Create: `testlab/workers/ui/src/session-seeder.ts`
- Create: `testlab/workers/ui/src/readiness.ts`
- Create: `testlab/workers/ui/src/fullmag-v2-observer.ts`
- Modify: `testlab/workers/ui/src/index.ts`
- Modify: `testlab/workers/ui/package.json`
- Modify: `testlab/workers/playwright/package.json`
- Modify: `testlab/package.json`
- Modify: `testlab/deploy/Dockerfile.runner-ui`
- Modify: `testlab/deploy/compose.yaml:55-80`
- Modify: `testlab/deploy/remote-runner/compose.yaml:25-45`
- Test: `testlab/workers/ui/test/fullmag-v2-lifecycle.test.ts`

**Interfaces:**
- Consumes: `UiSeedSpec`, `WebGlProfile` z Task 1; oficjalne trasy OpenAPI v2 Fullmaga (`GET /v2/sessions`, `POST /v2/sessions`, `DELETE /v2/sessions/{session_id}`, `GET /v2/sessions/current`, `GET /v2/sessions/current/status`, `POST /v2/sessions/current/model/script/apply`, `POST /v2/sessions/current/persistence/imports`, `GET /v2/sessions/current/simulation/runs/{run_id}`, `GET /v2/sessions/current/diagnostics/{performance,gpu,cpu}`).
- Produces:
  - `SessionScopePin = { session_id: string; session_epoch: string; request_scope_epoch: string }`
  - `formatSessionScopeHeader(pin: SessionScopePin): string` (`"session=...&epoch=...&request_scope_epoch=..."`)
  - `SessionScopeTracker` (`refreshFromStatus(): Promise<SessionScopePin | null>`, `lineage(): SessionScopePin[]`) *(Review Focus #2)*
  - `seedControlRoomSession(options: { apiBaseUrl: string; attemptId: string; seed: UiSeedSpec; packageDir: string; isActiveUserWorktree: boolean; allowDisposableReplace?: boolean; laneSpec?: SolverExecutionSpec }): Promise<SessionScopeTracker>`
  - `buildWebGlChromiumArgs(profile: WebGlProfile): string[]` + `awaitFiveGateReadiness(...)`
  - `FullmagV2UiTargetObserverAdapter` implementujący `UiTargetObserverAdapter` (`target_execution_id = "${session_id}:${run_id}"`)

- [ ] **Step 1: Write the failing test covering all 3 `ui_seed` modes, active-worktree protection, dynamic `SessionScopeTracker` across `New/Open/Close Project` (RF-2), and `FullmagV2UiTargetObserverAdapter`**

```ts
// testlab/workers/ui/test/fullmag-v2-lifecycle.test.ts
import test from "node:test";
import assert from "node:assert/strict";
import http from "node:http";
import { mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { seedControlRoomSession } from "../dist/session-seeder.js";
import { FullmagV2UiTargetObserverAdapter } from "../dist/fullmag-v2-observer.js";
import { buildWebGlChromiumArgs } from "../dist/readiness.js";

test("Active-Worktree Guard blocks replacing non-fmv user session without explicit consent", async () => {
  const srv = http.createServer((req, res) => {
    if (req.url === "/v2/sessions/current") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify({ session_id: "user_1", name: "My Thesis Model", current: true }));
      return;
    }
    res.writeHead(404).end();
  });
  await new Promise<void>((r) => srv.listen(0, "127.0.0.1", r));
  const port = (srv.address() as any).port;
  try {
    await assert.rejects(
      () =>
        seedControlRoomSession({
          apiBaseUrl: `http://127.0.0.1:${port}`,
          attemptId: "att_1",
          seed: { kind: "empty_workspace" },
          packageDir: tmpdir(),
          isActiveUserWorktree: true,
        }),
      /ACTIVE_USER_SESSION_PROTECTED/,
    );
  } finally {
    srv.close();
  }
});

test("SessionScopeTracker starts at null on empty_workspace, tracks epoch switch on project open, and resolves Fullmag v2 run (RF-2)", async () => {
  let activeSession: any = null;
  const deletedIds: string[] = [];
  const srv = http.createServer((req, res) => {
    if (req.method === "GET" && req.url === "/v2/sessions") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify({ schema_version: "2.0.0", sessions: activeSession ? [activeSession] : [{ session_id: "stale_0", current: true }] }));
      return;
    }
    if (req.method === "DELETE" && req.url?.startsWith("/v2/sessions/")) {
      deletedIds.push(req.url.split("/").pop()!);
      activeSession = null;
      res.writeHead(204).end();
      return;
    }
    if (req.method === "GET" && req.url === "/v2/sessions/current") {
      if (!activeSession) return void res.writeHead(404).end();
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify(activeSession));
      return;
    }
    if (req.method === "GET" && req.url === "/v2/sessions/current/status") {
      if (!activeSession) return void res.writeHead(404).end();
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify({ session: activeSession, run: { run_id: "run_99", status: "completed" } }));
      return;
    }
    if (req.method === "GET" && req.url === "/v2/sessions/current/simulation/runs/run_99") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify({
        session_id: activeSession.session_id,
        run_id: "run_99",
        status: "completed",
        execution_provenance: {
          execution_engine: "fem_cpu_mfem",
          precision: "double",
          resolved_execution: { backend: "fem", device: "cpu", precision: "double" },
        },
      }));
      return;
    }
    if (req.url?.startsWith("/v2/sessions/current/diagnostics/")) {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify({ duration_ms: 412, ram_peak_bytes: 268435456, vram_peak_bytes: 0 }));
      return;
    }
    res.writeHead(404).end();
  });
  await new Promise<void>((r) => srv.listen(0, "127.0.0.1", r));
  const apiBaseUrl = `http://127.0.0.1:${(srv.address() as any).port}`;
  try {
    const pkg = mkdtempSync(path.join(tmpdir(), "fmv-pkg-"));
    writeFileSync(path.join(pkg, "empty"), "");
    const tracker = await seedControlRoomSession({
      apiBaseUrl,
      attemptId: "att_2",
      seed: { kind: "empty_workspace" },
      packageDir: pkg,
      isActiveUserWorktree: false,
    });
    assert.deepEqual(deletedIds, ["stale_0"]);
    assert.equal(tracker.current(), null);

    // Simulate test clicking "New Project" -> new session & epoch appear
    activeSession = { session_id: "sess_new", session_epoch: "5", request_scope_epoch: "instA:5", name: "Untitled", current: true };
    const refreshed = await tracker.refreshFromStatus();
    assert.equal(refreshed?.session_id, "sess_new");
    assert.equal(tracker.lineage().length, 1);

    const observer = new FullmagV2UiTargetObserverAdapter({ apiBaseUrl, scopeTracker: tracker });
    const link = await observer.resolveSolverExecutionLink({ uiScope: "interface_and_solver" } as any);
    assert.equal(link.targetExecutionId, "sess_new:run_99");
    assert.equal(link.resolvedSolverSpec?.discretization, "fem");
  } finally {
    srv.close();
  }
});

test("buildWebGlChromiumArgs separates swiftshader and nvidia_egl profiles", () => {
  assert.ok(buildWebGlChromiumArgs("swiftshader").includes("--use-angle=swiftshader-webgl"));
  assert.ok(buildWebGlChromiumArgs("nvidia_egl").includes("--use-angle=gl-egl"));
});
```

- [ ] **Step 2: Run test to verify it fails**

Run: `npm --prefix testlab run build -w @testlab/worker-ui && node --test testlab/workers/ui/test/fullmag-v2-lifecycle.test.ts`
Expected: FAIL (`Cannot find module '../src/session-seeder.js'`).

- [ ] **Step 3: Implement `session-seeder.ts`, `readiness.ts`, `fullmag-v2-observer.ts`, and Playwright `1.65.2` container upgrades**

1. Dodaj skrypt `"test": "npm run build && node --test test/*.test.ts"` w `testlab/workers/ui/package.json` oraz `testlab/workers/playwright/package.json` (i dopisz `test:playwright` + `test:ui` do `testlab/package.json`). Zaktualizuj `@playwright/test` w `workers/playwright/package.json` oraz obraz w `testlab/deploy/Dockerfile.runner-ui` do **`1.65.2`** (`mcr.microsoft.com/playwright:v1.65.2-noble`), dodaj `init: true` i `shm_size: "2gb"` w obu plikach `compose.yaml`, a w `PlaywrightUiExecutor` ustaw `trace: "retain-on-failure"`.
2. W `session-seeder.ts` zaimplementuj dokładne sekwencje z §2.4 specyfikacji (`DELETE /v2/sessions/{session_id}` dla `empty_workspace`; `POST /v2/sessions` `replace_current: true` + `GET /v2/sessions/current/status` + `POST /v2/sessions/current/model/script/apply` z `consent.script_sha256` dla `python_script`; `POST /v2/sessions` + `POST /v2/sessions/current/persistence/imports` dla `fms_archive`) oraz `SessionScopeTracker`.
3. W `readiness.ts` i `fullmag-v2-observer.ts` zaimplementuj 5 bramek gotowości (w tym fail-closed porównanie `x-fullmag-build-identity.git_commit` i `UNMASKED_RENDERER_WEBGL` dla `swiftshader` vs `nvidia_egl`) oraz wybór `FullmagV2UiTargetObserverAdapter` dla wszystkich `target_key` zaczynających się od `fullmag-` (pozostawiając `NeutralMockUiTargetObserverAdapter` dla `neutral-ui-app`).

- [ ] **Step 4: Run tests to verify they pass**

Run: `npm --prefix testlab test -w @testlab/worker-ui`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add testlab/package.json testlab/workers/playwright/package.json testlab/workers/ui/package.json testlab/workers/ui/src/ testlab/workers/ui/test/fullmag-v2-lifecycle.test.ts testlab/deploy/Dockerfile.runner-ui testlab/deploy/compose.yaml testlab/deploy/remote-runner/compose.yaml
git diff --cached --name-only
git commit -m "feat(runner-ui): upgrade to Playwright 1.65.2 dual-WebGL, OpenAPI v2 seeding and FullmagV2UiTargetObserverAdapter"
```

---

### Task 6: Pięciosilnikowy `@testlab/playwright` `GuardianSuite(Page | Frame)` i adnotowane mapy ciepła PNG

**Files:**
- Create: `testlab/workers/playwright/src/guardian/GuardianSuite.ts`
- Create: `testlab/workers/playwright/src/guardian/contrastGlass.ts`
- Create: `testlab/workers/playwright/src/guardian/textCollision.ts`
- Create: `testlab/workers/playwright/src/guardian/layoutOcclusion.ts`
- Create: `testlab/workers/playwright/src/guardian/viewportHealth.ts`
- Create: `testlab/workers/playwright/src/guardian/runtimeHygiene.ts`
- Create: `testlab/workers/playwright/src/guardian/heatmapOverlay.ts`
- Modify: `testlab/workers/playwright/src/index.ts`
- Modify: `testlab/workers/playwright/package.json` (dodanie `@axe-core/playwright` i `pngjs` / wbudowanego dekodera PNG Playwrighta)
- Test: `testlab/workers/playwright/test/guardian-suite.test.ts`

**Interfaces:**
- Consumes: `UiGuardianPolicy`, `GuardianFinding`, `GuardianReport`, `VisualHygieneStatus` z Task 1; `Page | Frame` z `@playwright/test`.
- Produces:
  - `GuardianSuite.run(target: Page | Frame, options: { stageId: string; mode: "quick" | "full_matrix"; policy?: UiGuardianPolicy; artifactDir: string; seedKind?: UiSeedSpec["kind"]; runtimeCollector: RuntimeHygieneCollector }): Promise<GuardianReport>` *(Review Focus #4)*
  - `RuntimeHygieneCollector.attach(page: Page, options?: { expectedErrors?: string[] }): RuntimeHygieneCollector`
  - `computeGlassWorstCaseContrast(fgRgb: [number, number, number], bgSamplesRgb: Array<[number, number, number]>): { crWorst: number; p10Lum: number; p90Lum: number }`

- [ ] **Step 1: Write the failing tests for glass `p10/p90` contrast, `NaN`/clipping vs `OverflowText`, idle `404` allowlist, and `Frame` coordinate offset (RF-4)**

```ts
// testlab/workers/playwright/test/guardian-suite.test.ts
import test from "node:test";
import assert from "node:assert/strict";
import { computeGlassWorstCaseContrast, classifyGlassTextContrast } from "../dist/guardian/contrastGlass.js";
import { evaluateOverflowElement } from "../dist/guardian/textCollision.js";
import { filterUnexpectedHttpErrors } from "../dist/guardian/runtimeHygiene.js";
import { resolveTargetScreenshotClip } from "../dist/guardian/GuardianSuite.js";

test("computeGlassWorstCaseContrast catches bright WebGL hotspot behind light glass text", () => {
  const fgWhite: [number, number, number] = [245, 246, 250];
  const bgWithBrightHotspot: Array<[number, number, number]> = [
    ...Array(7).fill([24, 24, 37]),
    ...Array(3).fill([210, 215, 225]), // bright canvas region -> p90 luminance high!
  ];
  const { crWorst } = computeGlassWorstCaseContrast(fgWhite, bgWithBrightHotspot);
  assert.ok(crWorst < 3.8);
  assert.equal(classifyGlassTextContrast(crWorst, false), "failed");
});

test("evaluateOverflowElement allows [data-slot='overflow-text'] with full title >=55% visible, flags severe squeeze, fails raw clipping (RF-4)", () => {
  assert.equal(
    evaluateOverflowElement({ isOverflowTextSlot: true, hasFullAccessibleTitle: true, clientWidth: 120, scrollWidth: 180 }),
    "clean",
  );
  assert.equal(
    evaluateOverflowElement({ isOverflowTextSlot: true, hasFullAccessibleTitle: true, clientWidth: 40, scrollWidth: 180 }),
    "warning",
  );
  assert.equal(
    evaluateOverflowElement({ isOverflowTextSlot: false, hasFullAccessibleTitle: false, clientWidth: 90, scrollWidth: 140 }),
    "failed",
  );
});

test("filterUnexpectedHttpErrors allowlists Control Room expected idle 404 probes up to exact caps (RF-4)", () => {
  const errors = filterUnexpectedHttpErrors(
    [
      { method: "GET", path: "/v2/sessions/current/simulation/preparation", status: 404 },
      { method: "GET", path: "/v2/sessions/current/simulation/preparation", status: 404 },
      { method: "GET", path: "/v2/sessions/current/simulation/runs/current", status: 404 },
      { method: "GET", path: "/v2/sessions/current", status: 404 },
    ],
    { seedKind: "empty_workspace" },
  );
  assert.equal(errors.length, 0);

  const thirdPrep = filterUnexpectedHttpErrors(
    Array(3).fill({ method: "GET", path: "/v2/sessions/current/simulation/preparation", status: 404 }),
    { seedKind: "python_script" },
  );
  assert.equal(thirdPrep.length, 1);
});

test("resolveTargetScreenshotClip offsets clip by iframe rect when target is a Mode A Frame (RF-4)", () => {
  const clip = resolveTargetScreenshotClip(
    { x: 100, y: 50, width: 200, height: 24 },
    { x: 0, y: 36, width: 1440, height: 900 },
  );
  assert.deepEqual(clip, { x: 100, y: 86, width: 200, height: 24 });
});
```

- [ ] **Step 2: Run test to verify it fails**

Run: `npm --prefix testlab test -w @testlab/playwright`
Expected: FAIL (`Cannot find module '../src/guardian/contrastGlass.js'`).

- [ ] **Step 3: Implement the 5 engines of `GuardianSuite(Page | Frame)`, read-only matrix guard, and annotated PNG heatmap generator**

Zaimplementuj wszystkie progi liczbowe z §4.1–4.3 specyfikacji:
- `contrastGlass.ts`: `@axe-core/playwright` + próbkowanie `p10/p90` luminancji względnej z wycinka PNG pod tekstami na `.fm-glass` / `backdrop-filter` (`< 3.8` → `failed`, `3.8..4.5` → `warning` dla tekstu normalnego na szkle; `< 4.5` → `failed` na pełnym tle).
- `textCollision.ts`: regex `/\bNaN\b|\bundefined\b|\[object Object\]|\bInfinity\b|-Infinity/`, reguła `[data-slot="overflow-text"]` (`>= 0.55` `clean`, `< 0.55` `warning`, brak slotu/tooltipa `failed`) oraz przecięcie AABB rodzeństwa `> 4 px²` → `failed`.
- `layoutOcclusion.ts`: `scrollWidth > innerWidth + 1`, główne landmarki `< 180 px` szer. lub `< 240 px` wys. (`PRIMARY_WORKSPACE_STARVED`), kontrolki poza ekranem, `elementsFromPoint(cx, cy)` dla modali/stopki Inspectora oraz cele `< 24×24 px` (`failed`) / `< 44×44 px` na `pointer: coarse` (`warning`).
- `viewportHealth.ts`: `webglcontextlost`, niezerowy `drawingBuffer`, entropia Shannona `<canvas>` (`100%` jednorodne przy niepustej scenie → `failed`, `< 0.15 bit` → `warning`), niepusty ECharts oraz budżet klatek (`p95 > 120 ms` / zamrożenie `> 500 ms` → `failed`).
- `runtimeHygiene.ts` + `heatmapOverlay.ts` + `GuardianSuite.ts`: blokada mutacji `POST/PUT/PATCH/DELETE` podczas pętli `full_matrix`, przywrócenie pierwotnego rozmiaru i motywu po pętli oraz zapis `guardian-<stageId>-<WxH>-<theme>.png` z czerwonymi/bursztynowymi ramkami i `guardian-report.json`.

- [ ] **Step 4: Run tests to verify they pass**

Run: `npm --prefix testlab test -w @testlab/playwright`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add testlab/workers/playwright/package.json testlab/workers/playwright/src/ testlab/workers/playwright/test/guardian-suite.test.ts
git diff --cached --name-only
git commit -m "feat(testlab-playwright): add 5-engine GuardianSuite(Page|Frame) with glass contrast sampler and PNG heatmaps"
```

---

### Task 7: Pomocniki wykonawcze etapów UI i deterministycznych barier OpenAPI v2 w `@testlab/playwright`

**Files:**
- Create: `testlab/workers/playwright/src/stages/locators.ts`
- Create: `testlab/workers/playwright/src/stages/barriers.ts`
- Create: `testlab/workers/playwright/src/stages/actions.ts`
- Modify: `testlab/workers/playwright/src/index.ts`
- Test: `testlab/workers/playwright/test/stage-runtime.test.ts`

**Interfaces:**
- Consumes: `SemanticTargetLocator`, `UiActionSpec`, `StageBarrierSpec`, `UiStageSpec` z Task 1; `FullmagControlRoomTestHooks` z Task 4.
- Produces:
  - `resolveSemanticLocator(root: Page | Frame, locator: SemanticTargetLocator): Locator` (obsługuje rangi 1–6 z §3.3, w tym odcięcie sufiksów skrótów klawiszowych na `menuitem` Radixa przez `new RegExp("^" + escapeRegExp(name))`)
  - `commitNumericDraftInput(root: Page | Frame, locator: SemanticTargetLocator, value: string, via?: "Enter" | "blur"): Promise<void>`
  - `commitInspectorStagedEdit(root: Page | Frame, applyLocator: SemanticTargetLocator, options?: { assertDomRootPreserved?: boolean }): Promise<void>`
  - `setCodeMirrorContent(root: Page | Frame, slotId: string, text: string): Promise<void>`
  - `pickViewport3D(root: Page | Frame, input: { uv: [number, number]; cameraPose?: Viewport3DCameraSnapshot; expectedSelectedNames?: string[] }): Promise<void>`
  - `waitForApiV2Barrier(root: Page | Frame, barrier: StageBarrierSpec, ctx: StageExecutionContext): Promise<void>`
  - `executeUiStage(root: Page | Frame, stage: UiStageSpec, ctx: StageExecutionContext): Promise<void>`

- [ ] **Step 1: Write the failing tests for Radix `menuitem` locator matching, Inspector DOM root identity invariant, and zero-`waitForTimeout` API v2 barriers**

```ts
// testlab/workers/playwright/test/stage-runtime.test.ts
import test from "node:test";
import assert from "node:assert/strict";
import { buildLocatorDescriptor } from "../dist/stages/locators.js";
import { verifyInspectorDomRootIdentity } from "../dist/stages/actions.js";
import { checkSceneRevisionBarrier } from "../dist/stages/barriers.js";

test("buildLocatorDescriptor strips trailing Radix keyboard shortcut noise on aria_role menuitem", () => {
  const desc = buildLocatorDescriptor({ strategy: "aria_role", role: "menuitem", name: "New Project" });
  assert.equal(desc.kind, "role");
  assert.ok((desc.namePattern as RegExp).test("New ProjectCtrl+Shift+N"));
  assert.equal((desc.namePattern as RegExp).test("Open ProjectCtrl+O"), false);
});

test("verifyInspectorDomRootIdentity fails closed when .fm-inspector remounts across staged Apply", () => {
  assert.throws(
    () => verifyInspectorDomRootIdentity("insp_token_before", "insp_token_after_remount"),
    /INSPECTOR_ROOT_REMOUNTED/,
  );
  assert.doesNotThrow(() => verifyInspectorDomRootIdentity("insp_token_1", "insp_token_1"));
});

test("checkSceneRevisionBarrier resolves only when observed scene_revision >= baseline + min_delta", () => {
  assert.equal(checkSceneRevisionBarrier({ baselineRevision: 4, observedRevision: 4, minDelta: 1 }), false);
  assert.equal(checkSceneRevisionBarrier({ baselineRevision: 4, observedRevision: 5, minDelta: 1 }), true);
});
```

- [ ] **Step 2: Run test to verify it fails**

Run: `npm --prefix testlab test -w @testlab/playwright`
Expected: FAIL (`Cannot find module '../src/stages/locators.js'`).

- [ ] **Step 3: Implement `locators.ts`, `actions.ts`, and `barriers.ts` without `waitForTimeout`**

Zaimplementuj wszystkie 6 barier z §3.4 (`scene_revision_advance`, `mesh_build_completed` odpytujące `GET /v2/sessions/current/meshing/builds/current` i `/latest-successful`, `simulation_run_completed` odpytujące `/simulation/commands/{id}` i `/simulation/runs/{run_id}` + kontrola pustego `/diagnostics/session-errors`, `field_revision_rendered` z `2 × requestAnimationFrame`, `workspace_state_settled`, `project_lifecycle_state` z odświeżeniem zakresu sesji na `GET /v2/sessions/current/status`). W `commitInspectorStagedEdit` oznacz korzeń `.fm-inspector` nietrwałym symbolem referencji JS przed kliknięciem `Apply` i zweryfikuj identyczność referencji po potwierdzeniu rewizji.

- [ ] **Step 4: Run tests to verify they pass**

Run: `npm --prefix testlab test -w @testlab/playwright`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add testlab/workers/playwright/src/stages/ testlab/workers/playwright/src/index.ts testlab/workers/playwright/test/stage-runtime.test.ts
git diff --cached --name-only
git commit -m "feat(testlab-playwright): add semantic locator ladder, Control Room widget helpers and API v2 revision barriers"
```

---

### Task 8: Jądro rejestratora `FullmagRecorderAgent`, `Stage 0 (Auto-Seed)` z eksportem `.fms` i zaufanym klikiem oraz `Model Drift Guard`

**Files:**
- Create: `testlab/workers/playwright/src/recorder/protocol.ts`
- Create: `testlab/workers/playwright/src/recorder/injectedAgent.ts`
- Create: `testlab/workers/playwright/src/recorder/sessionHost.ts`
- Modify: `testlab/workers/playwright/src/index.ts`
- Test: `testlab/workers/playwright/test/recorder-session-host.test.ts`

**Interfaces:**
- Consumes: typy `UiSeedSpec`, `UiStageSpec`, `UiActionSpec` z Task 1; haki `window.__FULLMAG_TEST_HOOKS__` z Task 4; trasy OpenAPI v2 (`GET /v2/sessions/current/model/script`, `GET /v2/sessions/current/model/scene`, `PUT /v2/sessions/current/model/scene`, `POST /v2/sessions/current/model/script/restore`, `POST /v2/sessions/current/persistence/exports`, `POST /v2/sessions/current/persistence/checkpoints`).
- Produces:
  - `RecorderWireEvent` / `RecorderWireCommand` (`RecorderWireProtocol.v1`)
  - `buildInjectedRecorderAgentScript(initialConfig: { sealModifier: "ctrl" | "alt"; backgroundTracking: "track" | "ignore_explore" }): string`
  - `FullmagRecorderSessionHost` zarządzający:
    - `captureStage0AutoSeed()` (4 przypadki z §3.2.A: `python_script`, `fms_archive` z `restore_mode: "resume"` przy obecności siatki/wyników, `empty_workspace`, brudny `staged` Inspector) + emisją zaufanego kliku `dispatchTrustedStage1ReplayClick(x, y)` z `modifiers: 0` i jednorazowym przepuszczeniem `window.__FMV_PASSTHROUGH_NEXT_TRUSTED_POINTER__ = true` *(Review Focus #1)*,
    - koalescencją bufora `pendingSetupActions[]` (`NumericDraftInput`, CodeMirror 6, Radix, WebGL `uv`),
    - `ModelDriftGuard` przy `backgroundTracking === "ignore_explore"` (`adoptDriftIntoSetupActions()` vs `revertSessionDriftToSnapshot()`).

- [ ] **Step 1: Write the failing test covering pre-solved Phase 0 `.fms` export + trusted `modifiers: 0` pointer replay without Stage 2 recursion (RF-1) and `ModelDriftGuard` revert**

```ts
// testlab/workers/playwright/test/recorder-session-host.test.ts
import test from "node:test";
import assert from "node:assert/strict";
import { FullmagRecorderSessionHost, coalesceSetupActions } from "../dist/recorder/sessionHost.js";

test("first Ctrl+Click on pre-solved session exports auto_seed.fms (resume) and replays one trusted click with modifiers=0 (RF-1)", async () => {
  const trustedClicks: Array<{ x: number; y: number; modifiers: number }> = [];
  let passthroughArmed = false;

  const host = new FullmagRecorderSessionHost({
    apiClient: {
      getCurrentSession: async () => ({ session_id: "s1", current: true }),
      getLatestSuccessfulMeshBuild: async () => ({ build_id: "mesh_7", status: "completed" }),
      getCurrentRun: async () => ({ run_id: "run_3", status: "completed" }),
      exportSessionFmsBase64: async () => Buffer.from("PK\x03\x04mock-fms").toString("base64"),
      getModelScript: async () => "import fullmag as fm\n",
      getWorkspaceBundle: async () => ({ layout: {}, ribbon: {}, selection: {}, visualization: {} }),
    },
    armOneShotTrustedPointerPassthrough: async () => {
      passthroughArmed = true;
    },
    dispatchTrustedClick: async (x, y, modifiers) => {
      assert.equal(passthroughArmed, true, "Passthrough flag must be armed before trusted click");
      trustedClicks.push({ x, y, modifiers });
      passthroughArmed = false;
    },
  });

  await host.handleCapturedSealPointerDown({
    clientX: 612,
    clientY: 288,
    sealModifier: "ctrl",
    inspectorDirtyDraftActions: [],
    target: { strategy: "scoped_testid", testid: "analysis-slice-select" },
  });

  assert.equal(host.getAutoSeed()?.kind, "fms_archive");
  assert.equal((host.getAutoSeed() as any).restore_mode, "resume");
  assert.deepEqual(trustedClicks, [{ x: 612, y: 288, modifiers: 0 }]);
  assert.equal(host.getStages().length, 1);
});

test("coalesceSetupActions collapses consecutive NumericDraftInput edits into one numeric_commit", () => {
  const target = { strategy: "form_label" as const, scope: "#fm-inspector", label: "Ms" };
  const out = coalesceSetupActions([
    { kind: "numeric_draft_typing", target, partial: "8" },
    { kind: "numeric_draft_typing", target, partial: "860e3" },
    { kind: "numeric_commit", target, value: "860e3", commit_via: "Enter" },
  ] as any);
  assert.equal(out.length, 1);
  assert.equal(out[0].kind, "numeric_commit");
  assert.equal((out[0] as any).value, "860e3");
});

test("ModelDriftGuard snapshot restores paired scene+script and stops stray run on revert", async () => {
  const calls: string[] = [];
  const host = new FullmagRecorderSessionHost({
    apiClient: {
      getModelScene: async () => ({ revision: 3, objects: [] }),
      getModelScript: async () => "study = fm.study()\n",
      stopActiveRunIfAny: async () => { calls.push("stop_run"); },
      restorePairedSceneAndScript: async (scene, script) => { calls.push(`restore:${scene.revision}:${script.trim()}`); },
    } as any,
    armOneShotTrustedPointerPassthrough: async () => {},
    dispatchTrustedClick: async () => {},
  });

  await host.setBackgroundTracking("ignore_explore");
  await host.notifyObservedSceneRevision(4);
  assert.equal(host.hasUnresolvedExplorationDrift(), true);
  await host.revertSessionDriftToSnapshot();
  assert.deepEqual(calls, ["stop_run", "restore:3:study = fm.study()"]);
  assert.equal(host.hasUnresolvedExplorationDrift(), false);
});
```

- [ ] **Step 2: Run test to verify it fails**

Run: `npm --prefix testlab test -w @testlab/playwright`
Expected: FAIL (`Cannot find module '../src/recorder/sessionHost.js'`).

- [ ] **Step 3: Implement `protocol.ts`, `injectedAgent.ts`, and `sessionHost.ts`**

Zaimplementuj nasłuchiwacz fazy `capture` w `injectedAgent.ts` (przechwytujący `Ctrl+Click` / `Cmd+Click` lub przełączony `Alt+Click`, blokujący natywne otwarcie `<a href>` w nowej karcie oraz przepuszczający pojedyncze zaufane zdarzenie oznaczone `__FMV_PASSTHROUGH_NEXT_TRUSTED_POINTER__`), logikę 4 przypadków `captureStage0AutoSeed()`, koalescencję `NumericDraftInput` / CodeMirror 6 / WebGL `uv`, przełącznik `[+ Zamknij etap teraz]` oraz `ModelDriftGuard`.

- [ ] **Step 4: Run tests to verify they pass**

Run: `npm --prefix testlab test -w @testlab/playwright`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add testlab/workers/playwright/src/recorder/ testlab/workers/playwright/src/index.ts testlab/workers/playwright/test/recorder-session-host.test.ts
git diff --cached --name-only
git commit -m "feat(testlab-recorder): implement FullmagRecorderAgent, Stage 0 Auto-Seed (.py/.fms), trusted click replay and ModelDriftGuard"
```

---

### Task 9: Deterministyczny kompilator `compileUiStagesToPlaywrightSpec()` z zachowaniem bloków `// @testlab-custom-start`

**Files:**
- Create: `testlab/workers/playwright/src/stages/compiler.ts`
- Modify: `testlab/workers/playwright/src/index.ts`
- Test: `testlab/workers/playwright/test/stage-compiler.test.ts`

**Interfaces:**
- Consumes: `ScenarioManifestV1` (`ui_stages[]`, `ui_guardian_policy`, `ui_seed`) z Task 1; funkcje runtime z Task 6 i Task 7.
- Produces:
  - `extractCustomSpecBlocks(specSource: string): Map<string, string>`
  - `compileUiStagesToPlaywrightSpec(manifest: ScenarioManifestV1, existingSpecSource?: string, options?: { allowDropCustomBlocks?: boolean }): { specSource: string; preservedBlockIds: string[] }` *(Review Focus #3)*

- [ ] **Step 1: Write the failing tests for deterministic output, zero `waitForTimeout`, custom block preservation, and `CUSTOM_BLOCK_ORPHANED` protection (RF-3)**

```ts
// testlab/workers/playwright/test/stage-compiler.test.ts
import test from "node:test";
import assert from "node:assert/strict";
import { compileUiStagesToPlaywrightSpec } from "../dist/stages/compiler.js";

const baseManifest: any = {
  schema_version: "testlab/v1",
  scenario_id: "cr-inspector",
  title: "CR Inspector",
  goal: "Test Inspector Ms apply",
  mode: "ui",
  ui_scope: "interface_only",
  ui_stages: [
    {
      stage_id: "stage_1",
      title: "Select object",
      setup_actions: [],
      seal_action: { kind: "click", target: { strategy: "scene_node", label: "Box 1", node_kind: "object" } },
      barriers: [{ kind: "workspace_state_settled" }],
      assertions: [],
      guardian_checkpoint: "quick",
    },
    {
      stage_id: "stage_2",
      title: "Apply Ms",
      setup_actions: [],
      seal_action: { kind: "inspector_apply", target: { strategy: "scoped_testid", scope: "#fm-inspector", testid: "apply" } },
      barriers: [{ kind: "scene_revision_advance", min_delta: 1 }],
      assertions: [],
      guardian_checkpoint: "full_matrix",
    },
  ],
};

test("compiler emits byte-deterministic TypeScript without waitForTimeout and preserves @testlab-custom blocks (RF-3)", () => {
  const first = compileUiStagesToPlaywrightSpec(baseManifest);
  const second = compileUiStagesToPlaywrightSpec(baseManifest);
  assert.equal(first.specSource, second.specSource);
  assert.equal(first.specSource.includes("waitForTimeout"), false);

  const editedWithCustom = first.specSource.replace(
    "// @testlab-custom-start:stage_2\n    // @testlab-custom-end:stage_2",
    "// @testlab-custom-start:stage_2\n    await expect(page.getByTestId('ms-readout')).toHaveText('860 kA/m');\n    // @testlab-custom-end:stage_2",
  );

  const recompiled = compileUiStagesToPlaywrightSpec(baseManifest, editedWithCustom);
  assert.ok(recompiled.specSource.includes("toHaveText('860 kA/m')"));
  assert.deepEqual(recompiled.preservedBlockIds, ["stage_2"]);

  // Removing stage_2 without allowDropCustomBlocks must fail closed!
  const trimmedManifest = { ...baseManifest, ui_stages: [baseManifest.ui_stages[0]] };
  assert.throws(
    () => compileUiStagesToPlaywrightSpec(trimmedManifest, recompiled.specSource),
    /CUSTOM_BLOCK_ORPHANED:stage_2/,
  );
});
```

- [ ] **Step 2: Run test to verify it fails**

Run: `npm --prefix testlab test -w @testlab/playwright`
Expected: FAIL (`Cannot find module '../src/stages/compiler.js'`).

- [ ] **Step 3: Implement `compiler.ts`**

Generuj czysty moduł `@playwright/test` wywołujący `executeUiStage(page, stage, ctx)` oraz `GuardianSuite.run(page, ...)` dla każdego etapu w `test.step(...)`, z parą znaczników `// @testlab-custom-start:<stage_id>` i `// @testlab-custom-end:<stage_id>` na końcu każdego kroku oraz blokami `preamble` i `epilogue`. Przy wykryciu niepustego bloku dla usuniętego `stage_id` rzuć błąd `CUSTOM_BLOCK_ORPHANED:<stage_id>`, chyba że `options?.allowDropCustomBlocks === true`.

- [ ] **Step 4: Run tests to verify they pass**

Run: `npm --prefix testlab test -w @testlab/playwright`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add testlab/workers/playwright/src/stages/compiler.ts testlab/workers/playwright/src/index.ts testlab/workers/playwright/test/stage-compiler.test.ts
git diff --cached --name-only
git commit -m "feat(testlab-playwright): add deterministic ui_stages->Playwright compiler with custom block preservation"
```

---

### Task 10: Transport Mode B (Outbound WSS Relay `runner-ui` ↔ Hub) oraz `UI Stage Studio` i `<StageRecorderRail>` w Portalu (`B-03`)

**Files:**
- Create: `testlab/portal/api/src/ui-recorder-relay.ts`
- Create: `testlab/workers/ui/src/recorder-worker.ts`
- Create: `testlab/portal/web/src/components/StageRecorderRail.tsx`
- Create: `testlab/portal/web/src/components/RemoteRecorderCanvas.tsx`
- Create: `testlab/portal/web/src/components/UiStageStudioTab.tsx`
- Modify: `testlab/portal/api/src/server.ts`
- Modify: `testlab/portal/web/package.json` (dodanie `@codemirror/lang-javascript`)
- Modify: `testlab/portal/web/src/editor/cmLanguages.ts:1-20, 245-260`
- Modify: `testlab/portal/web/src/components/FullmagCodeEditor.tsx:155-170`
- Modify: `testlab/portal/web/src/components/ScenarioCard.tsx:740-755, 895-925`
- Test: `testlab/portal/api/test/ui-recorder-relay.test.ts`
- Test: `testlab/portal/web/test/uiStageStudio.test.ts`

**Interfaces:**
- Consumes: tabelę `ui_recorder_sessions` i `resource_reservations` z planu Hub/Infra (`2026-12-12-fullmagvalid-hub-infra-and-ops-plan.md`); `FullmagRecorderSessionHost` z Task 8; `compileUiStagesToPlaywrightSpec` z Task 9.
- Produces:
  - Endpointy Huba: `POST /api/ui-recorder/sessions`, `GET /api/ui-recorder/sessions/:id`, `POST /api/ui-recorder/sessions/:id/save-version`, `POST /api/workers/ui-recorder/claim`, oraz sparowany mostek `WSS /api/workers/ui-recorder/sessions/:id/tunnel` (`Bearer fmv_...`, zakres `worker:ui`) ↔ `WSS /api/ui-recorder/sessions/:id/client` (`__Host-fmv_session`, kontrola `owner_user_id` i `1` niepotwierdzona klatka JPEG w locie)
  - `<StageRecorderRail />` (współdzielony przez Mode B w portalu oraz powłokę Mode A: status `Stage 0 Auto-Seed`, lista etapów, przełączniki `[Ctrl+Klik | Alt+Klik]` i `[Tło: Śledź | Eksploracja (ignoruj)]`, przycisk `[+ Zamknij etap teraz]`, alert `ModelDriftGuard` i podgląd werdyktu `GuardianSuite`)
  - `<UiStageStudioTab />` dla wszystkich scenariuszy `mode === "ui"` (ukrywający kontrolki `.mx3` i tabelę `numeric.close`, udostępniający edytor `scenario.spec.ts` z kolorowaniem **TypeScript** bez podpowiedzi Pythona `fm.*`, podgląd mapy ciepła PNG i przyciski startu Mode B / Mode A — zamyka **`B-03`**)

- [ ] **Step 1: Write the failing tests for NAT-safe outbound WSS relay pairing/backpressure and TypeScript language mode separation (`B-03`)**

```ts
// testlab/portal/api/test/ui-recorder-relay.test.ts
import test from "node:test";
import assert from "node:assert/strict";
import { UiRecorderRelayHub } from "../dist/ui-recorder-relay.js";

test("UiRecorderRelayHub pairs worker outbound tunnel with owner client and drops intermediate screencast frames until ACK", () => {
  const relay = new UiRecorderRelayHub();
  const clientReceived: string[] = [];
  relay.registerSession({ recorderSessionId: "rec_1", ownerUserId: "usr_alice" });
  relay.attachClient("rec_1", "usr_alice", (msg) => clientReceived.push(msg));
  assert.throws(() => relay.attachClient("rec_1", "usr_mallory", () => {}), /FORBIDDEN_RECORDER_OWNER/);

  relay.attachWorkerTunnel("rec_1", () => {});
  relay.forwardWorkerFrame("rec_1", "frame_1");
  relay.forwardWorkerFrame("rec_1", "frame_2_dropped_while_1_unacked");
  relay.forwardWorkerFrame("rec_1", "frame_3_latest_queued");
  assert.deepEqual(clientReceived, ["frame_1"]);

  relay.ackClientFrame("rec_1");
  assert.deepEqual(clientReceived, ["frame_1", "frame_3_latest_queued"]);
});
```

```ts
// testlab/portal/web/test/uiStageStudio.test.ts
import test from "node:test";
import assert from "node:assert/strict";
import { detectEditorLanguageForPath, shouldEnableFullmagPythonDsl } from "../src/editor/cmLanguages.ts";

test("cmLanguages selects typescript for .spec.ts/.ts and disables Python fm.* DSL completions (B-03)", () => {
  assert.equal(detectEditorLanguageForPath("scenario.spec.ts"), "typescript");
  assert.equal(shouldEnableFullmagPythonDsl("scenario.spec.ts"), false);
  assert.equal(detectEditorLanguageForPath("scenario.py"), "python");
  assert.equal(shouldEnableFullmagPythonDsl("scenario.py"), true);
});
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `npm --prefix testlab run test:api && npm --prefix testlab run test:web`
Expected: FAIL (`Cannot find module '../src/ui-recorder-relay.js'`, `detectEditorLanguageForPath is not exported`).

- [ ] **Step 3: Implement `UiRecorderRelayHub`, `recorder-worker.ts`, TypeScript CodeMirror support, `<StageRecorderRail>`, `<RemoteRecorderCanvas>`, and `<UiStageStudioTab>`**

1. W `ui-recorder-relay.ts` i `server.ts` podepnij rezerwację zasobu `browser_session` (+ wyłączność `gpu_uuid` przy `webgl_profile === "nvidia_egl"`, `idle_timeout = 15 min`), upgrade WebSocket z weryfikacją nagłówków `Sec-Fetch-Site` / ciasteczka `__Host-fmv_session` dla klienta oraz `Bearer fmv_...` (`worker:ui`) dla tunelu z `runner-ui`. W `workers/ui/src/recorder-worker.ts` obsłuż CDP `Page.startScreencast` (`format: "jpeg", quality: 82`) oraz przekazywanie `Input.dispatchMouseEvent` / `Input.dispatchKeyEvent` z maską `Alt=1, Ctrl=2, Meta=4, Shift=8`.
2. W `portal/web/` dodaj `@codemirror/lang-javascript` (`javascript({ typescript: true })`), wyłącz `createFullmagDslExtension()` poza plikami `.py`, zamontuj `<UiStageStudioTab />` w `ScenarioCard.tsx` dla `scenario.mode === "ui"` oraz komponenty `<StageRecorderRail />` i `<RemoteRecorderCanvas />` (wywołujący `preventDefault()` na kliknięciach z modyfikatorami w obrębie strumienia).

- [ ] **Step 4: Run tests to verify they pass**

Run: `npm --prefix testlab run test:api && npm --prefix testlab run test:web`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add testlab/portal/api/src/ui-recorder-relay.ts testlab/portal/api/src/server.ts testlab/portal/api/test/ui-recorder-relay.test.ts testlab/workers/ui/src/recorder-worker.ts testlab/portal/web/package.json testlab/portal/web/src/editor/cmLanguages.ts testlab/portal/web/src/components/FullmagCodeEditor.tsx testlab/portal/web/src/components/StageRecorderRail.tsx testlab/portal/web/src/components/RemoteRecorderCanvas.tsx testlab/portal/web/src/components/UiStageStudioTab.tsx testlab/portal/web/src/components/ScenarioCard.tsx testlab/portal/web/test/uiStageStudio.test.ts
git diff --cached --name-only
git commit -m "feat(testlab-ui-studio): add Mode B outbound WSS recorder relay, StageRecorderRail and TypeScript UI Stage Studio"
```

---

### Task 11: Narzędzie `@testlab/cli` v4 (`Bearer fmv_...`, pełny `pull`/`publish` oraz Mode A `testlab ui record` z Same-Origin Loopback Multiplexer)

**Files:**
- Create: `testlab/authoring/cli/src/auth-client.ts`
- Create: `testlab/authoring/cli/src/mode-a-multiplexer.ts`
- Create: `testlab/authoring/cli/src/ui-record.ts`
- Modify: `testlab/authoring/cli/src/cli.ts`
- Modify: `testlab/authoring/cli/src/validate.ts`
- Modify: `testlab/authoring/cli/src/publish.ts`
- Modify: `testlab/authoring/templates/ui/scenario.yaml`
- Test: `testlab/authoring/cli/test/cli-v4-and-multiplexer.test.ts`

**Interfaces:**
- Consumes: `validateScenarioManifest` z Task 1; `FullmagRecorderSessionHost` z Task 8; `compileUiStagesToPlaywrightSpec` z Task 9.
- Produces:
  - `createAuthenticatedHubClient(options: { hubUrl: string; token?: string }): HubApiClient` (odczytujący `--token` lub `process.env.FMV_TOKEN` i wysyłający `Authorization: Bearer fmv_...`)
  - `pullScenarioPackage(client: HubApiClient, scenarioId: string, outDir: string): Promise<void>` (pobierający kompletne drzewo `GET /api/versions/:id/files` bez nadpisywania plików pustym stubem!)
  - `startModeALoopbackMultiplexer(options: { targetOrigin: string; recorderHtml: string }): Promise<{ origin: string; close: () => Promise<void> }>` (serwujący `/__fmv_recorder__` oraz reverse-proxy `/`, `/_next/*`, `/v2/*`, WS z jednego originu `'self'`, spełniając `CSP: frame-ancestors 'self'`)
  - Komendy CLI: `testlab pull <id>`, `testlab publish <dir>`, `testlab ui compile <dir>`, `testlab ui record <id> [--target-url <url>] [--offline-dir <dir>]`

- [ ] **Step 1: Write the failing tests for Bearer header injection, non-destructive `pull`, and Same-Origin Loopback Multiplexer framing under `CSP: frame-ancestors 'self'`**

```ts
// testlab/authoring/cli/test/cli-v4-and-multiplexer.test.ts
import test from "node:test";
import assert from "node:assert/strict";
import http from "node:http";
import { mkdtempSync, readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { createAuthenticatedHubClient, pullScenarioPackage } from "../dist/auth-client.js";
import { startModeALoopbackMultiplexer } from "../dist/mode-a-multiplexer.js";

test("HubApiClient sends Authorization Bearer fmv_ token and pullScenarioPackage writes real package files", async () => {
  let seenAuth = "";
  const srv = http.createServer((req, res) => {
    seenAuth = req.headers.authorization ?? "";
    if (req.url === "/api/scenarios/cr-smoke") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify({ scenario_id: "cr-smoke", latest_version_id: "ver_9" }));
      return;
    }
    if (req.url === "/api/versions/ver_9/files") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify({
        files: {
          "scenario.yaml": "schema_version: testlab/v1\nid: cr-smoke\nname: Smoke\nmode: ui\nui_scope: interface_only\n",
          "scenario.spec.ts": "import { test } from '@playwright/test';\ntest('real code', async () => {});\n",
        },
      }));
      return;
    }
    res.writeHead(404).end();
  });
  await new Promise<void>((r) => srv.listen(0, "127.0.0.1", r));
  const hubUrl = `http://127.0.0.1:${(srv.address() as any).port}`;
  try {
    const outDir = mkdtempSync(path.join(tmpdir(), "fmv-pull-"));
    const client = createAuthenticatedHubClient({ hubUrl, token: "fmv_test_secret_123" });
    await pullScenarioPackage(client, "cr-smoke", outDir);
    assert.equal(seenAuth, "Bearer fmv_test_secret_123");
    assert.ok(readFileSync(path.join(outDir, "scenario.spec.ts"), "utf8").includes("real code"));
  } finally {
    srv.close();
  }
});

test("startModeALoopbackMultiplexer serves /__fmv_recorder__ and proxies /workspace from identical origin", async () => {
  const upstream = http.createServer((req, res) => {
    res.writeHead(200, {
      "content-type": "text/html",
      "content-security-policy": "default-src 'self'; frame-ancestors 'self'",
    });
    res.end(`<html><body>ControlRoom:${req.url}</body></html>`);
  });
  await new Promise<void>((r) => upstream.listen(0, "127.0.0.1", r));
  const targetOrigin = `http://127.0.0.1:${(upstream.address() as any).port}`;
  const mux = await startModeALoopbackMultiplexer({
    targetOrigin,
    recorderHtml: "<html><body><iframe id='fmv-target-frame' src='/workspace'></iframe></body></html>",
  });
  try {
    const shellRes = await fetch(`${mux.origin}/__fmv_recorder__`);
    const proxiedRes = await fetch(`${mux.origin}/workspace`);
    assert.equal(shellRes.status, 200);
    assert.equal(proxiedRes.status, 200);
    assert.ok((await proxiedRes.text()).includes("ControlRoom:/workspace"));
    assert.equal(proxiedRes.headers.get("content-security-policy"), "default-src 'self'; frame-ancestors 'self'");
  } finally {
    await mux.close();
    upstream.close();
  }
});
```

- [ ] **Step 2: Run test to verify it fails**

Run: `npm --prefix testlab run test:cli`
Expected: FAIL (`Cannot find module '../src/auth-client.js'`).

- [ ] **Step 3: Implement `auth-client.ts`, `mode-a-multiplexer.ts`, `ui-record.ts`, and v4 CLI commands**

Zastąp ręczny okrojony walidator v1 w `authoring/cli/src/validate.ts` bezpośrednim wywołaniem `validateScenarioManifest` z `@testlab/contracts` (wspierając `reference.mx3`, `observables.py`, `variants/*.py`, `ui_stages[]`, `ui_seed` i `field3d.close`), zachowaj wszystkie pliki pakietu w `publish.ts`, dodaj uwierzytelnianie `Bearer fmv_...` oraz uruchomienie lokalnego okna Chromium `1760×900` (`1440×900` `<iframe>` + `320 px` `<StageRecorderRail>`) przez multiplekser `127.0.0.1`.

- [ ] **Step 4: Run tests to verify they pass**

Run: `npm --prefix testlab run test:cli`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add testlab/authoring/cli/src/ testlab/authoring/cli/test/cli-v4-and-multiplexer.test.ts testlab/authoring/templates/ui/scenario.yaml
git diff --cached --name-only
git commit -m "feat(testlab-cli): upgrade CLI to v4 Bearer auth, full package pull and Mode A same-origin UI recorder"
```

---

### Task 12: Kanoniczne pakiety bramek Git `fullmag-control-room-smoke` (`pr_gate`) i `control-room-workspace-e2e` (`release_gate`) w `repo-suites.json`

**Files:**
- Create: `testlab/adapters/fullmag-scenarios/fullmag-control-room-smoke/fixtures/auto_seed.py`
- Create: `testlab/adapters/fullmag-scenarios/control-room-workspace-e2e/scenario.yaml`
- Create: `testlab/adapters/fullmag-scenarios/control-room-workspace-e2e/scenario.spec.ts`
- Create: `testlab/adapters/fullmag-scenarios/control-room-workspace-e2e/fixtures/auto_seed.py`
- Modify: `testlab/adapters/fullmag-scenarios/fullmag-control-room-smoke/scenario.yaml`
- Modify: `testlab/adapters/fullmag-scenarios/fullmag-control-room-smoke/scenario.spec.ts`
- Modify: `testlab/catalog/repo-suites.json:284-321`
- Test: `testlab/portal/api/test/catalog-ui-smoke-contract.test.ts`

**Interfaces:**
- Consumes: `validateUiStagesManifest` z Task 1; `compileUiStagesToPlaywrightSpec` z Task 9; `GuardianSuite` z Task 6; blokadę kwalifikacji pustych atrap katalogowych `syncDeclarativeCatalog` / `verifyCatalogEntryFiles` ze sąsiedniego planu `docs/superpowers/plans/2026-12-12-fullmagvalid-physics-and-4lane-validators-plan.md` (`Task 10`).
- Produces:
  - Dwa wykonywalne pakiety UI w `testlab/catalog/repo-suites.json` (zastępujące martwą zaślepkę `control-room-workspace-smoke` bez plików):
    1. `fullmag-control-room-smoke` (`ui_scope: "interface_only"`, `purposes: ["smoke", "pr_gate", "regression"]`) — szybki dymny przebieg powłoki, palety komend i WebGL2 z `GuardianSuite`.
    2. `control-room-workspace-e2e` (`ui_scope: "interface_and_solver"`, `purposes: ["regression", "release_gate"]`) — pełny wieloetapowy przebieg z `fixtures/auto_seed.py`, edycją `staged` w Inspectorze (weryfikującą stabilność korzenia DOM `.fm-inspector`), budową siatki, uruchomieniem solvera i `GuardianSuite` `full_matrix`.

- [ ] **Step 1: Write the failing catalog contract test verifying zero UI stubs and byte-sync between `ui_stages[]` and `scenario.spec.ts`**

```ts
// testlab/portal/api/test/catalog-ui-smoke-contract.test.ts
import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync, existsSync } from "node:fs";
import YAML from "yaml";
import { validateUiStagesManifest } from "@testlab/contracts";
import { compileUiStagesToPlaywrightSpec } from "@testlab/playwright";

test("every mode='ui' entry in repo-suites.json has real scenario.yaml, compiled scenario.spec.ts, and valid ui_stages", () => {
  const repoSuitesPath = new URL("../../../catalog/repo-suites.json", import.meta.url);
  const catalog = JSON.parse(readFileSync(repoSuitesPath, "utf8"));
  const uiEntries = catalog.scenarios.filter((s: any) => s.mode === "ui");
  assert.ok(uiEntries.length >= 2);

  for (const entry of uiEntries) {
    const dir = new URL(`../../../adapters/fullmag-scenarios/${entry.scenario_id}/`, import.meta.url);
    assert.equal(existsSync(new URL("scenario.yaml", dir)), true, `Missing scenario.yaml for ${entry.scenario_id}`);
    assert.equal(existsSync(new URL("scenario.spec.ts", dir)), true, `Missing scenario.spec.ts for ${entry.scenario_id}`);

    const manifest = YAML.parse(readFileSync(new URL("scenario.yaml", dir), "utf8"));
    const validation = validateUiStagesManifest(manifest);
    assert.equal(validation.ok, true, JSON.stringify(validation.errors));

    const existingSpec = readFileSync(new URL("scenario.spec.ts", dir), "utf8");
    const compiled = compileUiStagesToPlaywrightSpec(manifest, existingSpec);
    assert.equal(existingSpec, compiled.specSource, `scenario.spec.ts is out of sync with ui_stages[] for ${entry.scenario_id}`);
  }
});
```

- [ ] **Step 2: Run test to verify it fails**

Run: `npm --prefix testlab run test:api`
Expected: FAIL (`Missing scenario.yaml for control-room-workspace-smoke`).

- [ ] **Step 3: Replace `control-room-workspace-smoke` stub with executable `fullmag-control-room-smoke` and `control-room-workspace-e2e` v4 packages**

W `testlab/catalog/repo-suites.json:284-321` zastąp bezplikowy wpis `control-room-workspace-smoke` dwoma kompletnymi wpisami `fullmag-control-room-smoke` (`pr_gate`) oraz `control-room-workspace-e2e` (`release_gate`), dodaj deterministyczne `fixtures/auto_seed.py`, uzupełnij `ui_seed`, `ui_guardian_policy` i `ui_stages[]` w obu `scenario.yaml` oraz wygeneruj odpowiadające im pliki `scenario.spec.ts` przez `compileUiStagesToPlaywrightSpec`.

- [ ] **Step 4: Run full workspace verification (`typecheck`, `test`, and Docker portal test target)**

Run: `npm --prefix testlab run typecheck && npm --prefix testlab test && npm --prefix testlab test -w @testlab/playwright && npm --prefix testlab test -w @testlab/worker-ui`
Expected: PASS na wszystkich pakietach workspace'u `testlab/`.

- [ ] **Step 5: Commit**

```bash
git add testlab/catalog/repo-suites.json testlab/adapters/fullmag-scenarios/fullmag-control-room-smoke/ testlab/adapters/fullmag-scenarios/control-room-workspace-e2e/ testlab/portal/api/test/catalog-ui-smoke-contract.test.ts
git diff --cached --name-only
git commit -m "feat(testlab-catalog): wire executable v4 fullmag-control-room-smoke UI stages and Guardian matrix into repo-suites"
```

---

## Self-Review Checklist (`writing-plans` Verification)

1. **Pokrycie specyfikacji (100%):**
   - Spec `§2.4–2.6` (seedowanie `empty_workspace`/`python_script`/`fms_archive`, `SessionScopeTracker` na `GET /v2/sessions/current/status`, ochrona sesji dewelopera, Playwright `1.65.2` z `init: true` i `shm_size: "2gb"`, `swiftshader` vs `nvidia_egl`, 5-Gate Readiness, `FullmagV2UiTargetObserverAdapter`) → **Task 5**.
   - Spec `§3.1–3.5` (Mode A Same-Origin Loopback Multiplexer dla `CSP: frame-ancestors 'self'`, Mode B Outbound WSS Relay z `runner-ui` za NAT + rezerwacja GPU, `FullmagRecorderAgent`, `Stage 0 Auto-Seed` `.py`/`.fms` + zaufany klik `modifiers: 0`, `[Ctrl+Klik | Alt+Klik]`, `[Tło: Śledź | Eksploracja]` + `ModelDriftGuard`, `NumericDraftInput`/CodeMirror 6/WebGL `uv`, 6 barier API v2 bez `waitForTimeout`, kompilator z `@testlab-custom-start`, `window.__FULLMAG_TEST_HOOKS__`) → **Task 1, Task 4, Task 7, Task 8, Task 9, Task 10, Task 11**.
   - Spec `§4.1–4.3` (5 silników `GuardianSuite(Page | Frame)`, sampler luminancji `p10/p90` na `.fm-glass` nad WebGL, biała lista spoczynkowych `404` Control Room, mapy ciepła PNG, `visual_hygiene: "clean" | "warning" | "failed"`) → **Task 1, Task 6**.
   - Spec `§6.5.4`, `§6.3.2` oraz `§6.6` (wszystkie pozycje `B-01..B-12`, `M-01..M-07`, `P-01..04` z audytu UI/UX, `@testlab/cli` v4 z `Bearer fmv_...`, pakiet `fullmag-control-room-smoke` w `repo-suites.json`) → **Task 2, Task 3, Task 10, Task 11, Task 12**.
2. **Jednoznaczność kroków (`Step Scan`):** żaden krok nie zawiera ogólników typu `TBD` / `handle edge cases`; każdy krok testowy zawiera konkretne asercje z wartościami ze specyfikacji, a każdy krok implementacyjny podaje dokładne ścieżki plików, sygnatury i progi.
3. **Spójność typów i nazw między zadaniami (`Type Consistency`):** nazwy `ScenarioManifestV1`, `UiSeedSpec`, `UiStageSpec`, `SemanticTargetLocator`, `StageBarrierSpec`, `UiGuardianPolicy`, `VisualHygieneVerdict` (`VisualHygieneStatus`), `validateUiStagesManifest`, `composeUiAttemptVerdict`, `SessionScopeTracker`, `FullmagV2UiTargetObserverAdapter`, `GuardianSuite.run(target: Page | Frame, ...)`, `executeUiStage`, `FullmagRecorderSessionHost`, `compileUiStagesToPlaywrightSpec` oraz kolumny migracji `012` i `listRunsPage` są identyczne we wszystkich zadaniach `Task 1..12` oraz spójne z planami sąsiednimi.
4. **Przypięcie wszystkich 5 punktów `Review Focus`:** RF-1 → `Task 8`, RF-2 → `Task 5`, RF-3 → `Task 9`, RF-4 → `Task 6`, RF-5 → `Task 2` & `Task 3`.
5. **Proporcja i higiena ścieżek (`Proportion & Path Hygiene`):** dokument używa zwięzłych sygnatur i testów zamiast rozwlekłych transkrypcji kodu, zachowuje polską narrację i angielskie identyfikatory (`AGENTS.md`), zawiera wyłącznie czyste ścieżki względne względem korzenia repozytorium Git (zero zewnętrznych ścieżek bezwzględnych), a główny checkout repozytorium pozostaje w 100% nienaruszony.
