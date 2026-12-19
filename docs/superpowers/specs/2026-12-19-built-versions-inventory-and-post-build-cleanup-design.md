# Projekt: Widoczność zbudowanych wersji Fullmaga, batchowe zlecanie testów i automatyczne sprzątanie pobuildowe (Wariant A)

**Data:** 2026-12-19 *(po zatwierdzeniu i rozszerzeniu o batchowe zlecanie testów z listy buildów)*
**Zakres:** `testlab/contracts`, `testlab/portal/orchestration`, `testlab/portal/api`, `testlab/portal/web`, `testlab/adapters/fullmag-provisioner`
**Zasada bezpieczeństwa:** Zero zmian w rdzeniu `scripts/docker_volume_dev.py` i `docker/all-in-one/backend_dev.py`; pełna zgodność z `AGENTS.md` i wytycznymi *Modern Web Guidance*.

---

## 1. Problem i cel

Przy aktywnym rozwoju `master` każde wybranie celu `Najnowszy origin/master` na nowym commicie może uruchamiać pełną ~90–110-minutową kompilację backendu, podczas gdy na stacji wykonawczej (`eos`) mogą już istnieć:
1. **Rozgrzany slot** (`valid-slot-1..K` w `warm_idle` / `leased` — gotowy w **~5 s**),
2. **Gotowy czysty pakiet w pamięci podręcznej** (`fullmag-shared-packages-v1/artifacts` — reużycie przez hardlinki w **~30 s**, bez kompilacji C++/CUDA).

Dodatkowo przy zlecaniu regresji (np. wszystkich testów UI) użytkownik potrzebuje **batchowego zlecania zadań** z katalogu: zaznaczenia dowolnego podzbioru (lub wszystkich widocznych) testów, wybrania jednej wersji Fullmaga z kolorowo oznaczonej listy (zbudowane vs wymagające zbudowania) oraz gwarancji, że wszystkie testy z serii korzystają z jednego, zamrożonego commita i wspólnego rozgrzanego slotu (maksymalnie 1 build zamiast N buildów).

**Cele wdrożenia:**
1. Natychmiastowy status gotowości wybranej rewizji w UI (**Rozgrzany slot** 🟢 / **Zbudowany w cache** 🔵 / **Inny profil CUDA lub dirty** 🟡 / **Wymaga zbudowania** 🟡).
2. Czytelna lista już zbudowanych wersji Fullmaga w selektorze rewizji (`TargetRevisionBar`), pasku batchowego zlecania (`Catalog`) oraz tabeli zasobów (`Środowiska`), z 1-klikowym wyborem gotowego SHA.
3. **Batchowe zlecanie testów** (`POST /api/runs/batch` + wielokrotny wybór w `Catalog.tsx`): jedno rozwiązanie rewizji do zamrożonego 40-znakowego `target_commit`, wspólny build dla całej serii (Test 1 przygotowuje/reużywa slot, testy 2..N natychmiast reużywają rozgrzany slot `warm_idle`).
4. **Automatyczne sprzątanie natychmiast po cyklu nowego builda** z limitem **maksymalnie 3 najnowszych zbudowanych wersji** na dysku (`~18 GB` w `fullmag-shared-packages-v1`) oraz czyszczeniem przejściowych artefaktów i nieużywanych obrazów slotów, przy zachowaniu chronionych wolumenów współdzielonych (`fullmag-shared-cargo-v1`, `fullmag-shared-pnpm-v1`, 2 najnowszych `fullmag/development-*:inputs-*`).

---

## 2. Kontrakty danych, SQLite, API i SSE

### 2.1. Typy w `@testlab/contracts` (`testlab/contracts/src/types.ts`)
- `BuiltPackageRecord`, `SharedCacheVolumeStatus`, `PostBuildCleanupReport`, `NodeBuildInventorySnapshot`
- `BatchRunRequest`, `BatchRunResponse`
- Rozszerzenie `PortalStreamMessage["type"]` o `"provisioner.slots_updated"` i `"provisioner.builds_updated"`.

### 2.2. Migracja SQLite `017_node_build_inventory`
- Tabela `node_build_inventories (node_id TEXT PRIMARY KEY, snapshot_json TEXT NOT NULL, updated_at TEXT NOT NULL)`.
- W `store.ts`: `upsertNodeBuildInventory`, `listNodeBuildInventories`, `notifyProvisionSlotsUpdated`, `enqueueBatchRuns`.
- Ochrona w `expireStaleProvisionLeases`: pomijanie generowania `reconcile` dla bezpróbowych zadań administracyjnych `cleanup` (`payload.action === "evict_slot" || "cleanup_build_cache"`), plus zabezpieczenie `executeReconcileJob` przed `forceEvict` na slocie `leased` bez `attempt_id`.

