# Plan implementacji: Widoczność zbudowanych wersji Fullmaga, batchowe zlecanie testów i automatyczne sprzątanie pobuildowe

**Specyfikacja:** `docs/superpowers/specs/2026-12-19-built-versions-inventory-and-post-build-cleanup-design.md`
**Worktree:** `/home/kkingstoun/git/worktrees/feat-built-versions-cleanup-20261219`
**Branch:** `antigravity/feat-built-versions-cleanup-20261219`

## Etap 1 — Kontrakty, migracja 017, Orchestration Store, Hub API i SSE
1. `testlab/contracts/src/types.ts`: dodać typy `BuiltPackageRecord`, `SharedCacheVolumeStatus`, `PostBuildCleanupReport`, `NodeBuildInventorySnapshot`, `BatchRunRequest`, `BatchRunResponse`; rozszerzyć `PortalStreamMessage["type"]` o `"provisioner.slots_updated"` i `"provisioner.builds_updated"`.
2. `testlab/portal/orchestration/src/migrations.ts`: dodać migrację `017_node_build_inventory` z tabelą `node_build_inventories`.
3. `testlab/portal/orchestration/src/store.ts`:
   - dodać `upsertNodeBuildInventory`, `listNodeBuildInventories`, `notifyProvisionSlotsUpdated`,
   - zabezpieczyć `expireStaleProvisionLeases` przed generowaniem `reconcile` dla bezpróbowych administracyjnych zadań `cleanup` (`evict_slot`, `cleanup_build_cache`),
   - dodać `enqueueBatchRuns` (deterministyczne idempotency key per scenariusz, spójny zamrożony `target_commit`, dzieci #2..N wymuszają `"reuse_or_build"`).
4. `testlab/portal/api/src/server.ts`:
   - dodać `POST /api/provisioner/builds/sync` i dokładny `GET /api/provisioner/builds` do `isProvisionerMachineRoute`,
   - dodać obsługę `POST /api/provisioner/builds/sync`, `GET /api/provisioner/builds`, emisję `notifyProvisionSlotsUpdated` w `POST /api/provisioner/slots/sync`,
   - dodać admin-only `POST /api/provisioner/slots/:slotId/evict` i `POST /api/provisioner/builds/cleanup` (`auth.requireAdminSession(req)`),
   - dodać `POST /api/runs/batch` (jedno wywołanie `githubRemoteSync.resolveTargetRevision` dla całej serii).
5. Testy jednostkowe i API (`orchestration/test/`, `api/test/`) + build i zielony przebieg → commit Etapu 1.

## Etap 2 — Host Provisioner: skaner read-only, pobuildowe sprzątanie (max 3) i akcje cleanup
1. Utworzyć `testlab/adapters/fullmag-provisioner/build-inventory.mjs`:
   - `resolveSharedStorageContext`, `verifySharedPackagesVolume` (fail-closed labels check),
   - `scanBuiltPackages` (fast path `valid-slot-*` + izolowany fallback `docker run --rm`, `source_dirty`, git title/date cache),
   - `runPostBuildCleanup` (4 kroki: `Store.collect(max_entries=3, max_bytes=24 GiB)` pod `.gc.lock` z obsługą `StoreBusy`, `worktree_lifecycle.py trim-cache --apply`, fail-closed usuwanie nieużywanych obrazów `valid-slot-*` z `--no-trunc` i ochroną `preparing`/`promoting_frontend`, ponowny skan i raport).
2. Zaktualizować `testlab/adapters/fullmag-provisioner/slot-pool.mjs`:
   - dodać `pendingPostBuildCleanup` (wyłącznie po świeżym buildzie w `#completeFreshPreparation`) i callback `onPostBuildCleanupNeeded` wywoływany po przejściu do `warm_idle` / `evictSlot`.
3. Zaktualizować `testlab/adapters/fullmag-provisioner/server.mjs`:
   - synchronizacja `POST /api/provisioner/builds/sync` przy starcie, po buildzie/sprzątaniu i co `60 s`,
   - wczesne gałęzie w `executeCleanupJob` dla `cleanup_build_cache` i `evict_slot` (sprawdzenie `slotAttempts === 0`),
   - ochrona `executeReconcileJob` przed `forceEvict` dla bezpróbowego `reconcile` na slocie `leased`.
4. Testy `build-inventory.test.mjs`, `slot-pool.test.mjs`, `server.test.mjs` (`node --test`) → commit Etapu 2.

## Etap 3 — Portal Web UI (*Modern Web Guidance*)
1. `testlab/portal/web/src/api/client.ts`: dodać `listProvisionerBuilds`, `evictProvisionerSlot`, `triggerBuildCacheCleanup`, `runBatch`.
2. `testlab/portal/web/src/model/buildReadiness.ts` + testy `buildReadiness.test.ts`: logika 5 stanów gotowości, deduplikacja i kolorowa lista buildów + gałęzi (`warm_slot`, `cached_package`, `cached_other_profile`, `needs_build`, `unknown`).
3. `testlab/portal/web/src/components/TargetRevisionBar.tsx` & `ScenarioCard.tsx`: status gotowości w nagłówku scenariusza i pasku rewizji + 1-klikowy selektor „Gotowe buildy (≤ 3)” + oznaczenia stanu na liście gałęzi/PR.
4. `testlab/portal/web/src/components/Catalog.tsx` + `styles/catalog.css`: wielokrotny wybór testów (checkboxy w wierszach, grupach i „Zaznacz wszystkie widoczne”) + pasek batchowego uruchomienia z kolorową listą wersji (zbudowane vs wymagające zbudowania), komunikatem o jednym wspólnym buildzie oraz `ConfirmDialog`.
5. `testlab/portal/web/src/components/EnvironmentsView.tsx` + `styles/resources.css`: sekcja „Zbudowane wersje Fullmaga i pamięć podręczna” (metryki dysku, 3 chronione wolumeny, responsywna tabela semantyczna z `@container`, szczegóły `<details>` slotów i raportu sprzątania, akcje `Użyj jako cel`, `Zwolnij slot`, `Posprzątaj cache teraz`).
6. `testlab/portal/web/src/App.tsx`: pobranie `listProvisionerBuilds` w `refreshPortal()`, nasłuch SSE `provisioner.slots_updated` i `provisioner.builds_updated` z debounce, przekazanie danych i callbacków (`onSelectBuiltSha`, `onRunBatch`, `onEvictSlot`, `onCleanupBuildCache`) do `Catalog`, `ScenarioCard`, `TargetRevisionBar`, `SuitesPipelinesView`, `EnvironmentsView`.
7. Testy komponentów, `typecheck`, `vite build`, testy Docker (`Dockerfile.portal --target test`) → commit Etapu 3.

## Etap 4 — Weryfikacja, przegląd kodu, PR, merge, cleanup worktree i wdrożenie live
1. Pełny przebieg testów (`Dockerfile.portal --target test`, `node --test` provisionera, `prepare-hub.test.mjs`).
2. Niezależny przegląd diffu (adversarial review subagent) i korekty.
3. Push gałęzi → PR do `master` → zielone CI (`gh api`) → merge → aktualizacja czystego `master` → `just worktree-close` + usunięcie worktree i zmergowanych gałęzi.
4. Restart `fullmagvalid-provisioner.service` na `eos` + aktualizacja Windows Hub + weryfikacja na żywo w przeglądarce (`fem-py-sphere-50nm-mesh-build@v1`, katalog batch, `Środowiska` oraz realne sprzątanie 8 → 3 pakietów na `eos`).
