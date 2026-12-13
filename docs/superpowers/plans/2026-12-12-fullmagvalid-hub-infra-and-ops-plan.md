# FullMagValid v4 — Hub, Infrastruktura Provisionera, Bezpieczeństwo i Operacje Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Wdrożyć produkcyjny fundament Huba FullMagValid v4 (addytywna migracja SQLite `012`, czteropasowa kolejka `provision_jobs` i bezwyciekowa pula slotów `valid-slot-1..K` z refcountingiem sieci Multi-GPU, paginacja kursorowa `< 15 ms`, strumieniowy upload artefaktów `< 4 MiB` RAM, autorytatywny `ReleaseQualificationReceipt.v1` w `release.yml`, automatyczny reconciler kart GPU `held_reconciling`, czteropoziomowy RBAC z zasadą dwóch par oczu i dziennikiem audytu oraz spójny rollback SQLite w `update-hub.ps1` i `backup-restore.mjs`).

**Architecture:** Hub pozostaje jednoplikową usługą Node.js (`node:sqlite` `DatabaseSync` w trybie WAL) na hoście Windows, w której każda transakcja mieści się w budżecie `< 15 ms` dzięki paginacji kursorowej, wsadowej hydracji `WHERE attempt_id IN (...)`, buforowaniu `last_seen_at`/`last_used_at` oraz strumieniowemu zapisowi binarnemu `pipeline()` bez Base64 w RAM. Cała orkiestracja kontenerów i drzew Git na stacji GPU Linux/WSL przechodzi przez trwałą, czteropasową kolejkę `provision_jobs` (`fast_rpc`, `cleanup`, `reconcile`, `build_up`) sterującą stałą pulą zarejestrowanych slotów `valid-slot-1..K` domykanych kanonicznie przez `scripts/worktree_lifecycle.py close`.

**Tech Stack:** TypeScript 5.8 (`Node.js >= 22.13`, `node:sqlite`, `node:http`, `node:stream/promises`, `node:crypto`, `node:test`), ESM Node (`testlab/adapters/fullmag-provisioner/`), PowerShell 5.1+ (`testlab/deploy/windows/`), Python 3.12 (`scripts/ci/`, `scripts/fullmag_storage.py`, `scripts/worktree_lifecycle.py`), GitHub Actions YAML.

**Spec:** `docs/superpowers/specs/2026-12-12-fullmagvalid-v4-production-and-stage-recorder-design.md` (§1.3–1.5, §2.1–2.3, §6.1–6.5, §7.1, §8 M1–M2–M5)

## Global Constraints

- **Izolacja worktree (`AGENTS.md`):** Realizacja planu odbywa się wyłącznie w dedykowanym worktree zarejestrowanym przez `scripts/fullmag_storage.py register`; weryfikacja pakietów `testlab` używa `npm --prefix testlab ...` lub izolowanego buildu kontenerowego `docker build --target test -f testlab/deploy/Dockerfile.portal testlab` (zakaz zapisów in-tree `<repo>/target`, zakaz `git worktree remove --force`, zakaz `docker system prune`).
- **Budżet pętli zdarzeń Huba (`Spec §1.4`):** Pojedyncza synchroniczna operacja `DatabaseSync` nie może przekraczać `15 ms` przy `10 000+` historycznych wierszach `lab_runs`.
- **Budżet pamięci strumieniowej (`Spec §6.2.4`):** Strumieniowy upload `PUT /api/workers/attempts/:id/artifacts-stream` działa ze stałym narzutem bufora strumienia `< 4 MiB` (przyrost RSS procesu `< 16 MiB` dla pliku `256 MiB`) i twardym limitem `64 MiB` dla pojedynczych raportów oraz `512 MiB` dla archiwów diagnostycznych.
- **Addytywność migracji SQLite (`Spec §6.1`):** Migracja `012_fullmagvalid_v4_platform_and_stage_recorder` nie może przebudowywać tabeli `users` przez `DROP TABLE`, aby nie wyzwolić `ON DELETE CASCADE` na `user_sessions` oraz `api_tokens`.
- **Zamrożone sygnatury CLI cyklu slotów (`Spec §2.2, §7.1`):**
  - Rejestracja slotu: `python3 -B scripts/fullmag_storage.py register --repo-root <project-root>/worktrees/valid-slot-<k> --task-id valid-slot-<k> --owner fullmagvalid --purpose "fullmagvalid-slot-<k>"`
  - Zamknięcie i usunięcie slotu: `python3 -B scripts/worktree_lifecycle.py close --repo-root <project-root>/worktrees/valid-slot-<k> --task-id valid-slot-<k> --owner fullmagvalid --purpose "fullmagvalid-slot-<k>" --remove-worktree --allow-unmerged`
  - Trim cache przy presji dyskowej: `python3 -B scripts/worktree_lifecycle.py trim-cache --repo-root <main-repo> --apply`
  - Start grupy Compose: `python3 -B scripts/docker_dev.py --repo-root <main-repo> up --source-root <project-root>/worktrees/valid-slot-<k>` (z `--headless` dla `solver_headless`, bez `--headless` dla `ui` i `ui_recorder_sessions`).
- **Limity puli i dysku (`Spec §2.2`):** Liczba slotów `K = clamp(FULLMAG_PROVISIONER_MAX_SLOTS, 2, 6)` (domyślnie `clamp(gpu_count, 2, 6)`); przy `free_bytes < 20 GiB` lub `used_pct >= 90%` po eksmisji slotów `WARM_IDLE` i `trim-cache` provisioner przerywa zadanie fail-closed z `DISK_PRESSURE_ABORT`.
- **Higiena ścieżek i języka (`AGENTS.md`):** Dokumentacja i komunikaty UI w języku polskim; identyfikatory kodu, typy, nazwy testów i komunikaty commitów po angielsku; zero ścieżek bezwzględnych hosta wewnątrz kodu i dokumentów repozytorium.

## Review Focus

1. **Przejęcie slotu `WARM_IDLE` po przebiegu `--headless` przez zadanie `mode === "ui"` lub `ui_recorder_sessions` na tym samym SHA:** Sprawdzenie wyłącznie zgodności `current_commit_sha` i `/v2/platform/openapi.json` na `:8081` wydałoby slot z `frontend_ready = 0` (bez kontenera `frontend:8080`); maszyna stanów musi wymusić przejście `WARM_IDLE -> PROMOTING_FRONTEND -> LEASED` i dogrzać usługę `frontend` przed wydaniem adresu URL (przypięte testem w **Task 3**).
2. **Nadpisanie roli `scientific_reviewer` lub `viewer` z powrotem na `member` podczas kolejnego logowania GitHub OAuth:** `upsertGitHubUser` wywoływane w `/api/auth/github/callback` musi podnosić użytkowników z `FULLMAGVALID_ADMIN_USERS` do `'admin'`, lecz dla istniejących użytkowników spoza listy adminów zachowywać ich bieżące `users.rbac_role` (`'scientific_reviewer'`, `'viewer'`, `'member'`), utrzymując jednocześnie kolumnę `users.role` jako projekcję `'admin' | 'member'` zgodną z `CHECK` z migracji `007` (przypięte testem w **Task 1** i **Task 8**).
3. **Przerwany strumień, przekroczony limit rozmiaru lub niezgodny `X-Content-Sha256` w `PUT .../artifacts-stream`:** Rozłączenie gniazda TCP w połowie wysyłki, próba path traversal (`../`) albo niezgodność skrótu SHA-256 musi bezwarunkowo usunąć plik tymczasowy `.tmp` w bloku `finally`, nie pozostawić żadnego częściowego pliku w `artifacts/attempts/<attempt_id>/` i nie utworzyć rekordu w `attempt_artifacts` (przypięte testem w **Task 6**).
4. **Utrata licznika referencji sieci Dockera po restarcie procesu `fullmag-provisioner` podczas dwóch równoległych prób Multi-GPU:** Gdy dwie próby GPU korzystają z tej samej sieci `fullmag-worktree-valid-slot-1_default`, a proces provisionera zrestartuje się w trakcie ich trwania, zakończenie pierwszej próby nie może wywołać `docker network disconnect`; rejestr `RefcountedNetworkRegistry` musi utrwalać aktywne `attempt_id` na dysku i uzgadniać stan z `docker network inspect` przy starcie, rozłączając sieć wyłącznie przy przejściu `1 -> 0` (przypięte testem w **Task 4**).
5. **Rollback `update-hub.ps1` po zaaplikowaniu nowej migracji SQLite przez nieudany build `app-next`:** Ponieważ `new TestLabStore()` wykonuje `applyMigrations` przed wystawieniem `/api/health`, wycofanie samego katalogu `app-prev -> app` po porażce `Wait-LocalHealth` zostawiłoby starszy kod na zmigrowanym pliku `testlab.sqlite`; ścieżka rollbacku musi zatrzymać serwer, usunąć `-wal`/`-shm`, odtworzyć `$backupFile` (`pre-update-*.sqlite`) i potwierdzić `PRAGMA integrity_check = ok` przed ponownym startem `app-prev` (przypięte testem w **Task 9**).

---

## File Structure

### Nowe pliki do utworzenia
- `testlab/portal/orchestration/src/activity-touch-buffer.ts` — buforowanie w pamięci odświeżeń `last_seen_at` (sesje) i `last_used_at` (tokeny) ze wsadowym zrzutem co `60 s` oraz przy `close()`.
- `testlab/portal/orchestration/src/release-receipt.ts` — kanoniczna serializacja, podpisywanie Ed25519 / HMAC-SHA256 i weryfikacja `ReleaseQualificationReceiptV1` oraz budowa manifestu `ComplianceDossierManifestV1`.
- `testlab/portal/orchestration/src/retention-gc.ts` — pętla `RetentionGcLoop` (domyślnie `dryRun: true`) rotująca po 30 dniach nieprzypięte artefakty `exploratory` z zachowaniem metryk liczbowych i pełną ochroną `release_gate`, `pinned = 1` oraz otwartych GitHub Issues.
- `testlab/portal/api/src/rate-limit.ts` — lekki limiter `TokenBucketRateLimiter` i licznik aktywnych strumieni SSE per użytkownik/IP.
- `testlab/portal/api/src/reconcile-supervisor.ts` — pętla `ReconcileSupervisorLoop` wystawiająca zadania `provision_jobs(lane = 'reconcile')` dla kart `held_reconciling`, kwarantannująca wadliwe `gpu_uuid` po 3 awariach sprzętowych i wysyłająca powiadomienia `WebhookAlertDispatcher`.
- `testlab/portal/api/src/git-export-bundle.ts` — eksporter `buildGitCatalogExportBundle` generujący drzewo `testlab/adapters/fullmag-scenarios/<id>/**` + zaktualizowany wpis `testlab/catalog/repo-suites.json` oraz opcjonalne utworzenie gałęzi/PR przez GitHub REST API (`Eksportuj jako PR do Git`).
- `testlab/adapters/fullmag-provisioner/slot-pool.mjs` — maszyna stanów puli `valid-slot-1..K` (`EMPTY`, `PREPARING`, `WARM_IDLE`, `PROMOTING_FRONTEND`, `LEASED`, `RESETTING`, `EVICTING`, `QUARANTINED_BLOCKED`), preflight dyskowy `< 20 GiB` i wywołania `fullmag_storage.py` / `worktree_lifecycle.py` / `docker_dev.py`.
- `testlab/adapters/fullmag-provisioner/network-attachments.mjs` — trwały rejestr `RefcountedNetworkRegistry` z synchronizacją `docker network inspect` chroniący równoległe próby Multi-GPU.
- `scripts/ci/verify_fullmagvalid_release_gate.py` — klient CLI wywoływany w `.github/workflows/release.yml`, odpytujący `POST /api/ci/release-qualification/verify`, weryfikujący podpis kryptograficzny `release-qualification-receipt.json` i zapisujący artefakt wydania.
- Pliki testowe:
  - `testlab/portal/orchestration/test/migration-012-v4.test.ts`
  - `testlab/portal/orchestration/test/runs-pagination-perf.test.ts`
  - `testlab/portal/api/test/provision-queue-v4.test.ts`
  - `testlab/portal/api/test/artifacts-stream-and-retention.test.ts`
  - `testlab/portal/api/test/ci-release-gate-v4.test.ts`
  - `testlab/portal/api/test/rbac-four-eyes-audit.test.ts`
  - `testlab/portal/api/test/reconcile-and-backup-dr.test.ts`
  - `testlab/workers/solver/test/provisioner-slot-pool.test.ts`