### 2.3. Endpointy HTTP (`testlab/portal/api/src/server.ts`)
- `POST /api/provisioner/builds/sync` — token provisionera (`isProvisionerMachineRoute`), zapis migawki + SSE `provisioner.builds_updated`.
- `GET /api/provisioner/builds` — dokładne dopasowanie ścieżki (jak `GET /api/provisioner/slots`: provisioner / API token / sesja użytkownika) → `{ slots, inventories, max_built_versions_default: 3 }`.
- `POST /api/provisioner/slots/sync` — zachowany kontrakt + jedna emisja SSE `provisioner.slots_updated` po partii.
- `POST /api/provisioner/slots/:slotId/evict` — wyłącznie `auth.requireAdminSession(req)` → zadanie `cleanup` (`action: "evict_slot"`).
- `POST /api/provisioner/builds/cleanup` — wyłącznie `auth.requireAdminSession(req)` → zadanie `cleanup` (`action: "cleanup_build_cache"`).
- `POST /api/runs/batch` — sesja member/admin lub API token z prawem zapisu (odrzuca read-only `viewer`): raz rozwiązuje `target_ref_kind` przez `githubRemoteSync.resolveTargetRevision`, mrozi jeden 40-znakowy `target_commit`, dla pierwszego dziecka respektuje `provision_mode`, dla dzieci 2..N wymusza `"reuse_or_build"`, i kolejkuje wszystkie wybrane scenariusze z deterministycznymi kluczami idempotencji.

---

## 3. Provisioner (`build-inventory.mjs`, `slot-pool.mjs`, `server.mjs`)

- **Skanowanie read-only:** `compose_source_identity(main_repo)["project_id"]` + `shared_volume_names(project_id)` + `configured_toolchain_environment(main_repo)` + `_selected_dev_cuda_target`. Przed każdym montowaniem fail-closed `docker volume inspect` sprawdzające istnienie i etykiety `com.fullmag.shared-build-storage.*`. Szybka ścieżka wyłącznie przez `^fullmag-worktree-valid-slot-[0-9]+-[0-9a-f]{16}-backend-1$`, fallback przez izolowany kontener `--rm --user 65532:65532 --network none --read-only --cap-drop ALL --security-opt no-new-privileges:true --pids-limit 64 --memory 256m -e NVIDIA_VISIBLE_DEVICES=void` z najnowszym lokalnym tagiem `fullmag/development-backend:inputs-*`. Wykrywa `source_dirty` i niezgodne `cuda_architectures`.
- **Automatyczne sprzątanie pobuildowe (`max 3 wersje`):** flaga `pendingPostBuildCleanup` ustawiana wyłącznie przy świeżym buildzie (`reusedWarmSlot === false` w `#completeFreshPreparation`), wyzwalana asynchronicznie pod `withCleanupLock` po przejściu slotu w `warm_idle` lub po `evictSlot` (bez zakłócania pomiarów biegnącego testu i bez wyścigu z `FULLMAG_AUTO_CACHE_MAINTENANCE=1`):
  1. `Store.collect(max_entries=3, max_bytes=25769803776)` pod `.gc.lock` (z `sys.path.insert(0, "/opt/fullmag")`, `os.nice(19)`, sprawdzeniem `artifacts/`, obsługą `StoreBusy` → retry → `deferred_busy`),
  2. `worktree_lifecycle.py trim-cache --repo-root <mainRepo> --apply --keep-images 2 --keep-buildkit 25GB`,
  3. fail-closed usunięcie nieużywanych tagów obrazów ściśle `^fullmag/fullmag-worktree-valid-slot-[0-9]+-[0-9a-f]{16}-` (`docker image ls --no-trunc`, 3 próby `docker ps/inspect`, wykluczenie slotów w `preparing`/`promoting_frontend`, bez `--force`),
  4. ponowny skan i `POST /api/provisioner/builds/sync`.
- **Wczesne rozgałęzienia w `executeCleanupJob`:** obsługa `payload.action === "cleanup_build_cache"` i `payload.action === "evict_slot"` (weryfikacja `slotAttempts(...) === 0` przed `slotPool.evictSlot`).

---

## 4. UI / UX (*Modern Web Guidance*)

- `model/buildReadiness.ts`: czyste funkcje wyznaczania gotowości (`warm_slot`, `cached_package`, `cached_other_profile`, `needs_build`, `unknown`) oraz deduplikowanej listy celów z kolorowymi statusami (ikona + tekst + ton semantyczny).
- **`TargetRevisionBar.tsx` + `ScenarioCard.tsx`:** badge gotowości przy celu scenariusza + pełny status w `TargetRevisionBar` + 1-klikowy pasek „Gotowe buildy (≤ 3)” + kolorowe znaczniki przy gałęziach/PR.
- **`Catalog.tsx` (Batchowe zlecanie zadań):** checkboxy na scenariuszach i grupach rodzinnych, przycisk „Zaznacz wszystkie widoczne (N)”, oraz panel zbiorczego uruchomienia z wyborem wersji z kolorowej listy (*Rozgrzany slot* / *Zbudowany w cache* / *Wymaga zbudowania*), czytelną informacją o jednym wspólnym buildzie dla całej serii oraz `ConfirmDialog` przy wyborze wersji wymagającej budowania.
- **`EnvironmentsView.tsx`:** sekcja „Zbudowane wersje Fullmaga i pamięć podręczna” z metrykami dysku, licznikiem `N / 3`, 3 chronionymi wolumenami współdzielonymi, responsywną tabelą semantyczną (`@container` → karty na wąskim ekranie), szczegółami `<details>` (sloty + ostatnie sprzątanie) oraz akcjami admina (`Użyj jako cel`, `Zwolnij slot`, `Posprzątaj cache teraz`).
