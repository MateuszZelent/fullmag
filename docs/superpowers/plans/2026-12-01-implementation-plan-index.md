# Plan Wdrożenia (Indeks): Przepisanie `script_builder`, Edytor Pythona, Split-Screen, Dynamiczny Inspektor i Chirurgiczna Synchronizacja

> **For agentic workers:** REQUIRED SUB-SKILL: Use `superpowers:subagent-driven-development` (recommended) or `superpowers:executing-plans` (lub zespół `/swarm` po wyjściu z trybu planowania) wewnątrz izolowanego worktree (`using-git-worktrees`) i przypisanej mu grupy Docker Compose (`fullmag-worktree-<worktree_id>`).

**Spec:** [2026-12-01-python-editor-surgical-sync-design.md](../specs/2026-12-01-python-editor-surgical-sync-design.md)  
**Makieta UI:** `python-editor-mockup.html` *(artefakt sesji projektowej)*

---

## 1. Podział na 4 niezależnie testowalne i dostarczalne podplany

Zgodnie ze `Scope Check` z `superpowers:writing-plans` całość rozbiliśmy na 4 spójne podsystemy — każdy z nich kończy się działającym, w pełni zweryfikowanym oprogramowaniem i czystą granicą interfejsów:

| Podplan | Zakres i rezultat | Zależności | Liczba zadań | Artefakt |
|---|---|---|---:|---|
| **Plan A** (Faza 0) | `ADR 0091` (aktualizacja `ADR 0001`), 6 specyfikacji oraz **uogólniony, bezremountowy Split-Screen środka** (`Single / Kolumny / Góra-Dół / Swap`, `Alt+Click`, trwałość w `controlRoomUiState.ts`, 0 remountów WebGL) | brak (można zacząć równolegle z Planem B!) | 5 | [Plan A](./2026-12-01-plan-a-contracts-and-split-screen.md) |
| **Plan B** (Faza 1) | **Czyste przepisanie 16 513-liniowego `script_builder.py` → 15-modułowy pakiet `script_builder/`** (`AuthoringDoc`, `StatementIR` dla 100% domen, `scoped_world_state` + bez-`exec()`owy `direct_problem.py`, usunięcie 2 533 linii bootstrap renderera, `helper.py render-domain-fragment`) | brak (równoległy z Planem A!) | 7 | [Plan B](./2026-12-01-plan-b-script-builder-rewrite.md) |
| **Plan C** (Faza 2) | **Silnik backendowy i introspection:** `dsl_schema.v1` + strażnik CI, podwójna proweniencja `sys._getframe` (ze `scope` i `end_lineno`), nowy crate **`crates/fullmag-script-cst`** (`tree-sitter-python` + Opcja A + 100% domen przez `render-domain-fragment` + 10-powierzchniowe usuwanie + `rebase_check`), `fullmag-api` (bufor 32 rewizji, `S2_applied`, **bezpośrednie `Compute` na `S2_applied` (1A)**, 6 tras OpenAPI v2, WS `Script`, Docker RW `/opt/fullmag/script-output`, `generate:api`) | po Planie A (Task 1) i Planie B | 8 | [Plan C](./2026-12-01-plan-c-cst-schema-provenance-api.md) |
| **Plan D** (Fazy 3–4) | **Control Room i Tauri:** 5. zakładka `Script` (CodeMirror 6 + `@lezer/python`, tokeny Mocha/Latte, 4-kolumnowy gutter, `# %%`, autouzupełnianie, Diff), **5-kontekstowy Dynamiczny Inspektor Poleceń** w `InspectorTemplate`, 8. zakładka lewej szyny `Outline`, centralny interceptor No-Divergence Fence, tryb `scriptBuffer` w `PendingFormRegistry`, dwupoziomowe sparowane Undo, `DISK_CONFLICT`/`RUN_LOCKED`/R3, Tauri `script_save_and_bind`, wygaszenie 42 shimów `script_builder` i pełna kwalifikacja przeglądowa | po Planie A i Planie C | 7 | [Plan D](./2026-12-01-plan-d-control-room-script-editor-ui.md) |

```mermaid
flowchart LR
  A["Plan A: ADR 0091 + Specyfikacje + Split-Screen (5 zadań)"]
  B["Plan B: Przepisanie script_builder/ 100% domen (7 zadań)"]
  C["Plan C: dsl_schema.v1 + Proweniencja + Rust CST + API v2 + S2 Compute (8 zadań)"]
  D["Plan D: Control Room Script Tab + Dynamic Inspector + Outline + Tauri (7 zadań)"]
  A --> C
  B --> C
  A --> D
  C --> D
```

---

## 2. Checklista Self-Review planu (wg `superpowers:writing-plans`)

1. **Pokrycie specyfikacji (100%):**
   - §5.1 Przepisanie `script_builder.py` (15 modułów, `AuthoringDoc`, `StatementIR`, `direct_problem.py`, 42 shimy) → Plan B Tasks 1–7 + Plan D Task 6.
   - §5.2 Zakładka `Script` + uogólniony Split-Screen + `Outline` + CodeMirror 6 + Mocha/Latte → Plan A Tasks 2–5 + Plan D Tasks 1–3.
   - §5.3 5-kontekstowy Dynamiczny Inspektor + dwupoziomowe sparowane Undo + `PendingFormRegistry` `scriptBuffer` + szybka ścieżka → Plan D Tasks 3–4.
   - §5.4 Maszyna 4 stanów + `S2_applied` + bezpośrednie `Compute` (1A) + centralny No-Divergence Fence + `disk_write_policy` (Docker RO/RW + Tauri `script_save_and_bind`) + R3 → Plan C Tasks 5–7 + Plan D Tasks 1, 4–5.
   - §5.5 Podwójna proweniencja (`sys._getframe`, `scope`, `end_lineno`) + dwubiegowy silnik CST (100% domen) + 10-powierzchniowe usuwanie → Plan C Tasks 2–4 + Plan D Task 6.
   - §5.6 Jedno źródło prawdy `dsl_schema.v1` (w tym kanoniczny katalog `QuantitySpec` i 89 `.source-map.json`) → Plan C Task 1, 5.
   - §5.7 6 endpointów OpenAPI v2 + usunięcie `PUT /model/script` + WS `RealtimeResourceName::Script` + `ADR 0091` → Plan A Task 1 + Plan C Tasks 5–6, 8.
2. **Spójność typów i nazw między podplanami:** zweryfikowano wszystkie interfejsy między Planami A, B, C i D (`ViewportCompanion.reversed`, `focusedCenterPane`, `AuthoringDoc`, `StatementNode`, `render_domain_fragment`, `scoped_world_state`, `CallSiteRecord`, `EditabilityClass`, `AppliedScriptSnapshot`, `script_revision`, `RealtimeResourceName::Script`, `GET /v2/platform/dsl-schema`, `POST .../model/script/{analyze,patch,apply,save}`, `script-editor`, `script-outline`, `scriptBuffer`, `script_save_and_bind`).
3. **Review Focus (20 przypadków brzegowych):** każdy z 4 podplanów definiuje 5 krytycznych przypadków brzegowych z przypiętym testem w konkretnej jednostce zadania.
4. **Higiena worktree i Docker DEV (`AGENTS.md`):** każdy commit etapu poprzedzony osobnym `git diff --cached --name-only`; wszystkie buildy/testy Rust, Python i Frontend w grupie Docker Compose wybranego worktree; po zakończeniu pełny cykl `finishing-a-development-branch` (PR → merge → fast-forward `master` → drain → `worktree-finish` → usunięcie worktree).