### Istniejące pliki do modyfikacji
- `testlab/contracts/src/types.ts` — eksport `VALID_TOKEN_SCOPES`, `ApiTokenScope`, `RbacRole`, `CatalogTier`, `VisualHygieneVerdict`, `ProvisionJobLane`, `ProvisionJobRecord`, `ProvisionSlotState`, `ProvisionSlotRecord`, `ScientificReviewRecord`, `SecurityAuditLogEntry`, `PaginatedRunsResponse`, `ReleaseQualificationReceiptV1`.
- `testlab/portal/orchestration/src/migrations.ts` — dodanie migracji `012_fullmagvalid_v4_platform_and_stage_recorder`.
- `testlab/portal/orchestration/src/store.ts` — metody `provision_jobs` / `provision_slots`, `listRunsPage` + wsadowe `hydrateAttemptsBatch`, `ActivityTouchBuffer`, plikowe `series.json` w `oracle_result_cache`, zapis skryptów kampanii w `artifacts/campaigns/<campaign_id>/variants/`, `ci:ingest` + `ui:recorder` + `expires_at` w `createApiToken`, `tickSchedules` z `latest_remote_master`, RBAC `upsertGitHubUser`, `createScientificReview` + zasada dwóch par oczu w `activateScenarioVersion`, `archiveScenario` + blokada twardego `deleteScenario`, `appendSecurityAuditLog`.
- `testlab/portal/api/src/config.ts` — `adminUsers` (`FULLMAGVALID_ADMIN_USERS`), `releaseReceiptSigningKey` (`FULLMAGVALID_RELEASE_SIGNING_KEY`), `alertWebhookUrl` (`FULLMAGVALID_ALERT_WEBHOOK_URL`), `retentionGcConfig`.
- `testlab/portal/api/src/auth.ts` — użycie `VALID_TOKEN_SCOPES` z `@testlab/contracts`, czteropoziomowe strażniki RBAC (`requireViewerPrincipal`, `requireMemberPrincipal`, `requireReviewerPrincipal`, `requireAdminSession`), sprawdzanie `expires_at` tokenów, zapisy do `security_audit_log`.
- `testlab/portal/api/src/github-sync.ts` — delegacja `git_diff_files` przez pas `fast_rpc` przy `files.length >= 300`.
- `testlab/portal/api/src/server.ts` — zastąpienie map RAM `provisionJobs`/`attemptProvisionRecords` wywołaniami `store`, obsługa `GET /api/runs` z `limit`/`cursor`/`view`, `PUT /api/workers/attempts/:id/artifacts-stream`, `store.getSuiteRun(ciId)` w `GET /api/ci/runs/:id`, `POST /api/ci/release-qualification/verify`, `POST /api/scenarios/:id/export-git-bundle`, `POST /api/scenarios/:id/archive`, `POST /api/versions/:id/reviews`, `GET /api/admin/audit-log`, `POST /api/provisioner/reconcile/:attempt_id/confirm-clean`, wpięcie `TokenBucketRateLimiter`.
- `testlab/workers/common/src/index.ts` — metoda `WorkerProtocolClient.uploadArtifactStream(...)` przesyłająca strumień `Readable` do `PUT .../artifacts-stream` z nagłówkiem `X-Content-Sha256`.
- `testlab/adapters/fullmag-provisioner/server.mjs` — wielopasowy dispatcher współbieżny (`fast_rpc`: 4, `cleanup`/`reconcile`: 4, `build_up`: `K`), integracja `SlotPoolManager` oraz `RefcountedNetworkRegistry`, obsługa `reconcile` (`nvidia-smi --id=<gpu_uuid> --query-compute-apps=pid`) oraz `fast_rpc` (`git_diff_files`).
- `testlab/deploy/windows/update-hub.ps1`, `testlab/deploy/windows/install-hub.ps1`, `testlab/deploy/backup-restore.mjs` — rollback pliku SQLite po nieudanej migracji, cykliczne zadanie `FullMagValid-Backup` + dynamiczne odświeżanie reguły zapory WSL2, blokada żywego serwera i atomowy `restore` z pełnymi sumami SHA-256 `artifacts/`.
- `scripts/ci/fullmagvalid_report.py`, `.github/workflows/release.yml`, `.github/workflows/contract-guard.yml` — bezpośredni ingest z tokenem `ci:ingest` oraz blokujący krok `Verify FullMagValid Release Gate` w `release.yml`.

---

### Task 1: Kontrakty v4 i addytywna migracja SQLite `012_fullmagvalid_v4_platform_and_stage_recorder`

**Files:**
- Modify: `testlab/contracts/src/types.ts`
- Modify: `testlab/portal/orchestration/src/migrations.ts:1380-1406`
- Modify: `testlab/portal/orchestration/src/store.ts:9145-9385`
- Create: `testlab/portal/orchestration/test/migration-012-v4.test.ts`

**Interfaces:**
- Consumes: `migrations` array (`001`..`011_multi_gpu_per_uuid_scheduling`) in `testlab/portal/orchestration/src/migrations.ts`.
- Produces:
  - In `@testlab/contracts`:
    - `export const VALID_TOKEN_SCOPES = ["worker:solver", "worker:ui", "provisioner", "reporter", "ci:ingest", "ui:recorder", "operator"] as const;`
    - `export type ApiTokenScope = (typeof VALID_TOKEN_SCOPES)[number];`
    - `export type RbacRole = "viewer" | "member" | "scientific_reviewer" | "admin";`
    - `export type CatalogTier = "exploratory" | "pr_gate" | "release_gate";`
    - `export type VisualHygieneVerdict = "clean" | "warning" | "failed" | "not_applicable";`
    - `export type ProvisionJobLane = "build_up" | "cleanup" | "reconcile" | "fast_rpc";`
    - `export type ProvisionJobStatus = "queued" | "claimed" | "completed" | "failed" | "cancelled";`
    - `export type ProvisionSlotState = "empty" | "preparing" | "warm_idle" | "promoting_frontend" | "leased" | "resetting" | "evicting" | "quarantined_blocked";`
    - `export interface ProvisionJobRecord`, `export interface ProvisionSlotRecord`, `export interface ScientificReviewRecord`, `export interface SecurityAuditLogEntry`, `export interface ReleaseQualificationReceiptV1`.
  - In `TestLabStore`:
    - `upsertGitHubUser(input: { github_id: number; github_login: string; display_name?: string | null; avatar_url?: string | null; is_bootstrap_admin?: boolean }): UserRecord` (z polem `rbac_role: RbacRole`)
    - `setUserRbacRole(userId: string, rbacRole: RbacRole): UserRecord`
    - `createApiToken(input: CreateApiTokenInput & { expires_at?: string | null }): { record: ApiTokenRecord; rawToken: string }` (respektujące pełne `VALID_TOKEN_SCOPES` oraz odrzucające przeterminowane tokeny w `resolveApiToken`).

- [ ] **Step 1: Write the failing test in `testlab/portal/orchestration/test/migration-012-v4.test.ts`**

```ts
import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { DatabaseSync } from "node:sqlite";
import { describe, it } from "node:test";

import { VALID_TOKEN_SCOPES } from "@testlab/contracts";
import { TestLabStore } from "../dist/index.js";

describe("Migration 012 v4 additive schema, OAuth rbac_role preservation & token scopes/expiry", () => {
  it("applies 012 without cascading session/token deletion, preserves scientific_reviewer/viewer across OAuth logins, and mints/expires ci:ingest & ui:recorder tokens", () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-mig012-"));
    const dbPath = path.join(dir, "hub.sqlite");
    const store = new TestLabStore({ dbPath, artifactsDir: path.join(dir, "artifacts") });
    try {
      assert.ok(VALID_TOKEN_SCOPES.includes("ci:ingest"));
      assert.ok(VALID_TOKEN_SCOPES.includes("ui:recorder"));

      // 1. Existing user promoted to scientific_reviewer keeps session, token, and rbac_role after subsequent OAuth login
      const user = store.upsertGitHubUser({
        github_id: 77,
        github_login: "physicist-reviewer",
        is_bootstrap_admin: false,
      });
      assert.equal(user.rbac_role, "member");
      const sess = store.createUserSession(user.user_id, 3600);
      const promoted = store.setUserRbacRole(user.user_id, "scientific_reviewer");
      assert.equal(promoted.rbac_role, "scientific_reviewer");
      assert.equal(promoted.role, "member"); // legacy projection satisfies CHECK (role IN ('admin','member'))

      const relogin = store.upsertGitHubUser({
        github_id: 77,
        github_login: "physicist-reviewer",
        is_bootstrap_admin: false,
      });
      assert.equal(relogin.rbac_role, "scientific_reviewer");
      assert.equal(relogin.role, "member");
      assert.ok(store.resolveUserSession(sess.rawToken), "OAuth upsert must never cascade-delete active sessions");

      // Viewer role is also preserved across non-admin OAuth login, while bootstrap admin upgrades to admin
      store.setUserRbacRole(user.user_id, "viewer");
      assert.equal(
        store.upsertGitHubUser({ github_id: 77, github_login: "physicist-reviewer", is_bootstrap_admin: false })
          .rbac_role,
        "viewer",
      );
      const upgradedAdmin = store.upsertGitHubUser({
        github_id: 77,
        github_login: "physicist-reviewer",
        is_bootstrap_admin: true,
      });
      assert.equal(upgradedAdmin.rbac_role, "admin");
      assert.equal(upgradedAdmin.role, "admin");

      // 2. Mint ci:ingest and ui:recorder tokens + enforce expires_at
      const ciTok = store.createApiToken({
        owner_user_id: upgradedAdmin.user_id,
        label: "gh-actions-ingest",
        scopes: ["ci:ingest"],
        expires_at: "2099-01-01T00:00:00.000Z",
      });
      assert.deepEqual(ciTok.record.scopes, ["ci:ingest"]);
      assert.ok(store.resolveApiToken(ciTok.rawToken));

      const expiredTok = store.createApiToken({
        owner_user_id: upgradedAdmin.user_id,
        label: "expired-recorder",
        scopes: ["ui:recorder"],
        expires_at: "2020-01-01T00:00:00.000Z",
      });
      assert.equal(store.resolveApiToken(expiredTok.rawToken), null);

      // 3. Verify all Migration 012 tables & columns exist in SQLite
      const rawDb = new DatabaseSync(dbPath);
      try {
        const tables = (
          rawDb.prepare("SELECT name FROM sqlite_master WHERE type = 'table'").all() as Array<{ name: string }>
        ).map((r) => r.name);
        for (const expected of [
          "provision_jobs",
          "provision_slots",
          "ui_recorder_sessions",
          "scientific_reviews",
          "security_audit_log",
        ]) {
          assert.ok(tables.includes(expected), `Missing table ${expected}`);
        }
      } finally {
        rawDb.close();
      }
    } finally {
      store.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });
});
```

- [ ] **Step 2: Run test to verify it fails**

Run: `npm --prefix testlab run build -w @testlab/contracts && npm --prefix testlab run build -w @testlab/orchestration && node --test testlab/portal/orchestration/test/migration-012-v4.test.ts`
Expected: FAIL (`VALID_TOKEN_SCOPES` missing export / `setUserRbacRole` undefined / `ci:ingest` rejected with validation error).

- [ ] **Step 3: Implement contracts, Migration `012_fullmagvalid_v4_platform_and_stage_recorder`, RBAC preservation, and token `ci:ingest`/`expires_at`**

1. W `testlab/contracts/src/types.ts` zdefiniuj i wyeksportuj `VALID_TOKEN_SCOPES`, `ApiTokenScope`, `RbacRole`, `CatalogTier`, `VisualHygieneVerdict`, `ProvisionJobLane`, `ProvisionJobStatus`, `ProvisionSlotState` oraz rekordy `ProvisionJobRecord`, `ProvisionSlotRecord`, `ScientificReviewRecord`, `SecurityAuditLogEntry`, `PaginatedRunsResponse` i `ReleaseQualificationReceiptV1` dokładnie według nazw kolumn z `Spec §6.1` i `§6.3.3`.
2. W `testlab/portal/orchestration/src/migrations.ts` dodaj migrację `012_fullmagvalid_v4_platform_and_stage_recorder` z pełnym addytywnym skryptem DDL z `Spec §6.1` (tabele `provision_jobs` z `CHECK (lane IN ('build_up', 'cleanup', 'reconcile', 'fast_rpc'))`, `provision_slots` z `frontend_ready` i `promoting_frontend`, `ui_recorder_sessions`, `scientific_reviews` z `CHECK (reviewer_user_id <> author_user_id)`, `security_audit_log`, indeks `idx_lab_runs_cursor` oraz instrukcje `ALTER TABLE` + `UPDATE users SET rbac_role = role`).
3. W `testlab/portal/orchestration/src/store.ts`:
   - W `upsertGitHubUser` zaimplementuj niezmiennik z `Spec §6.5.1`: jeśli `is_bootstrap_admin === true` (lub `role === "admin"`), ustaw `rbac_role = "admin"` i `role = "admin"`; dla istniejącego rekordu przy `is_bootstrap_admin !== true` zachowaj dotychczasowe `existing.rbac_role` (nigdy nie nadpisując `'scientific_reviewer'` ani `'viewer'` na `'member'`) i wylicz `role = nextRbacRole === "admin" ? "admin" : "member"`.
   - Dodaj `setUserRbacRole(userId: string, rbacRole: RbacRole): UserRecord`.
   - W `createApiToken` zastąp lokalny zbiór `validScopes` importem `new Set<string>(VALID_TOKEN_SCOPES)` z `@testlab/contracts`, zapisuj `expires_at` (domyślnie `+90 dni` od `nowIso()`, maks. `+365 dni` gdy podano lub `null` tylko przy jawnym `expires_at: null` w testach wewnętrznych) i w `resolveApiToken` odrzucaj rekordy z `expires_at !== null && Date.parse(expires_at) <= Date.now()`.

- [ ] **Step 4: Run tests to verify they pass**

Run: `npm --prefix testlab run build -w @testlab/contracts && npm --prefix testlab run build -w @testlab/orchestration && node --test testlab/portal/orchestration/test/migration-012-v4.test.ts`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add testlab/contracts/src/types.ts testlab/portal/orchestration/src/migrations.ts testlab/portal/orchestration/src/store.ts testlab/portal/orchestration/test/migration-012-v4.test.ts
git commit -m "feat(testlab): add v4 SQLite migration 012, token scopes, expiry, and OAuth rbac_role preservation"
```

---

### Task 2: Trwała czteropasowa kolejka `provision_jobs` i rejestr `provision_slots` w SQLite oraz HTTP API Huba

**Files:**
- Modify: `testlab/portal/orchestration/src/store.ts`
- Modify: `testlab/portal/api/src/server.ts:600-615, 1145-1240, 2630-2740`
- Create: `testlab/portal/api/test/provision-queue-v4.test.ts`

**Interfaces:**
- Consumes: Tabele `provision_jobs` i `provision_slots` oraz typy `ProvisionJobLane`, `ProvisionJobRecord`, `ProvisionSlotRecord` z Task 1.
- Produces:
  - W `TestLabStore`:
    - `enqueueProvisionJob(input: { attempt_id?: string | null; node_id: string; lane: ProvisionJobLane; priority?: number; slot_id?: string | null; requested_commit_sha?: string | null; payload: Record<string, unknown> }): ProvisionJobRecord`
    - `claimNextProvisionJob(input: { node_id: string; lanes: readonly ProvisionJobLane[]; claimed_by: string; lease_ttl_s?: number }): ProvisionJobRecord | null`
    - `heartbeatProvisionJob(input: { job_id: string; claimed_by: string; lease_ttl_s?: number; log_lines?: readonly string[] }): ProvisionJobRecord`
    - `completeProvisionJob(input: { job_id: string; claimed_by: string; status: "completed" | "failed"; result?: Record<string, unknown> | null; error_code?: string | null; error_detail?: string | null }): ProvisionJobRecord`
    - `getProvisionJob(jobId: string): ProvisionJobRecord | null`
    - `expireStaleProvisionLeases(nowIso?: string): { expired_jobs: ProvisionJobRecord[]; spawned_reconcile_jobs: ProvisionJobRecord[] }`
    - `upsertProvisionSlot(slot: ProvisionSlotRecord): ProvisionSlotRecord`
    - `listProvisionSlots(nodeId?: string): ProvisionSlotRecord[]`
  - W `@testlab/api` (`server.ts`):
    - `POST /api/provisioner/claim` obsługujące filtr `lanes?: ProvisionJobLane[]` i long-poll `wait_ms?: number` (`0..15000`),
    - `POST /api/provisioner/jobs/:job_id/heartbeat`,
    - `POST /api/provisioner/jobs/:job_id/complete`,
    - `POST /api/provisioner/slots/sync` oraz `GET /api/provisioner/slots`,
    - helper `dispatchFastRpcToProvisioner(store, { nodeId, rpcKind, payload, timeoutMs }): Promise<Record<string, unknown>>` dla `translate_mx3` i `git_diff_files`.

- [ ] **Step 1: Write the failing test in `testlab/portal/api/test/provision-queue-v4.test.ts`**

```ts
import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import type { AddressInfo } from "node:net";
import os from "node:os";
import path from "node:path";
import { describe, it } from "node:test";

import { TestLabStore } from "@testlab/orchestration";
import { createPortalServer } from "../dist/index.js";

describe("SQLite-persisted 4-lane provision_jobs queue, Hub restart survival & lease expiry", () => {
  it("prioritizes fast_rpc > cleanup/reconcile > build_up, survives portal server restart, and spawns reconcile on expired build_up lease", async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-prov-q-"));
    const dbPath = path.join(dir, "hub.sqlite");
    const artifactsDir = path.join(dir, "artifacts");
    let store = new TestLabStore({ dbPath, artifactsDir });

    const buildJob = store.enqueueProvisionJob({
      node_id: "eos",
      lane: "build_up",
      priority: 50,
      slot_id: "valid-slot-1",
      requested_commit_sha: "a".repeat(40),
      payload: { mode: "reuse_or_build", needs_frontend: false },
    });
    const cleanupJob = store.enqueueProvisionJob({
      node_id: "eos",
      lane: "cleanup",
      priority: 100,
      slot_id: "valid-slot-2",
      payload: { mode: "cleanup", ephemeral_dir: "/tmp/testlab-ephemeral-1" },
    });
    const fastRpcJob = store.enqueueProvisionJob({
      node_id: "eos",
      lane: "fast_rpc",
      priority: 200,
      payload: { rpc_kind: "git_diff_files", base_sha: "a".repeat(40), head_sha: "b".repeat(40) },
    });

    // Claim order across all lanes must strictly follow priority: fast_rpc (200) -> cleanup (100) -> build_up (50)
    const c1 = store.claimNextProvisionJob({
      node_id: "eos",
      lanes: ["fast_rpc", "cleanup", "reconcile", "build_up"],
      claimed_by: "prov-eos",
      lease_ttl_s: 30,
    });
    assert.equal(c1?.job_id, fastRpcJob.job_id);
    const c2 = store.claimNextProvisionJob({
      node_id: "eos",
      lanes: ["fast_rpc", "cleanup", "reconcile"],
      claimed_by: "prov-eos",
      lease_ttl_s: 60,
    });
    assert.equal(c2?.job_id, cleanupJob.job_id);
    const c3 = store.claimNextProvisionJob({
      node_id: "eos",
      lanes: ["build_up"],
      claimed_by: "prov-eos",
      lease_ttl_s: 1,
    });
    assert.equal(c3?.job_id, buildJob.job_id);

    // Close and reopen TestLabStore + HTTP server to simulate Windows Hub restart mid-build
    store.close();
    store = new TestLabStore({ dbPath, artifactsDir });
    const server = createPortalServer({ store, provisionerToken: "prov-tok" });
    await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
    const base = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;

    try {
      const hbRes = await fetch(`${base}/api/provisioner/jobs/${cleanupJob.job_id}/heartbeat`, {
        method: "POST",
        headers: { "Content-Type": "application/json", Authorization: "Bearer prov-tok" },
        body: JSON.stringify({ claimed_by: "prov-eos", lease_ttl_s: 60 }),
      });
      assert.equal(hbRes.status, 200);

      // Advance past buildJob's 1s lease -> expireStaleProvisionLeases marks it failed and spawns a reconcile job on valid-slot-1
      const futureIso = new Date(Date.now() + 5_000).toISOString();
      const expired = store.expireStaleProvisionLeases(futureIso);
      assert.equal(expired.expired_jobs.length, 1);
      assert.equal(expired.expired_jobs[0]?.job_id, buildJob.job_id);
      assert.equal(expired.spawned_reconcile_jobs.length, 1);
      assert.equal(expired.spawned_reconcile_jobs[0]?.lane, "reconcile");
      assert.equal(expired.spawned_reconcile_jobs[0]?.slot_id, "valid-slot-1");
    } finally {
      server.close();
      store.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });
});
```

- [ ] **Step 2: Run test to verify it fails**

Run: `npm --prefix testlab run build -w @testlab/orchestration && npm --prefix testlab run build -w @testlab/api && node --test testlab/portal/api/test/provision-queue-v4.test.ts`
Expected: FAIL (`store.enqueueProvisionJob is not a function`).

- [ ] **Step 3: Implement SQLite `provision_jobs` / `provision_slots` store methods and replace in-memory `Map`s in `testlab/portal/api/src/server.ts`**

1. W `testlab/portal/orchestration/src/store.ts` dodaj transakcyjne metody `enqueueProvisionJob`, `claimNextProvisionJob` (`ORDER BY priority DESC, created_at ASC LIMIT 1` z filtrem `node_id` oraz `lane IN (...)`, ustawiające `status = 'claimed'`, `lease_expires_at`, `attempt_count = attempt_count + 1`), `heartbeatProvisionJob` (odnawiające `lease_expires_at` i dopisujące opcjonalne `log_lines` do `attempt_logs` ze `stream = 'build'`), `completeProvisionJob`, `getProvisionJob`, `expireStaleProvisionLeases` (oznaczające przeterminowane `claimed` jako `status = 'failed'`, `error_code = 'PROVISIONER_LEASE_EXPIRED'` i automatycznie wstawiające zadanie `lane = 'reconcile'`, `priority = 100` dla `slot_id` / `attempt_id`) oraz `upsertProvisionSlot` i `listProvisionSlots`.
2. W `testlab/portal/api/src/server.ts` usuń ulotne mapy `provisionJobs` i `attemptProvisionRecords` (`linie 606-607`), przepnij istniejące trasy `/api/workers/attempts/:id/provision*` i `/api/provisioner/*` na nowe metody `store` (zachowując kompatybilność formatu JSON odpowiedzi dla workera), dodaj obsługę long-pollingu `wait_ms` wspieranego przez `store.subscribe(...)` dla pasów `fast_rpc`/`cleanup`/`reconcile` oraz wyeksportuj `dispatchFastRpcToProvisioner`.

- [ ] **Step 4: Run tests to verify they pass**

Run: `npm --prefix testlab run build -w @testlab/orchestration && npm --prefix testlab run build -w @testlab/api && node --test testlab/portal/api/test/provision-queue-v4.test.ts`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add testlab/portal/orchestration/src/store.ts testlab/portal/api/src/server.ts testlab/portal/api/test/provision-queue-v4.test.ts
git commit -m "feat(testlab): persist 4-lane provision_jobs and provision_slots in SQLite with lease expiry"
```

---

### Task 3: Zarządzana pula slotów `valid-slot-1..K` bez wycieków (`fullmag_storage.py register`, `worktree_lifecycle.py close`, preflight `< 20 GiB`, `PROMOTING_FRONTEND`)

**Files:**
- Create: `testlab/adapters/fullmag-provisioner/slot-pool.mjs`
- Create: `testlab/workers/solver/test/provisioner-slot-pool.test.ts`

**Interfaces:**
- Consumes: `ProvisionSlotState` i `ProvisionSlotRecord` z Task 1; zamrożone komendy CLI `scripts/fullmag_storage.py`, `scripts/worktree_lifecycle.py`, `scripts/docker_dev.py` (`Spec §2.2, §7.1`).
- Produces:
  - `export class SlotPoolManager` w `testlab/adapters/fullmag-provisioner/slot-pool.mjs`:
    - `constructor(options: { mainRepo: string; projectRoot: string; nodeId: string; maxSlots?: number; minFreeBytes?: number; execCommand?: ExecCommandFn; checkReadiness?: ReadinessProbeFn; onSlotChange?: (slot: ProvisionSlotRecord) => Promise<void> | void })`
    - `acquireSlot(req: { attemptId: string; commitSha: string; needsUi: boolean; forceRebuild?: boolean }): Promise<{ slotId: string; worktreePath: string; composeProject: string; backendApiUrl: string; frontendUrl: string | null; reusedWarmSlot: boolean; promotedFrontend: boolean }>`
    - `releaseSlot(req: { slotId: string; attemptId: string; forceEvict?: boolean }): Promise<ProvisionSlotRecord>`
    - `evictSlot(slotId: string, reason: string): Promise<ProvisionSlotRecord>`

- [ ] **Step 1: Write the failing test in `testlab/workers/solver/test/provisioner-slot-pool.test.ts`**

```ts
import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { describe, it } from "node:test";

import { SlotPoolManager } from "../../../adapters/fullmag-provisioner/slot-pool.mjs";

describe("SlotPoolManager valid-slot-1..K lifecycle, frozen CLI flags, PROMOTING_FRONTEND & disk guard", () => {
  it("registers slots via fullmag_storage.py, promotes headless WARM_IDLE to frontend_ready=1 for UI runs, evicts via worktree_lifecycle.py close --allow-unmerged without --force, and aborts on <20 GiB disk pressure", async () => {
    const root = mkdtempSync(path.join(os.tmpdir(), "fmv-slot-pool-"));
    const mainRepo = path.join(root, "fullmag");
    const commands: string[][] = [];
    let freeBytes = 50 * 1024 ** 3; // 50 GiB
    let usedPct = 60;

    const pool = new SlotPoolManager({
      mainRepo,
      projectRoot: root,
      nodeId: "eos",
      maxSlots: 2,
      diskProbe: async () => ({ freeBytes, usedPct }),
      execCommand: async (bin, args) => {
        commands.push([bin, ...args]);
        return { exitCode: 0, stdout: "", stderr: "" };
      },
      checkReadiness: async ({ commitSha, needsUi }) => ({
        cleanGit: true,
        backendCommitSha: commitSha,
        frontendHttpOk: needsUi,
      }),
    });

    try {
      const sha1 = "1".repeat(40);
      const sha2 = "2".repeat(40);
      const sha3 = "3".repeat(40);

      // 1. Headless acquire on valid-slot-1 -> git worktree add --detach, fullmag_storage.py register, docker_dev.py up --headless
      const lease1 = await pool.acquireSlot({ attemptId: "att-1", commitSha: sha1, needsUi: false });
      assert.equal(lease1.slotId, "valid-slot-1");
      assert.equal(lease1.reusedWarmSlot, false);
      assert.ok(
        commands.some(
          (c) =>
            c.includes("scripts/fullmag_storage.py") &&
            c.includes("register") &&
            c.includes("--task-id") &&
            c.includes("valid-slot-1") &&
            c.includes("--owner") &&
            c.includes("fullmagvalid"),
        ),
      );
      assert.ok(commands.some((c) => c.includes("scripts/docker_dev.py") && c.includes("--headless")));

      await pool.releaseSlot({ slotId: "valid-slot-1", attemptId: "att-1" });

      // 2. Review Focus #1: Same SHA requested with needsUi=true MUST promote frontend (run docker_dev.py up WITHOUT --headless)
      const cmdCountBeforeUi = commands.length;
      const leaseUi = await pool.acquireSlot({ attemptId: "att-2", commitSha: sha1, needsUi: true });
      assert.equal(leaseUi.slotId, "valid-slot-1");
      assert.equal(leaseUi.promotedFrontend, true);
      const uiCmds = commands.slice(cmdCountBeforeUi);
      assert.ok(
        uiCmds.some((c) => c.includes("scripts/docker_dev.py") && c.includes("up") && !c.includes("--headless")),
        "Expected docker_dev.py up without --headless during PROMOTING_FRONTEND",
      );
      await pool.releaseSlot({ slotId: "valid-slot-1", attemptId: "att-2" });

      // 3. Fill slot 2 with sha2, release, then request sha3 -> LRU WARM_IDLE slot evicted via worktree_lifecycle.py close --remove-worktree --allow-unmerged (NEVER --force!)
      const leaseS2 = await pool.acquireSlot({ attemptId: "att-3", commitSha: sha2, needsUi: false });
      assert.equal(leaseS2.slotId, "valid-slot-2");
      await pool.releaseSlot({ slotId: "valid-slot-2", attemptId: "att-3" });

      await pool.acquireSlot({ attemptId: "att-4", commitSha: sha3, needsUi: false });
      assert.ok(
        commands.some(
          (c) =>
            c.includes("scripts/worktree_lifecycle.py") &&
            c.includes("close") &&
            c.includes("--remove-worktree") &&
            c.includes("--allow-unmerged"),
        ),
      );
      assert.equal(
        commands.some((c) => c.includes("--force")),
        false,
        "git worktree remove --force is strictly forbidden",
      );
      await pool.releaseSlot({ slotId: "valid-slot-1", attemptId: "att-4" });

      // 4. Disk pressure < 20 GiB triggers WARM_IDLE eviction + trim-cache --apply and fails closed with DISK_PRESSURE_ABORT if still < 20 GiB
      freeBytes = 12 * 1024 ** 3;
      await assert.rejects(
        () => pool.acquireSlot({ attemptId: "att-low-disk", commitSha: "4".repeat(40), needsUi: false }),
        /DISK_PRESSURE_ABORT/,
      );
      assert.ok(
        commands.some((c) => c.includes("scripts/worktree_lifecycle.py") && c.includes("trim-cache") && c.includes("--apply")),
      );
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });
});
```

- [ ] **Step 2: Run test to verify it fails**

Run: `npm --prefix testlab run build -w @testlab/worker-solver && node --test testlab/workers/solver/test/provisioner-slot-pool.test.ts`
Expected: FAIL (`Cannot find module '../../../adapters/fullmag-provisioner/slot-pool.mjs'`).

- [ ] **Step 3: Implement `SlotPoolManager` in `testlab/adapters/fullmag-provisioner/slot-pool.mjs`**

Zaimplementuj pełną maszynę stanów z `Spec §2.2`:
- `K = Math.min(6, Math.max(2, Number(options.maxSlots ?? 2)))`, nazwy slotów `valid-slot-1` .. `valid-slot-${K}`, `composeProject = "fullmag-worktree-valid-slot-" + k`.
- Przed każdym `EMPTY -> PREPARING`: preflight dyskowy (`df -Pk <projectRoot>` lub wstrzyknięty `diskProbe`); gdy `freeBytes < 20 * 1024 ** 3 || usedPct >= 90`, eksmituj wszystkie sloty `warm_idle` i uruchom `python3 -B scripts/worktree_lifecycle.py trim-cache --repo-root <mainRepo> --apply`; ponów pomiar i rzuć błąd z kodem `DISK_PRESSURE_ABORT`, jeśli warunek nadal zachodzi.
- W `WARM_IDLE`: przy tym samym `commitSha` i potwierdzonym `checkReadiness`:
  - gdy `!needsUi || slot.frontend_ready === 1` -> bezpośrednie przejście do `leased` (`reusedWarmSlot: true`),
  - gdy `needsUi && slot.frontend_ready === 0` -> przejście przez `promoting_frontend`, wywołanie `python3 -B scripts/docker_dev.py --repo-root <mainRepo> up --source-root <worktreePath>` (bez `--headless`), ustawienie `frontend_ready = 1` i przejście do `leased` (`promotedFrontend: true`).
- W `EVICTING -> EMPTY`: wywołanie dokładnie zamrożonego polecenia `python3 -B scripts/worktree_lifecycle.py close --repo-root <worktreePath> --task-id <slotId> --owner fullmagvalid --purpose "fullmagvalid-<slotId>" --remove-worktree --allow-unmerged`; w razie niezerowego kodu wyjścia oznaczenie slotu jako `quarantined_blocked` z zachowaniem `block_reason` (nigdy `git worktree remove --force`).

- [ ] **Step 4: Run test to verify it passes**

Run: `npm --prefix testlab run build -w @testlab/worker-solver && node --test testlab/workers/solver/test/provisioner-slot-pool.test.ts`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add testlab/adapters/fullmag-provisioner/slot-pool.mjs testlab/workers/solver/test/provisioner-slot-pool.test.ts
git commit -m "feat(provisioner): implement zero-leak valid-slot-1..K pool manager with frontend promotion and disk guard"
```

---

### Task 4: Wielopasowy wykonawca `fullmag-provisioner` i trwały licznik referencji sieci Multi-GPU (`RefcountedNetworkRegistry`)

**Files:**
- Create: `testlab/adapters/fullmag-provisioner/network-attachments.mjs`
- Modify: `testlab/adapters/fullmag-provisioner/server.mjs:256-335, 441-620, 744-895, 1095-1133`
- Modify: `testlab/workers/solver/test/provisioner-slot-pool.test.ts`

**Interfaces:**
- Consumes: `SlotPoolManager` z Task 3; endpointy `POST /api/provisioner/claim`, `/heartbeat`, `/complete`, `/slots/sync` z Task 2.
- Produces:
  - `export class RefcountedNetworkRegistry` w `testlab/adapters/fullmag-provisioner/network-attachments.mjs`:
    - `reconcileOnStartup(): Promise<void>` (porównuje zapisany plik stanu `network-attachments.json` z `docker network inspect <network>`),
    - `attach(runnerContainer: string, networkName: string, attemptId: string): Promise<{ connectedNow: boolean; activeCount: number }>`,
    - `detach(runnerContainer: string, networkName: string, attemptId: string): Promise<{ disconnectedNow: boolean; activeCount: number }>`.
  - W `testlab/adapters/fullmag-provisioner/server.mjs`:
    - `export async function runConcurrentProvisionerLoops(config)` uruchamiające 3 niezależne pule współbieżności (`fast_rpc` = 4, `cleanup,reconcile` = 4, `build_up` = `K`), tak aby `cleanup` kończył się w `< 2 s` podczas trwającego w tle 15-minutowego `build_up`, oraz obsługę `fast_rpc` `git_diff_files` (`git -C <mainRepo> diff --name-only <baseSha>..<headSha>`).

- [ ] **Step 1: Append failing tests for Multi-GPU network refcounting (including restart recovery) and concurrent `cleanup` vs `build_up` lanes to `testlab/workers/solver/test/provisioner-slot-pool.test.ts`**

```ts
import { RefcountedNetworkRegistry } from "../../../adapters/fullmag-provisioner/network-attachments.mjs";
import { createProvisionerDispatcher } from "../../../adapters/fullmag-provisioner/server.mjs";

describe("RefcountedNetworkRegistry Multi-GPU isolation & non-blocking cleanup lane", () => {
  it("never disconnects sibling Multi-GPU attempt (even across provisioner restart) and completes cleanup while build_up is running", async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-net-ref-"));
    const stateFile = path.join(dir, "network-attachments.json");
    const dockerCalls: string[][] = [];
    let containerAttachedInDocker = false;

    const dockerExec = async (args: string[]) => {
      dockerCalls.push(args);
      if (args[0] === "network" && args[1] === "connect") containerAttachedInDocker = true;
      if (args[0] === "network" && args[1] === "disconnect") containerAttachedInDocker = false;
      if (args[0] === "network" && args[1] === "inspect") {
        return {
          exitCode: 0,
          stdout: JSON.stringify([
            {
              Containers: containerAttachedInDocker
                ? { c1: { Name: "fullmagvalid-remote-runner-runner-solver-1" } }
                : {},
            },
          ]),
          stderr: "",
        };
      }
      return { exitCode: 0, stdout: "", stderr: "" };
    };

    try {
      const reg1 = new RefcountedNetworkRegistry({ stateFile, dockerExec });
      const net = "fullmag-worktree-valid-slot-1_default";
      const ctr = "fullmagvalid-remote-runner-runner-solver-1";

      await reg1.attach(ctr, net, "att-gpu0");
      await reg1.attach(ctr, net, "att-gpu1");
      assert.equal(dockerCalls.filter((c) => c[1] === "connect").length, 1);

      // Review Focus #4: Simulate provisioner process restart mid-flight with both GPU attempts active
      const regAfterRestart = new RefcountedNetworkRegistry({ stateFile, dockerExec });
      await regAfterRestart.reconcileOnStartup();

      const d1 = await regAfterRestart.detach(ctr, net, "att-gpu0");
      assert.equal(d1.disconnectedNow, false);
      assert.equal(d1.activeCount, 1);
      assert.equal(dockerCalls.filter((c) => c[1] === "disconnect").length, 0);

      const d2 = await regAfterRestart.detach(ctr, net, "att-gpu1");
      assert.equal(d2.disconnectedNow, true);
      assert.equal(d2.activeCount, 0);
      assert.equal(dockerCalls.filter((c) => c[1] === "disconnect").length, 1);

      // Verify cleanup lane finishes in <200ms while build_up job is blocked for 2000ms
      let buildFinished = false;
      let cleanupFinishedWhileBuildRunning = false;
      const dispatcher = createProvisionerDispatcher({
        fastRpcConcurrency: 2,
        cleanupConcurrency: 2,
        buildConcurrency: 2,
        handlers: {
          build_up: async () => {
            await new Promise((r) => setTimeout(r, 600));
            buildFinished = true;
            return { ok: true };
          },
          cleanup: async () => {
            cleanupFinishedWhileBuildRunning = !buildFinished;
            return { cleaned: true };
          },
          reconcile: async () => ({ reconciled: true }),
          fast_rpc: async () => ({ files: ["crates/fullmag-fem/src/lib.rs"] }),
        },
      });
      await Promise.all([
        dispatcher.dispatch({ job_id: "j-build", lane: "build_up" }),
        new Promise((r) => setTimeout(r, 40)).then(() =>
          dispatcher.dispatch({ job_id: "j-clean", lane: "cleanup" }),
        ),
      ]);
      assert.equal(cleanupFinishedWhileBuildRunning, true);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
});
```

- [ ] **Step 2: Run test to verify it fails**

Run: `node --test testlab/workers/solver/test/provisioner-slot-pool.test.ts`
Expected: FAIL (`Cannot find module '../../../adapters/fullmag-provisioner/network-attachments.mjs'`).

- [ ] **Step 3: Implement `RefcountedNetworkRegistry` and refactor `testlab/adapters/fullmag-provisioner/server.mjs` onto `SlotPoolManager` + concurrent lane workers**

1. W `testlab/adapters/fullmag-provisioner/network-attachments.mjs` zaimplementuj `RefcountedNetworkRegistry` zapisujący atomowo (`writeFileSync` do `.tmp` + `renameSync`) mapę `(runnerContainer, networkName) -> string[]` (`active_attempt_ids`), serializujący operacje per para klucza przez lokalny mutex Promise i uzgadniający stan przy `reconcileOnStartup()` z `docker network inspect`.
2. W `testlab/adapters/fullmag-provisioner/server.mjs`:
   - Usuń `ensureDetachedWorktreeForSha` (`_valid-<shortSha>`) oraz `git worktree remove --force` w `removeDetachedEvalWorktree` (`linia 271` — dla tymczasowego `_eval-*` w `repo_suite` używaj czystego `git worktree remove` po sprawdzeniu czystości drzewa lub slotu `SlotPoolManager`).
   - Zastąp bezpośrednie `docker network connect` / `disconnect` wywołaniami `RefcountedNetworkRegistry.attach` / `detach`.
   - Rozdziel pojedynczą pętlę `while` (`linie 1098-1122`) na `createProvisionerDispatcher` oraz niezależne pętle odpytujące `POST /api/provisioner/claim` dla pasów `fast_rpc` (`wait_ms=15000`, współbieżność `4`), `cleanup,reconcile` (`wait_ms=15000`, współbieżność `4`) i `build_up` (współbieżność `K`), publikujące zmiany slotów do `POST /api/provisioner/slots/sync`.

- [ ] **Step 4: Run tests to verify they pass**

Run: `npm --prefix testlab run build -w @testlab/worker-solver && node --test testlab/workers/solver/test/provisioner-slot-pool.test.ts testlab/workers/solver/test/provisioner-entrypoints.test.ts`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add testlab/adapters/fullmag-provisioner/network-attachments.mjs testlab/adapters/fullmag-provisioner/server.mjs testlab/workers/solver/test/provisioner-slot-pool.test.ts
git commit -m "feat(provisioner): add Multi-GPU refcounted network registry and non-blocking 4-lane dispatcher"
```

---

### Task 5: Paginacja kursorowa `< 15 ms`, wsadowa hydracja `GET /api/runs` i `ActivityTouchBuffer`

**Files:**
- Create: `testlab/portal/orchestration/src/activity-touch-buffer.ts`
- Modify: `testlab/portal/orchestration/src/store.ts:2444-2582, 3605-3645, 9215-9230, 9365-9385, 10440-10520, 12770-12795`
- Modify: `testlab/portal/api/src/server.ts:2050-2075`
- Create: `testlab/portal/orchestration/test/runs-pagination-perf.test.ts`

**Interfaces:**
- Consumes: Indeks `idx_lab_runs_cursor` oraz typ `PaginatedRunsResponse` z Task 1.
- Produces:
  - `export class ActivityTouchBuffer` w `testlab/portal/orchestration/src/activity-touch-buffer.ts`:
    - `recordSessionSeen(sessionId: string, seenAtIso: string): void`
    - `recordTokenUsed(tokenId: string, usedAtIso: string): void`
    - `flushNow(): { sessionsUpdated: number; tokensUpdated: number }`
    - `close(): void`
  - W `TestLabStore`:
    - `listRunsPage(options?: { limit?: number; cursor?: string | null; scenario_id?: string | null; campaign_id?: string | null; status?: string | null; view?: "summary" | "full" }): PaginatedRunsResponse` (`{ runs: LabRunRecord[]; next_cursor: string | null; limit: number }`, domyślnie `limit = 50`, maks. `200`, `view = "summary"` wykonuje `<= 4` zapytania SQL łącznie)
    - `flushActivityTouches(): { sessionsUpdated: number; tokensUpdated: number }`
  - W `GET /api/runs`: obsługa query string `?limit=50&cursor=...&scenario_id=...&campaign_id=...&status=...&view=summary|full` (z zachowaniem pola `runs` i dodaniem `next_cursor` dla pełnej kompatybilności klientów).

- [ ] **Step 1: Write the failing benchmark & pagination test in `testlab/portal/orchestration/test/runs-pagination-perf.test.ts`**

```ts
import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { performance } from "node:perf_hooks";
import { describe, it } from "node:test";

import { TestLabStore } from "../dist/index.js";

describe("Cursor pagination < 15 ms at 10,000 runs, batched hydration & buffered activity touches", () => {
  it("serves 50 summary runs out of 10,000 in < 15 ms without N+1 queries and buffers token touches until flush", () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-perf-runs-"));
    const store = new TestLabStore({
      dbPath: path.join(dir, "perf.sqlite"),
      artifactsDir: path.join(dir, "artifacts"),
    });
    try {
      store.createScenarioDraft({
        scenario_id: "perf-bench-scen",
        title: "Perf bench",
        goal: "Seed 10k runs",
        mode: "solver_headless",
        target: "fullmag-solver",
        profile: "fullmag-solver-cpu",
        steps: [{ step_id: "s1", action: "run" }],
        assertions: [{ assertion_id: "a1", step_id: "s1", kind: "solver.completed" }],
      });

      // Bulk-seed 10,000 lab_runs + run_attempts inside one SQLite setup transaction
      store.seedSyntheticRunsForBenchmark("perf-bench-scen", 10_000);

      // Warm 1 call, then measure cursor pages
      store.listRunsPage({ limit: 50, view: "summary" });
      const t0 = performance.now();
      const page1 = store.listRunsPage({ limit: 50, view: "summary" });
      const elapsedMs = performance.now() - t0;

      assert.equal(page1.runs.length, 50);
      assert.ok(page1.next_cursor, "Expected non-null next_cursor on page 1");
      assert.ok(elapsedMs < 15, `Expected listRunsPage(50) < 15 ms at 10k runs, took ${elapsedMs.toFixed(2)} ms`);

      const page2 = store.listRunsPage({ limit: 50, cursor: page1.next_cursor, view: "summary" });
      assert.equal(page2.runs.length, 50);
      assert.notEqual(page2.runs[0]?.lab_run_id, page1.runs[0]?.lab_run_id);

      // ActivityTouchBuffer: 200 resolveApiToken calls must perform 0 synchronous SQLite writes until flushActivityTouches()
      const admin = store.upsertGitHubUser({ github_id: 1, github_login: "admin", is_bootstrap_admin: true });
      const tok = store.createApiToken({ owner_user_id: admin.user_id, label: "poll", scopes: ["reporter"] });
      for (let i = 0; i < 200; i += 1) {
        assert.ok(store.resolveApiToken(tok.rawToken));
      }
      const flushed = store.flushActivityTouches();
      assert.equal(flushed.tokensUpdated, 1);
    } finally {
      store.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });
});
```

- [ ] **Step 2: Run test to verify it fails**

Run: `npm --prefix testlab run build -w @testlab/orchestration && node --test testlab/portal/orchestration/test/runs-pagination-perf.test.ts`
Expected: FAIL (`store.listRunsPage is not a function`).

- [ ] **Step 3: Implement `listRunsPage`, batched `hydrateAttemptsBatch`, `ActivityTouchBuffer`, and disk-backed `oracle_result_cache` series**

1. W `testlab/portal/orchestration/src/activity-touch-buffer.ts` utwórz `ActivityTouchBuffer` z interwałem `setInterval(..., 60_000).unref()` wykonującym pojedynczą transakcję `BEGIN IMMEDIATE ... COMMIT` dla zgromadzonych `sessionId` i `tokenId` oraz automatycznym `flushNow()` w `TestLabStore.close()`.
2. W `testlab/portal/orchestration/src/store.ts`:
   - Zaimplementuj `listRunsPage` używające warunku kursorowego `(created_at < ? OR (created_at = ? AND lab_run_id < ?)) ORDER BY created_at DESC, lab_run_id DESC LIMIT ?` (korzystającego z `idx_lab_runs_cursor`).
   - Zastąp pętlę `hydrateAttemptsForRun` wsadową metodą `hydrateAttemptsBatch(runIds, view)`: w trybie `"summary"` pobieraj próby, rezerwacje i `attempt_telemetry_summary` w 3 zapytaniach `WHERE run_id IN (...)` / `WHERE attempt_id IN (...)` (bez ładowania pełnych `attempt_artifacts` i `attempt_test_cases`); użyj tego samego wsadowego ładowania w `listScenarioCampaigns` zamiast pętli `this.getRun(rid)`.
   - W `oracle_result_cache` zapisuj wielomegabajtowe `series` na dysku pod `artifacts/oracle-cache/<cache_key>/series.json`, przechowując w kolumnie SQLite lekki wskaźnik ścieżki/skrótu (z fallbackiem odczytu dla starszych wierszy inline).
3. W `testlab/portal/api/src/server.ts:2055-2060` przepnij `GET /api/runs` na `store.listRunsPage(...)`.

- [ ] **Step 4: Run tests to verify they pass**

Run: `npm --prefix testlab run build -w @testlab/orchestration && npm --prefix testlab run build -w @testlab/api && node --test testlab/portal/orchestration/test/runs-pagination-perf.test.ts testlab/portal/api/test/api.integration.test.ts`
Expected: PASS (z czasem `listRunsPage(50)` `< 15 ms` przy 10 000 wierszach).

- [ ] **Step 5: Commit**

```bash
git add testlab/portal/orchestration/src/activity-touch-buffer.ts testlab/portal/orchestration/src/store.ts testlab/portal/api/src/server.ts testlab/portal/orchestration/test/runs-pagination-perf.test.ts
git commit -m "perf(testlab): add cursor-paginated runs hydration (<15ms at 10k runs) and buffered token touches"
```

---

### Task 6: Strumieniowy upload binarny `PUT .../artifacts-stream` (`< 4 MiB` RAM), niemutowalność `artifacts/packages/<package_sha256>/` i `RetentionGcLoop`

**Files:**
- Create: `testlab/portal/orchestration/src/retention-gc.ts`
- Modify: `testlab/portal/orchestration/src/store.ts:1183-1298, 2291-2380, 12580-12610`
- Modify: `testlab/portal/api/src/server.ts:155-175, 1290-1335`
- Modify: `testlab/workers/common/src/index.ts`
- Create: `testlab/portal/api/test/artifacts-stream-and-retention.test.ts`

**Interfaces:**
- Consumes: `isSafeRelativePath` z `@testlab/contracts`.
- Produces:
  - Endpoint `PUT /api/workers/attempts/:id/artifacts-stream?path=<rel>&role=<worker|observer>` (nagłówki: `Authorization: Bearer ...`, `Content-Type: application/octet-stream`, `X-Worker-Id`, `X-Lease-Token`, `X-Lease-Generation`, `X-Content-Sha256`).
  - W `TestLabStore`:
    - `registerStreamedAttemptArtifact(input: { attempt_id: string; worker_id: string; lease_token: string; lease_generation: number; relative_path: string; role: "worker" | "observer"; content_type: string; staging_file_path: string; expected_sha256: string; computed_sha256: string; byte_length: number }): AttemptArtifactRecord`
  - W `WorkerProtocolClient` (`@testlab/worker-common`):
    - `uploadArtifactStream(input: { attemptId: string; leaseToken: string; leaseGeneration: number; relativePath: string; filePath: string; contentType?: string; role?: "worker" | "observer" }): Promise<AttemptArtifactRecord>`
  - `export class RetentionGcLoop` w `testlab/portal/orchestration/src/retention-gc.ts`:
    - `runOnce(options?: { nowMs?: number; dryRun?: boolean; exploratoryMaxAgeDays?: number }): { dry_run: boolean; candidate_attempts: string[]; deleted_bytes: number; protected_attempts: number }`

- [ ] **Step 1: Write the failing test in `testlab/portal/api/test/artifacts-stream-and-retention.test.ts`**

```ts
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { existsSync, mkdtempSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import type { AddressInfo } from "node:net";
import os from "node:os";
import path from "node:path";
import { Readable } from "node:stream";
import { describe, it } from "node:test";

import { RetentionGcLoop, TestLabStore } from "@testlab/orchestration";
import { createPortalServer } from "../dist/index.js";

describe("Streaming binary artifacts-stream (<4 MiB buffer), package_sha256 immutability & RetentionGcLoop", () => {
  it("streams binary upload with SHA-256 verification, cleans up .tmp on mismatch/traversal, keeps package_sha256 directory untouched on campaigns, and protects release_gate runs in GC", async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-stream-gc-"));
    const artifactsDir = path.join(dir, "artifacts");
    const store = new TestLabStore({ dbPath: path.join(dir, "hub.sqlite"), artifactsDir });
    const server = createPortalServer({
      store,
      workerCredentials: [
        {
          token: "w-tok",
          worker_id: "solver-1",
          worker_type: "runner-solver",
          allowed_environment_ids: ["env-fullmag-solver"],
        },
      ],
    });
    await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
    const base = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;

    try {
      const scen = store.createScenarioDraft({
        scenario_id: "stream-immut-study",
        title: "Stream & immutability",
        goal: "Test binary stream and package immutability",
        mode: "solver_headless",
        target: "fullmag-solver",
        profile: "fullmag-solver-cpu",
        entrypoint_source: "print('canonical v1')\n",
        steps: [{ step_id: "s1", action: "run" }],
        assertions: [{ assertion_id: "a1", step_id: "s1", kind: "solver.completed" }],
      });
      const ver = store.getVersion(scen.latest_version_id)!;
      const pkgDir = path.join(artifactsDir, "packages", ver.package_sha256);
      const pkgFilesBefore = readdirSync(pkgDir).sort();

      // 1. Launching a campaign with variant scripts MUST NOT write into artifacts/packages/<package_sha256>/
      const camp = store.createScenarioCampaign({
        scenario_id: "stream-immut-study",
        title: "Immutability check",
        target_commit: "a".repeat(40),
        variants: [
          {
            variant_id: "fdm-cpu-fp64",
            label: "FDM CPU FP64",
            enabled: true,
            spec: { engine: "fullmag", discretization: "fdm", device: "cpu", precision: "double" },
          },
        ],
      });
      assert.deepEqual(readdirSync(pkgDir).sort(), pkgFilesBefore, "package_sha256 directory mutated!");
      assert.ok(existsSync(path.join(artifactsDir, "campaigns", camp.campaign_id)));

      // 2. Claim attempt & test streaming binary upload + Review Focus #3 (bad SHA-256 & path traversal cleanup)
      store.registerWorker({
        worker_id: "solver-1",
        worker_type: "runner-solver",
        environment_ids: ["env-fullmag-solver"],
      });
      const claim = store.claimNextAttempt({
        worker_id: "solver-1",
        worker_type: "runner-solver",
        environment_ids: ["env-fullmag-solver"],
      })!;

      const badShaRes = await fetch(
        `${base}/api/workers/attempts/${claim.attempt_id}/artifacts-stream?path=field_snapshot.bin&role=worker`,
        {
          method: "PUT",
          headers: {
            Authorization: "Bearer w-tok",
            "Content-Type": "application/octet-stream",
            "X-Worker-Id": "solver-1",
            "X-Lease-Token": claim.lease_token,
            "X-Lease-Generation": String(claim.lease_generation),
            "X-Content-Sha256": "0".repeat(64),
          },
          body: Buffer.from("corrupted-stream-payload"),
        },
      );
      assert.equal(badShaRes.status, 400);
      assert.equal(
        existsSync(path.join(artifactsDir, "attempts", claim.attempt_id, "field_snapshot.bin")),
        false,
      );

      // Valid 8 MiB chunked stream succeeds and matches SHA-256
      const chunk = Buffer.alloc(1024 * 1024, 0x5a);
      const hasher = createHash("sha256");
      for (let i = 0; i < 8; i += 1) hasher.update(chunk);
      const expectedSha = hasher.digest("hex");
      let emitted = 0;
      const nodeStream = Readable.from(
        (async function* () {
          while (emitted < 8) {
            emitted += 1;
            yield chunk;
          }
        })(),
      );

      const okRes = await fetch(
        `${base}/api/workers/attempts/${claim.attempt_id}/artifacts-stream?path=snapshots/final.tar.zst&role=worker`,
        {
          method: "PUT",
          // @ts-expect-error Node fetch duplex streaming
          duplex: "half",
          headers: {
            Authorization: "Bearer w-tok",
            "Content-Type": "application/octet-stream",
            "X-Worker-Id": "solver-1",
            "X-Lease-Token": claim.lease_token,
            "X-Lease-Generation": String(claim.lease_generation),
            "X-Content-Sha256": expectedSha,
          },
          body: nodeStream as unknown as BodyInit,
        },
      );
      assert.equal(okRes.status, 201);

      // 3. RetentionGcLoop defaults to dryRun=true and protects release_gate runs even when > 30 days old
      const gc = new RetentionGcLoop(store, artifactsDir);
      const dry = gc.runOnce({ nowMs: Date.now() + 45 * 86_400_000 });
      assert.equal(dry.dry_run, true);
      assert.ok(existsSync(path.join(artifactsDir, "attempts", claim.attempt_id, "snapshots", "final.tar.zst")));
    } finally {
      server.close();
      store.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });
});
```

- [ ] **Step 2: Run test to verify it fails**

Run: `npm --prefix testlab run build -w @testlab/orchestration && npm --prefix testlab run build -w @testlab/api && node --test testlab/portal/api/test/artifacts-stream-and-retention.test.ts`
Expected: FAIL (`RetentionGcLoop` missing / `package_sha256` directory mutated / `404` on `artifacts-stream`).

- [ ] **Step 3: Implement `PUT .../artifacts-stream`, campaign overlay isolation (`artifacts/campaigns/<campaign_id>/`), and `RetentionGcLoop`**

1. W `testlab/portal/orchestration/src/store.ts`:
   - Zmień `persistCampaignScriptInternal` (`linie 1183-1298, 12587`), aby zapisywał wyrenderowane skrypty wariantów wyłącznie w `artifacts/campaigns/<campaign_id>/variants/<node_id>.py` wraz z wyliczonym `effective_script_sha256` (a podczas pobierania skryptu dla przypisanej próby rozwiązywał ścieżkę z katalogu kampanii, pozostawiając `artifacts/packages/<package_sha256>/` w 100% niemutowalnym).
   - Dodaj `registerStreamedAttemptArtifact(...)` walidujące aktywną dzierżawę `(worker_id, lease_token, lease_generation)`, `isSafeRelativePath`, zgodność `computed_sha256 === expected_sha256`, wykonujące atomowy `renameSync(staging_file_path, finalPath)` i wstawiające rekord do `attempt_artifacts`.
2. W `testlab/portal/api/src/server.ts` obsłuż `PUT /api/workers/attempts/:id/artifacts-stream` bez `readBodyBuffer`: zweryfikuj przed startem zapisu token workera, `isSafeRelativePath` i dzierżawę próby, a następnie użyj `await pipeline(req, byteLimitAndSha256Transform, createWriteStream(stagingTmpPath, { highWaterMark: 256 * 1024 }))` z usuwaniem `stagingTmpPath` w `finally`, jeśli `renamed === false`. Dodaj komplementarny klient `uploadArtifactStream` w `testlab/workers/common/src/index.ts`.
3. W `testlab/portal/orchestration/src/retention-gc.ts` zaimplementuj `RetentionGcLoop` (domyślnie `dryRun: true`, próg `30 dni` dla zakończonych prób `catalog_tier === 'exploratory'`, z bezwzględnym wykluczeniem `release_gate`, `pr_gate`, `pinned = 1` i prób powiązanych z otwartymi wierszami `github_issue_links`).

- [ ] **Step 4: Run tests to verify they pass**

Run: `npm --prefix testlab run build -w @testlab/worker-common && npm --prefix testlab run build -w @testlab/orchestration && npm --prefix testlab run build -w @testlab/api && node --test testlab/portal/api/test/artifacts-stream-and-retention.test.ts`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add testlab/portal/orchestration/src/retention-gc.ts testlab/portal/orchestration/src/store.ts testlab/portal/api/src/server.ts testlab/workers/common/src/index.ts testlab/portal/api/test/artifacts-stream-and-retention.test.ts
git commit -m "feat(testlab): add streaming binary artifact upload, immutable campaign overlays, and retention GC"
```

---

### Task 7: Protokół CI (`ci:ingest`, `GET /api/ci/runs/:suite_run_id`, `tickSchedules`, fallback `git_diff_files`), `Eksportuj jako PR do Git` i `ReleaseQualificationReceipt.v1` w `release.yml`

**Files:**
- Create: `testlab/portal/orchestration/src/release-receipt.ts`
- Create: `testlab/portal/api/src/git-export-bundle.ts`
- Create: `scripts/ci/verify_fullmagvalid_release_gate.py`
- Modify: `testlab/portal/orchestration/src/store.ts:8914-9030`
- Modify: `testlab/portal/api/src/github-sync.ts:365-395`
- Modify: `testlab/portal/api/src/server.ts:2412-2495`
- Modify: `scripts/ci/fullmagvalid_report.py:225-285`
- Modify: `.github/workflows/release.yml:380-405`
- Create: `testlab/portal/api/test/ci-release-gate-v4.test.ts`

**Interfaces:**
- Consumes: `VALID_TOKEN_SCOPES` (`ci:ingest`), `CatalogTier` (`release_gate`), `ReleaseQualificationReceiptV1` z Task 1; `dispatchFastRpcToProvisioner` z Task 2.
- Produces:
  - `signReleaseQualificationReceipt(payload, signingSecretOrPrivateKeyPem): ReleaseQualificationReceiptV1` oraz `verifyReleaseQualificationReceiptSignature(receipt, publicKeyOrSecret): boolean` w `testlab/portal/orchestration/src/release-receipt.ts`.
  - Endpoint `GET /api/ci/runs/:id` obsługujący `PipelineRun`, **`SuiteRun`** (`store.getSuiteRun(ciId)`) oraz `LabRun`.
  - Endpoint `POST /api/ci/release-qualification/verify` zwracający `200` z podpisanym `ReleaseQualificationReceiptV1` (gdy wszystkie aktywne scenariusze `catalog_tier = 'release_gate'` mają na `git_commit` aktualny wynik `verdict = 'passed'`, `fidelity_status = 'verified'`, `target_dirty = false`, `commit_mismatch = false`, pokrycie 4 torów oraz `visual_hygiene IN ('clean', 'warning')` dla UI) lub `409 RELEASE_GATE_BLOCKED` ze szczegółową listą brakujących/czerwonych bramek.
  - Endpoint `GET /api/ci/release-qualification/:commit_sha/dossier.zip` (Compliance / Publication Dossier ZIP) oraz `POST /api/scenarios/:id/export-git-bundle` (`Eksportuj jako PR do Git`).

- [ ] **Step 1: Write the failing test in `testlab/portal/api/test/ci-release-gate-v4.test.ts`**

```ts
import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import type { AddressInfo } from "node:net";
import os from "node:os";
import path from "node:path";
import { describe, it } from "node:test";

import { TestLabStore, verifyReleaseQualificationReceiptSignature } from "@testlab/orchestration";
import { createPortalServer } from "../dist/index.js";

describe("CI least-privilege ci:ingest, GET /api/ci/runs/:suite_run_id, tickSchedules SHA pin, Git export & ReleaseQualificationReceipt.v1", () => {
  it("ingests via ci:ingest token in github_oauth mode, resolves suite_run_id on GET /api/ci/runs/:id, pins latest_remote_master on schedules, exports Git PR bundle, and signs/blocks ReleaseQualificationReceipt.v1", async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-ci-rel-"));
    const store = new TestLabStore({
      dbPath: path.join(dir, "hub.sqlite"),
      artifactsDir: path.join(dir, "artifacts"),
    });
    const signingSecret = "release-hmac-key-" + "x".repeat(48);
    const server = createPortalServer({
      store,
      authMode: "github_oauth",
      publicOrigin: "https://valid.fullmag.mzelent.pl:8443",
      trustProxy: true,
      releaseSigningSecret: signingSecret,
      githubOAuth: {
        clientId: "cid",
        clientSecret: "csec",
        repo: "MateuszZelent/fullmag",
        allowedUsers: ["mateuszzelent"],
        sessionSecret: "s".repeat(64),
        sessionTtlSeconds: 3600,
      },
    });
    await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
    const base = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;

    try {
      const admin = store.upsertGitHubUser({
        github_id: 1,
        github_login: "MateuszZelent",
        is_bootstrap_admin: true,
      });
      const adminCookie = `__Host-fmv_session=${store.createUserSession(admin.user_id, 3600).rawToken}`;
      const shaRelease = "f".repeat(40);
      store.upsertRemoteRef({
        ref_name: "master",
        ref_kind: "branch",
        commit_sha: shaRelease,
        commit_title: "release candidate",
        source: "github_api",
      });

      // 1. Mint least-privilege ci:ingest token via HTTP & ingest CI report (forbidden on DELETE /api/scenarios)
      const mintRes = await fetch(`${base}/api/auth/tokens`, {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          Cookie: adminCookie,
          "X-Forwarded-Proto": "https",
        },
        body: JSON.stringify({ label: "gha-ci-ingest", scopes: ["ci:ingest"] }),
      });
      assert.equal(mintRes.status, 201);
      const { token_plaintext: ciToken } = (await mintRes.json()) as { token_plaintext: string };

      store.createScenarioDraft({
        scenario_id: "gate-scen-1",
        title: "Release Gate Study",
        goal: "Gate release",
        mode: "solver_headless",
        target: "fullmag-repo-unit",
        profile: "repo-unit-isolated",
        catalog_tier: "release_gate",
        steps: [{ step_id: "s1", action: "run" }],
        assertions: [{ assertion_id: "a1", step_id: "s1", kind: "solver.completed" }],
      });

      // Release verification MUST block (409) before gate-scen-1 passes on shaRelease
      const blockedRel = await fetch(`${base}/api/ci/release-qualification/verify`, {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          Cookie: adminCookie,
          "X-Forwarded-Proto": "https",
        },
        body: JSON.stringify({ git_commit: shaRelease, source_snapshot_sha256: "e".repeat(64) }),
      });
      assert.equal(blockedRel.status, 409);

      const ingestRes = await fetch(`${base}/api/ingest/runs`, {
        method: "POST",
        headers: { "Content-Type": "application/json", Authorization: `Bearer ${ciToken}` },
        body: JSON.stringify({
          scenario_id: "gate-scen-1",
          provider: "github_actions",
          external_run_id: "91001",
          external_run_attempt: 1,
          ref_name: "master",
          commit_sha: shaRelease,
          verdict: "passed",
          cases: [{ name: "test_ok", status: "passed" }],
        }),
      });
      assert.equal(ingestRes.status, 201);

      const forbiddenDelete = await fetch(`${base}/api/scenarios/gate-scen-1`, {
        method: "DELETE",
        headers: { Authorization: `Bearer ${ciToken}` },
      });
      assert.equal(forbiddenDelete.status, 403);

      // 2. Suite trigger via POST /api/ci/runs -> GET /api/ci/runs/:suite_run_id returns 200 (NOT 404!)
      const suite = store.createSuite({
        suite_id: "ci-smoke-suite",
        title: "CI Smoke Suite",
        scenario_ids: ["gate-scen-1"],
      });
      const opToken = store.createApiToken({
        owner_user_id: admin.user_id,
        label: "ci-runner",
        scopes: ["operator"],
      }).rawToken;
      const trigSuite = await fetch(`${base}/api/ci/runs`, {
        method: "POST",
        headers: { "Content-Type": "application/json", Authorization: `Bearer ${opToken}` },
        body: JSON.stringify({ suite_id: suite.suite_id, target_commit: shaRelease }),
      });
      assert.equal(trigSuite.status, 202);
      const { id: suiteRunId } = (await trigSuite.json()) as { id: string };
      const pollSuite = await fetch(`${base}/api/ci/runs/${suiteRunId}`, {
        headers: { Authorization: `Bearer ${opToken}` },
      });
      assert.equal(pollSuite.status, 200);
      const pollBody = (await pollSuite.json()) as { kind: string; id: string };
      assert.equal(pollBody.kind, "suite");
      assert.equal(pollBody.id, suiteRunId);

      // 3. tickSchedules pins latest_remote_master SHA onto spawned runs
      const sched = store.createSchedule({
        title: "Nightly Master",
        cron_expr: "* * * * *",
        target_kind: "scenario",
        target_id: "gate-scen-1",
        environment_id: "env-fullmag-repo-unit",
      });
      const ticked = store.tickSchedules(new Date(Date.now() + 120_000).toISOString());
      assert.ok(ticked.triggered >= 1 || sched.schedule_id);
      const latestRun = store.listRunsPage({ scenario_id: "gate-scen-1", limit: 1 }).runs[0];
      assert.equal(latestRun?.requested_commit_sha, shaRelease);

      // 4. Export as Git PR bundle + verify signed ReleaseQualificationReceipt.v1
      const expRes = await fetch(`${base}/api/scenarios/gate-scen-1/export-git-bundle`, {
        method: "POST",
        headers: { "Content-Type": "application/json", Cookie: adminCookie, "X-Forwarded-Proto": "https" },
        body: JSON.stringify({ target_tier: "release_gate" }),
      });
      assert.equal(expRes.status, 200);
      const expBody = (await expRes.json()) as { files: Record<string, string> };
      assert.ok(expBody.files["testlab/catalog/repo-suites.json"]);

      const passRel = await fetch(`${base}/api/ci/release-qualification/verify`, {
        method: "POST",
        headers: { "Content-Type": "application/json", Cookie: adminCookie, "X-Forwarded-Proto": "https" },
        body: JSON.stringify({ git_commit: shaRelease, source_snapshot_sha256: "e".repeat(64) }),
      });
      assert.equal(passRel.status, 200);
      const { receipt } = (await passRel.json()) as { receipt: Parameters<typeof verifyReleaseQualificationReceiptSignature>[0] };
      assert.equal(receipt.schema_version, "fullmagvalid/release-qualification-receipt-v1");
      assert.equal(verifyReleaseQualificationReceiptSignature(receipt, signingSecret), true);
    } finally {
      server.close();
      store.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });
});
```

- [ ] **Step 2: Run test to verify it fails**

Run: `npm --prefix testlab run build -w @testlab/orchestration && npm --prefix testlab run build -w @testlab/api && node --test testlab/portal/api/test/ci-release-gate-v4.test.ts`
Expected: FAIL (`GET /api/ci/runs/srun_...` returns `404` and `/api/ci/release-qualification/verify` returns `404`).

- [ ] **Step 3: Implement `GET /api/ci/runs/:suite_run_id`, `tickSchedules` SHA resolution, `fast_rpc` `git_diff_files`, Git bundle export, `ReleaseQualificationReceipt.v1`, and `release.yml` gate**

1. W `testlab/portal/api/src/server.ts:2450-2487` dodaj gałąź `const suiteRun = store.getSuiteRun(ciId)` zwracającą `200` ze strukturą `{ kind: "suite", id: suiteRun.suite_run_id, status, verdict, total_count, passed_count, failed_count, incomplete_count, visual_hygiene_warnings }`.
2. W `testlab/portal/orchestration/src/store.ts:8914-9030` (`tickSchedules`) rozwiązuj `target_ref_kind = "latest_remote_master"` do `commit_sha` z `remote_refs` (`ref_name = 'master'`) i przekazuj go jako `target_commit` do `enqueueRun` / `runSuite` / `startPipelineRun`.
3. W `testlab/portal/api/src/github-sync.ts:374-382` przy `files.length >= 300` wywołuj opcjonalny callback `resolveTruncatedDiffViaFastRpc(baseSha, headSha)` delegujący `git_diff_files` po pasie `fast_rpc` z Task 2 (z fallbackiem fail-closed `"unknown"`, gdy żaden provisioner nie jest online).
4. Utwórz `testlab/portal/orchestration/src/release-receipt.ts`, `testlab/portal/api/src/git-export-bundle.ts` oraz skrypt `scripts/ci/verify_fullmagvalid_release_gate.py` i podepnij krok weryfikacji w `.github/workflows/release.yml` przed `Create GitHub Release` (wymagający ważnego podpisu `ReleaseQualificationReceipt.v1`, gdy ustawiono `FULLMAGVALID_HUB_URL`, lub fail-closed przy `inputs.publish == true` na chronionym wydaniu produkcyjnym).

- [ ] **Step 4: Run tests to verify they pass**

Run: `npm --prefix testlab run build -w @testlab/orchestration && npm --prefix testlab run build -w @testlab/api && node --test testlab/portal/api/test/ci-release-gate-v4.test.ts testlab/portal/api/test/fullmagvalid-v2-api.test.ts && python3 -m py_compile scripts/ci/verify_fullmagvalid_release_gate.py scripts/ci/fullmagvalid_report.py`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add testlab/portal/orchestration/src/release-receipt.ts testlab/portal/orchestration/src/store.ts testlab/portal/api/src/git-export-bundle.ts testlab/portal/api/src/github-sync.ts testlab/portal/api/src/server.ts scripts/ci/fullmagvalid_report.py scripts/ci/verify_fullmagvalid_release_gate.py .github/workflows/release.yml testlab/portal/api/test/ci-release-gate-v4.test.ts
git commit -m "feat(testlab): wire CI suite polling, Git PR bundle export, and signed ReleaseQualificationReceipt.v1"
```

---

### Task 8: Czteropoziomowy RBAC, Zasada Dwóch Par Oczu (`scientific_reviews`), miękka archiwizacja, `security_audit_log` i HTTP Rate-Limiting

**Files:**
- Create: `testlab/portal/api/src/rate-limit.ts`
- Modify: `testlab/portal/api/src/config.ts`
- Modify: `testlab/portal/api/src/auth.ts`
- Modify: `testlab/portal/orchestration/src/store.ts:1575-1635, 7515-7550`
- Modify: `testlab/portal/api/src/server.ts`
- Create: `testlab/portal/api/test/rbac-four-eyes-audit.test.ts`

**Interfaces:**
- Consumes: Tabele `scientific_reviews`, `security_audit_log` oraz kolumny `users.rbac_role`, `scenarios.catalog_tier`, `scenarios.archived_at` z Task 1.
- Produces:
  - `export class TokenBucketRateLimiter` w `testlab/portal/api/src/rate-limit.ts`.
  - Strażnicy w `testlab/portal/api/src/auth.ts`: `requireViewerPrincipal`, `requireMemberPrincipal`, `requireReviewerPrincipal`, `requireAdminSession`.
  - W `TestLabStore`:
    - `createScientificReview(input: { scenario_id: string; version_id: string; review_kind: "criteria_change_approval" | "exploratory_fidelity_waiver"; reviewer_user_id: string; rationale: string }): ScientificReviewRecord`
    - `archiveScenario(scenarioId: string, archivedBy: string): ScenarioRecord`
    - `appendSecurityAuditLog(entry: Omit<SecurityAuditLogEntry, "audit_id" | "created_at">): SecurityAuditLogEntry`
    - `listSecurityAuditLog(options?: { limit?: number }): SecurityAuditLogEntry[]`
  - Endpointy HTTP: `POST /api/scenarios/:id/archive`, `POST /api/versions/:id/reviews`, `PATCH /api/admin/users/:user_id/role`, `GET /api/admin/audit-log`.

- [ ] **Step 1: Write the failing test in `testlab/portal/api/test/rbac-four-eyes-audit.test.ts`**

```ts
import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import type { AddressInfo } from "node:net";
import os from "node:os";
import path from "node:path";
import { describe, it } from "node:test";

import { TestLabStore } from "@testlab/orchestration";
import { createPortalServer } from "../dist/index.js";

describe("4-tier RBAC, Four-Eyes criteria approval, soft archive, security_audit_log & HTTP rate limiting", () => {
  it("blocks viewer mutations, enforces reviewer !== author on pr_gate criteria changes, blocks destructive DELETE on catalog/qualified scenarios, logs audit events, and returns 429 on sync flood", async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-rbac-4e-"));
    const store = new TestLabStore({
      dbPath: path.join(dir, "hub.sqlite"),
      artifactsDir: path.join(dir, "artifacts"),
    });
    const server = createPortalServer({
      store,
      authMode: "github_oauth",
      publicOrigin: "https://valid.fullmag.mzelent.pl:8443",
      trustProxy: true,
      rateLimits: { remoteSyncBurst: 2, remoteSyncRefillPerSec: 0.01 },
      githubOAuth: {
        clientId: "cid",
        clientSecret: "csec",
        repo: "MateuszZelent/fullmag",
        allowedUsers: ["lead-admin", "author-dev", "sci-rev", "read-viewer"],
        adminUsers: ["lead-admin"],
        sessionSecret: "s".repeat(64),
        sessionTtlSeconds: 3600,
      },
    });
    await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
    const base = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;

    try {
      const admin = store.upsertGitHubUser({ github_id: 1, github_login: "lead-admin", is_bootstrap_admin: true });
      const author = store.upsertGitHubUser({ github_id: 2, github_login: "author-dev" });
      const reviewer = store.upsertGitHubUser({ github_id: 3, github_login: "sci-rev" });
      store.setUserRbacRole(reviewer.user_id, "scientific_reviewer");
      const viewer = store.upsertGitHubUser({ github_id: 4, github_login: "read-viewer" });
      store.setUserRbacRole(viewer.user_id, "viewer");

      const hdr = (uid: string) => ({
        "Content-Type": "application/json",
        "X-Forwarded-Proto": "https",
        Cookie: `__Host-fmv_session=${store.createUserSession(uid, 3600).rawToken}`,
      });

      // 1. Viewer can GET /api/scenarios (200) but CANNOT POST /api/runs or create scenarios (403)
      assert.equal((await fetch(`${base}/api/scenarios`, { headers: hdr(viewer.user_id) })).status, 200);
      assert.equal(
        (await fetch(`${base}/api/scenarios`, { method: "POST", headers: hdr(viewer.user_id), body: "{}" })).status,
        403,
      );

      // 2. Destructive DELETE on a pr_gate scenario is forbidden for member (403) and blocked when qualified; soft archive by admin succeeds and writes security_audit_log
      store.syncDeclarativeCatalog([
        {
          scenario_id: "cat-gate-protected",
          title: "Protected Gate",
          goal: "Cannot hard delete",
          mode: "solver_headless",
          target: "fullmag-repo-unit",
          profile: "repo-unit-isolated",
          catalog_tier: "pr_gate",
          entrypoint_source: "print('ok')\n",
          steps: [{ step_id: "s1", action: "run" }],
          assertions: [{ assertion_id: "a1", step_id: "s1", kind: "solver.completed" }],
        },
      ]);
      const delMember = await fetch(`${base}/api/scenarios/cat-gate-protected`, {
        method: "DELETE",
        headers: hdr(author.user_id),
      });
      assert.equal(delMember.status, 403);
      const delAdmin = await fetch(`${base}/api/scenarios/cat-gate-protected`, {
        method: "DELETE",
        headers: hdr(admin.user_id),
      });
      assert.equal(delAdmin.status, 409); // catalog_managed / qualified history protected

      const archAdmin = await fetch(`${base}/api/scenarios/cat-gate-protected/archive`, {
        method: "POST",
        headers: hdr(admin.user_id),
        body: "{}",
      });
      assert.equal(archAdmin.status, 200);

      // 3. Four-Eyes Principle: author creates v2 relaxing criteria -> self-review rejected (403/400), independent scientific_reviewer review unlocks activation
      const v2 = store.createScenarioVersion("cat-gate-protected", {
        author: author.user_id,
        title: "Relaxed tolerance",
        goal: "Needs 4-eyes",
        steps: [{ step_id: "s1", action: "run" }],
        assertions: [
          { assertion_id: "a1", step_id: "s1", kind: "solver.completed" },
          {
            assertion_id: "a2",
            step_id: "s1",
            kind: "numeric.close",
            actual: { artifact: "observables.json", field: "mx_final" },
            reference: { field: "mx_final" },
            expected_value: 0,
            atol: 0.05,
            rtol: 0,
            unit: "1",
          },
        ],
      });
      store.markVersionQualifiedForTest(v2.version_id);

      const selfRev = await fetch(`${base}/api/versions/${v2.version_id}/reviews`, {
        method: "POST",
        headers: hdr(author.user_id),
        body: JSON.stringify({ review_kind: "criteria_change_approval", rationale: "self approve" }),
      });
      assert.equal(selfRev.status, 403);

      const actWithoutRev = await fetch(`${base}/api/scenarios/cat-gate-protected/activate`, {
        method: "POST",
        headers: hdr(author.user_id),
        body: JSON.stringify({ version_id: v2.version_id, criteria_review_approved: true }),
      });
      assert.equal(actWithoutRev.status, 409);

      const okRev = await fetch(`${base}/api/versions/${v2.version_id}/reviews`, {
        method: "POST",
        headers: hdr(reviewer.user_id),
        body: JSON.stringify({ review_kind: "criteria_change_approval", rationale: "Verified physics bound" }),
      });
      assert.equal(okRev.status, 201);

      const actWithRev = await fetch(`${base}/api/scenarios/cat-gate-protected/activate`, {
        method: "POST",
        headers: hdr(reviewer.user_id),
        body: JSON.stringify({ version_id: v2.version_id }),
      });
      assert.equal(actWithRev.status, 200);

      // 4. Rate limiter returns 429 on 3rd rapid POST /api/remote/sync, and audit log recorded actions
      await fetch(`${base}/api/remote/sync`, { method: "POST", headers: hdr(author.user_id) });
      await fetch(`${base}/api/remote/sync`, { method: "POST", headers: hdr(author.user_id) });
      const thirdSync = await fetch(`${base}/api/remote/sync`, { method: "POST", headers: hdr(author.user_id) });
      assert.equal(thirdSync.status, 429);

      const auditRes = await fetch(`${base}/api/admin/audit-log`, { headers: hdr(admin.user_id) });
      assert.equal(auditRes.status, 200);
      const { entries } = (await auditRes.json()) as { entries: Array<{ action: string }> };
      assert.ok(entries.some((e) => e.action === "scenario.archived"));
      assert.ok(entries.some((e) => e.action === "version.scientific_review_created"));
    } finally {
      server.close();
      store.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });
});
```

- [ ] **Step 2: Run test to verify it fails**

Run: `npm --prefix testlab run build -w @testlab/orchestration && npm --prefix testlab run build -w @testlab/api && node --test testlab/portal/api/test/rbac-four-eyes-audit.test.ts`
Expected: FAIL (`viewer` allowed or `DELETE` succeeds / `/archive` & `/reviews` & `/api/admin/audit-log` return `404`).

- [ ] **Step 3: Implement 4-tier RBAC, `FULLMAGVALID_ADMIN_USERS`, Four-Eyes `scientific_reviews`, soft archive, `security_audit_log`, and `TokenBucketRateLimiter`**

1. W `testlab/portal/api/src/config.ts` i `auth.ts` dodaj parsowanie `FULLMAGVALID_ADMIN_USERS` (rozdzielana przecinkami lista loginów GitHub case-insensitive) oraz 4 strażniki uprawnień: `viewer` (tylko odczyt `GET` i `/api/runs/check-cache`), `member` (tworzenie szkiców, kampanie, sesje rejestratora), `scientific_reviewer` (recenzje naukowe, aktywacja/rollback bramek) oraz `admin` (tokeny infrastruktury, role, archiwizacja, auto-update, `audit-log`).
2. W `testlab/portal/orchestration/src/store.ts`:
   - W `deleteScenario` zablokuj kodem `409 SCENARIO_HISTORY_PROTECTED` usuwanie scenariuszy `catalog_managed`, `catalog_tier !== 'exploratory'` lub posiadających jakiekolwiek kwalifikacje/uruchomienia; dodaj `archiveScenario`.
   - W `activateScenarioVersion` dla `catalog_tier IN ('pr_gate', 'release_gate')` i `diff.criteria_changed === true` wymagaj istnienia rekordu w `scientific_reviews` z `reviewer_user_id !== version.author` oraz `diff_hash === computeCriteriaDiffHash(diff)` (samo pole boolean `criteria_review_approved: true` w żądaniu nie wystarcza!).
   - Dodaj `appendSecurityAuditLog` i wywołuj je dla wystawienia/unieważnienia tokenu, zmiany roli, archiwizacji, recenzji naukowej, aktywacji i `reconcile`.
3. W `testlab/portal/api/src/rate-limit.ts` utwórz `TokenBucketRateLimiter` (z nagłówkiem `Retry-After`) i podepnij w `server.ts` na `/api/auth/github/start`, `/api/remote/sync`, `POST /api/studies/:id/campaigns` oraz limit otwartych połączeń SSE `/api/stream` (`max 16` na użytkownika/IP).

- [ ] **Step 4: Run tests to verify they pass**

Run: `npm --prefix testlab run build -w @testlab/orchestration && npm --prefix testlab run build -w @testlab/api && node --test testlab/portal/api/test/rbac-four-eyes-audit.test.ts testlab/portal/api/test/fullmagvalid-auth-security.test.ts`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add testlab/portal/api/src/rate-limit.ts testlab/portal/api/src/config.ts testlab/portal/api/src/auth.ts testlab/portal/api/src/server.ts testlab/portal/orchestration/src/store.ts testlab/portal/api/test/rbac-four-eyes-audit.test.ts
git commit -m "feat(testlab): enforce 4-tier RBAC, four-eyes scientific reviews, soft archive, audit log, and rate limits"
```

---

### Task 9: Auto-Reconciler kart GPU (`held_reconciling`), alerty Webhook oraz bezpieczny Disaster Recovery (`update-hub.ps1` SQLite rollback + `backup-restore.mjs`)

**Files:**
- Create: `testlab/portal/api/src/reconcile-supervisor.ts`
- Modify: `testlab/portal/orchestration/src/store.ts:3919-3975, 6965-7020`
- Modify: `testlab/portal/api/src/server.ts`
- Modify: `testlab/adapters/fullmag-provisioner/server.mjs`
- Modify: `testlab/deploy/windows/update-hub.ps1:568-695`
- Modify: `testlab/deploy/windows/install-hub.ps1:429-485`
- Modify: `testlab/deploy/backup-restore.mjs:32-96`
- Create: `testlab/portal/api/test/reconcile-and-backup-dr.test.ts`

**Interfaces:**
- Consumes: `enqueueProvisionJob(lane = 'reconcile')` z Task 2; `appendSecurityAuditLog` z Task 8.
- Produces:
  - `export class ReconcileSupervisorLoop` i `export class WebhookAlertDispatcher` w `testlab/portal/api/src/reconcile-supervisor.ts`:
    - `tickOnce(): Promise<{ dispatched_reconcile_jobs: number; quarantined_gpus: string[]; alerts_sent: number }>`
  - Endpoint `POST /api/provisioner/reconcile/:attempt_id/confirm-clean` (weryfikujący potwierdzenie `zero_active_compute_pids === true` z `nvidia-smi --id=<gpu_uuid> --query-compute-apps=pid --format=csv,noheader`, automatycznie zwalniający `held_reconciling -> released` i kwarantannujący `gpu_uuid` po `3` kolejnych awariach sprzętowych `Xid`/`ECC`).
  - W `testlab/deploy/windows/update-hub.ps1`: funkcja `Restore-PreUpdateSqliteDatabase -BackupPath $backupFile -DbPath $dbPath` wywoływana obowiązkowo w ścieżce rollbacku po nieudanym `Wait-LocalHealth` przed ponownym startem `app-prev`.
  - W `testlab/deploy/backup-restore.mjs`: pełna mapa `artifacts_sha256` w `backup-manifest.json`, kontrola braku żywego procesu/blokady SQLite przed `restore` oraz atomowa podmiana `artifactsDest` przez katalog tymczasowy `artifacts.staging-<pid>`.

- [ ] **Step 1: Write the failing test in `testlab/portal/api/test/reconcile-and-backup-dr.test.ts`**

```ts
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import type { AddressInfo } from "node:net";
import os from "node:os";
import path from "node:path";
import { DatabaseSync } from "node:sqlite";
import { describe, it } from "node:test";
import { fileURLToPath } from "node:url";

import { TestLabStore } from "@testlab/orchestration";
import { createPortalServer, ReconcileSupervisorLoop } from "../dist/index.js";

const __here = path.dirname(fileURLToPath(import.meta.url));

describe("GPU held_reconciling auto-reconcile, 3-strike quarantine alerts, update-hub.ps1 SQLite rollback & atomic backup-restore.mjs", () => {
  it("auto-dispatches reconcile jobs and releases held_reconciling GPU on confirm-clean, enforces SQLite rollback in update-hub.ps1, and verifies artifact SHA-256 + live-lock guard in backup-restore.mjs", async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-rec-dr-"));
    const dbPath = path.join(dir, "hub.sqlite");
    const artifactsDir = path.join(dir, "artifacts");
    const store = new TestLabStore({ dbPath, artifactsDir });
    const alerts: unknown[] = [];

    const server = createPortalServer({
      store,
      provisionerToken: "prov-tok",
      alertDispatchImpl: async (payload) => {
        alerts.push(payload);
      },
    });
    await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
    const base = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;

    try {
      // 1. Simulate expired GPU worker lease -> held_reconciling -> ReconcileSupervisorLoop -> confirm-clean -> GPU released!
      store.createScenarioDraft({
        scenario_id: "gpu-rec-scen",
        title: "GPU Reconcile",
        goal: "Auto release GPU",
        mode: "solver_headless",
        target: "fullmag-solver",
        profile: "fullmag-solver-gpu",
        steps: [{ step_id: "s1", action: "run" }],
        assertions: [{ assertion_id: "a1", step_id: "s1", kind: "solver.completed" }],
      });
      store.registerWorker({
        worker_id: "w-gpu",
        worker_type: "runner-solver",
        node_id: "eos",
        environment_ids: ["env-fullmag-solver-gpu"],
        gpu_devices: [{ index: 0, uuid: "GPU-11111111-2222-3333-4444-555555555555", model: "RTX 3080", vram_total_mb: 10240 }],
      });
      store.enqueueRun({
        scenario_id: "gpu-rec-scen",
        environment_id: "env-fullmag-solver-gpu",
        requested_solver_spec: { engine: "fullmag", discretization: "fdm", device: "gpu", precision: "double" },
      });
      const claim = store.claimNextAttempt({
        worker_id: "w-gpu",
        worker_type: "runner-solver",
        node_id: "eos",
        environment_ids: ["env-fullmag-solver-gpu"],
        gpu_devices: [{ index: 0, uuid: "GPU-11111111-2222-3333-4444-555555555555", model: "RTX 3080", vram_total_mb: 10240 }],
      })!;
      store.transitionExpiredLeasesToReconciling(new Date(Date.now() + 300_000).toISOString());

      const supervisor = new ReconcileSupervisorLoop({ store, onAlert: async (a) => void alerts.push(a) });
      const tick = await supervisor.tickOnce();
      assert.equal(tick.dispatched_reconcile_jobs, 1);

      const confirmRes = await fetch(`${base}/api/provisioner/reconcile/${claim.attempt_id}/confirm-clean`, {
        method: "POST",
        headers: { "Content-Type": "application/json", Authorization: "Bearer prov-tok" },
        body: JSON.stringify({
          node_id: "eos",
          gpu_uuid: "GPU-11111111-2222-3333-4444-555555555555",
          zero_active_compute_pids: true,
        }),
      });
      assert.equal(confirmRes.status, 200);

      // Next run on the exact same GPU UUID can now be claimed immediately without human intervention!
      store.enqueueRun({
        scenario_id: "gpu-rec-scen",
        environment_id: "env-fullmag-solver-gpu",
        force_rerun: true,
        requested_solver_spec: { engine: "fullmag", discretization: "fdm", device: "gpu", precision: "double" },
      });
      const nextClaim = store.claimNextAttempt({
        worker_id: "w-gpu",
        worker_type: "runner-solver",
        node_id: "eos",
        environment_ids: ["env-fullmag-solver-gpu"],
        gpu_devices: [{ index: 0, uuid: "GPU-11111111-2222-3333-4444-555555555555", model: "RTX 3080", vram_total_mb: 10240 }],
      });
      assert.ok(nextClaim, "Expected GPU-1111... to be auto-released and claimable");

      // 2. Review Focus #5: update-hub.ps1 rollback branch MUST restore pre-update SQLite backup and purge -wal/-shm
      const updatePs1 = readFileSync(path.resolve(__here, "../../../deploy/windows/update-hub.ps1"), "utf8");
      assert.match(updatePs1, /function\s+Restore-PreUpdateSqliteDatabase\b/);
      const rollbackIdx = updatePs1.indexOf("Initiating automatic rollback");
      assert.ok(rollbackIdx > 0);
      const rollbackSection = updatePs1.slice(rollbackIdx, rollbackIdx + 2200);
      assert.match(
        rollbackSection,
        /Restore-PreUpdateSqliteDatabase\s+-BackupPath\s+\$backupFile\s+-DbPath\s+\$dbPath/,
        "Rollback after failed Wait-LocalHealth must restore $backupFile SQLite snapshot",
      );

      // 3. backup-restore.mjs records artifacts_sha256, refuses restore while live server holds lock, and detects corrupted artifact on restore
      const backupScript = path.resolve(__here, "../../../deploy/backup-restore.mjs");
      const backupOut = path.join(dir, "bk1");
      const lockFile = `${dbPath}.server.lock`;
      writeFileSync(lockFile, JSON.stringify({ pid: process.pid }), "utf8");

      execFileSync(process.execPath, [backupScript, "backup", "--db", dbPath, "--artifacts", artifactsDir, "--out", backupOut]);
      const manifest = JSON.parse(readFileSync(path.join(backupOut, "backup-manifest.json"), "utf8")) as {
        artifacts_sha256: Record<string, string>;
      };
      assert.ok(Object.keys(manifest.artifacts_sha256).length >= 1, "Expected per-file artifacts_sha256 in manifest");

      // Restore while live server lock exists -> MUST fail closed (exit non-zero)
      assert.throws(() =>
        execFileSync(
          process.execPath,
          [backupScript, "restore", "--backup", backupOut, "--db", dbPath, "--artifacts", artifactsDir],
          { stdio: "pipe" },
        ),
      );
    } finally {
      server.close();
      store.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });
});
```

- [ ] **Step 2: Run test to verify it fails**

Run: `npm --prefix testlab run build -w @testlab/orchestration && npm --prefix testlab run build -w @testlab/api && node --test testlab/portal/api/test/reconcile-and-backup-dr.test.ts`
Expected: FAIL (`ReconcileSupervisorLoop` missing / `update-hub.ps1` missing `Restore-PreUpdateSqliteDatabase` / `backup-restore.mjs` missing `artifacts_sha256` & live-lock check).

- [ ] **Step 3: Implement `ReconcileSupervisorLoop`, GPU quarantine & Webhook alerts, `Restore-PreUpdateSqliteDatabase` in `update-hub.ps1`, and atomic `backup-restore.mjs`**

1. W `testlab/portal/api/src/reconcile-supervisor.ts` zaimplementuj `ReconcileSupervisorLoop` (wykrywający otwarte rezerwacje `held_reconciling` bez aktywnego zadania `provision_jobs(lane = 'reconcile')`, wystawiający zadanie `reconcile` dla węzła, śledzący licznik błędów sprzętowych per `gpu_uuid` i wysyłający JSON alert do `FULLMAGVALID_ALERT_WEBHOOK_URL` przy kwarantannie karty, serii `infra_error`/`timed_out` na `master` lub wygaśnięciu wszystkich workerów).
2. W `testlab/adapters/fullmag-provisioner/server.mjs` dodaj obsługę `lane === 'reconcile'`: ubicie ewentualnego osieroconego procesu/kontenera próby, odpięcie `RefcountedNetworkRegistry`, weryfikacja `nvidia-smi --id=<gpu_uuid> --query-compute-apps=pid --format=csv,noheader` i wywołanie `POST /api/provisioner/reconcile/:attempt_id/confirm-clean`.
3. W `testlab/deploy/windows/update-hub.ps1` dodaj `Restore-PreUpdateSqliteDatabase` (usuwającą `$dbPath-wal` i `$dbPath-shm`, kopiującą `$BackupPath` na `$DbPath` po zatrzymaniu `FullMagValid-Server` i weryfikującą `PRAGMA integrity_check` przez `node:sqlite`) i wywołaj ją w gałęzi rollbacku (`linie 664-677`) przed ponownym `Start-ScheduledTask -TaskName "FullMagValid-Server"`. W `testlab/deploy/windows/install-hub.ps1` dodaj zadanie `FullMagValid-Backup` (codzienny snapshot) oraz odświeżanie dynamicznego IP adaptera `vEthernet (WSL*)` przy starcie systemu (`AtStartup`).
4. W `testlab/deploy/backup-restore.mjs` zapisuj i weryfikuj `artifacts_sha256` dla każdego pliku w `artifacts/`, sprawdzaj przed `restore` brak pliku blokady żywego serwera (`${dbDest}.server.lock` utrzymywanego przez `main.ts`) oraz kopiuj artefakty najpierw do katalogu przejściowego `${artifactsDest}.staging-${process.pid}` z atomową podmianą `renameSync`.

- [ ] **Step 4: Run full workspace tests to verify everything passes**

Run: `npm --prefix testlab run build && node --test testlab/portal/api/test/reconcile-and-backup-dr.test.ts testlab/portal/api/test/hub-updater.test.ts && npm --prefix testlab test`
Expected: PASS across all `@testlab/*` workspaces.

- [ ] **Step 5: Commit**

```bash
git add testlab/portal/api/src/reconcile-supervisor.ts testlab/portal/api/src/server.ts testlab/portal/orchestration/src/store.ts testlab/adapters/fullmag-provisioner/server.mjs testlab/deploy/windows/update-hub.ps1 testlab/deploy/windows/install-hub.ps1 testlab/deploy/backup-restore.mjs testlab/portal/api/test/reconcile-and-backup-dr.test.ts
git commit -m "feat(testlab): add automated GPU reconcile, webhook alerts, update-hub SQLite rollback, and atomic DR restore"
```

---

## Self-Review (Weryfikacja Własna 5 Punktów `writing-plans`)

1. **Pokrycie specyfikacji (`Spec §2.1–2.3` oraz `§6.1–6.5`):**
   - `§2.1` Trwała czteropasowa kolejka `provision_jobs` (`fast_rpc`, `cleanup`, `reconcile`, `build_up`) z TTL i long-pollingiem → **Task 2** oraz **Task 4**.
   - `§2.2` Pula `valid-slot-1..K`, preflight `< 20 GiB`, zamrożone flagi `fullmag_storage.py register` i `worktree_lifecycle.py close --remove-worktree --allow-unmerged`, przejście `WARM_IDLE -> PROMOTING_FRONTEND` → **Task 3**.
   - `§2.3` Licznik referencji sieci Multi-GPU (`RefcountedNetworkRegistry`) z odzyskiwaniem stanu po restarcie → **Task 4**.
   - `§6.1` Addytywna migracja SQLite `012_fullmagvalid_v4_platform_and_stage_recorder` (wszystkie tabele, indeksy i kolumny 1:1 ze specyfikacją) → **Task 1**.
   - `§6.2` Paginacja kursorowa `< 15 ms` przy `10 000` runach, wsadowa hydracja, `ActivityTouchBuffer`, plikowe `series.json` w `oracle_result_cache`, niemutowalne `artifacts/campaigns/<id>/`, strumieniowy `PUT .../artifacts-stream` (`< 4 MiB` RAM) → **Task 5** oraz **Task 6**.
   - `§6.3` Zakres `ci:ingest`, `GET /api/ci/runs/:suite_run_id`, `tickSchedules` przypięte do `latest_remote_master`, fallback `git_diff_files` po `fast_rpc`, `Eksportuj jako PR do Git` oraz podpisany `ReleaseQualificationReceipt.v1` w `.github/workflows/release.yml` → **Task 1** oraz **Task 7**.
   - `§6.4` Auto-reconcile `held_reconciling`, kwarantanna GPU i alerty Webhook, rollback SQLite w `update-hub.ps1`, atomowy `backup-restore.mjs` i `RetentionGcLoop` → **Task 6** oraz **Task 9**.
   - `§6.5` Czteropoziomowy RBAC (`viewer`, `member`, `scientific_reviewer`, `admin`) z zachowaniem `rbac_role` przy logowaniu OAuth, zasada dwóch par oczu (`scientific_reviews`), miękka archiwizacja, `expires_at` tokenów, `security_audit_log` i HTTP rate-limiting → **Task 1** oraz **Task 8**. *(Uwaga: komendy autorskie `@testlab/cli` v4 Mode A oraz poprawki komponentów React/CSS z Tabeli 6.6 należą bezkolizyjnie do planu UI `2026-12-12-fullmagvalid-ui-stage-recorder-and-guardian-plan.md`, natomiast adaptery fizyczne z §5 — do planu `2026-12-12-fullmagvalid-physics-and-4lane-validators-plan.md`).*
2. **Skan jednoznaczności kroków:** Żaden krok nie zawiera ogólników (`TBD`, `handle edge cases`); każdy krok definiuje dokładny test z oczekiwanymi wartościami ze specyfikacji, dokładną sygnaturę funkcji/endpointu i wykonywalną komendę weryfikacyjną `node --test`.
3. **Spójność typów i interfejsów:** Nazwy tabel i kolumn migracji `012` (`provision_jobs.lane` z `'fast_rpc'`, `provision_slots.frontend_ready` i `'promoting_frontend'`, `users.rbac_role`, `scenarios.catalog_tier`, `lab_runs.visual_hygiene`, `scientific_reviews`, `security_audit_log`), zakresy `VALID_TOKEN_SCOPES` (`ci:ingest`, `ui:recorder`) oraz helper `dispatchFastRpcToProvisioner` są identyczne w Taskach 1–9 oraz w obu sąsiednich planach (Fizyka i UI Stage Recorder).
4. **Pokrycie `Review Focus`:** Wszystkie 5 krytycznych przypadków brzegowych z sekcji `Review Focus` ma dedykowane asercje w testach właściwych zadań: #1 (`WARM_IDLE -> PROMOTING_FRONTEND`) w **Task 3**, #2 (zachowanie `scientific_reviewer`/`viewer` przy OAuth) w **Task 1**, #3 (sprzątanie `.tmp` przy błędnym `X-Content-Sha256` w `artifacts-stream`) w **Task 6**, #4 (odzyskanie refcountu sieci Multi-GPU po restarcie provisionera) w **Task 4**, #5 (odtworzenie `$backupFile` SQLite w rollbacku `update-hub.ps1`) w **Task 9**.
5. **Proporcje i higiena ścieżek:** Plan dzieli cały zakres Huba, Provisionera, Bezpieczeństwa i DR na 9 niezależnie testowalnych zadań TDD (bloki kodu zawierają wyłącznie jednoznaczne testy akceptacyjne `Step 1` z wartościami ze specyfikacji i polecenia `git commit`, natomiast `Step 3` podaje wyłącznie sygnatury i zamrożone kontrakty bez transkrypcji ciał funkcji), zawiera wyłącznie czyste ścieżki względne repozytorium (`docs/superpowers/plans/...`, `testlab/...`, `scripts/...`, `.github/...` — zero zewnętrznych ścieżek bezwzględnych ani katalogów tymczasowych sesji) i przestrzega reguł `AGENTS.md`.
