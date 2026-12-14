# ADR 0033 — Hostowy zapis dokumentu projektu przez Tauri

**Status:** accepted for implementation

**Data:** 2026-09-20

**Decydenci:** Fullmag core

## Kontekst

P1 wprowadza runtime-free dokument projektu i bytes-only zasoby HTTP. Taki
transport może utworzyć i zwalidować archiwum `.fms`, ale nie może zapisywać
arbitralnej ścieżki systemu plików. Sam browserowy download nie daje
hostowego Save, a dodanie drugiego writera w Tauri rozeszłoby się z
`ProjectApplication<FileProjectRepository>`.

Desktop Tauri jest hostem tego samego Control Room, więc potrzebuje jawnej
granicy między webview a lokalnym filesystemem. Granica musi zachować
OpenDocument jako operację bez GPU/meshera/solvera, a Save musi raportować
rzeczywistą klasę durability i respektować ProjectId oraz rewizję dokumentu.

## Decyzja

1. Browser zachowuje bytes-only `ControlRoomApi.persistence.projects` oraz
   pobieranie archiwum. HTTP nie przyjmuje ścieżki hosta i nie publikuje celu
   plikowego.
2. Tauri wystawia dwa jawne polecenia:
   - `open_project_archive_dialog` otwiera dialog hosta, waliduje wybrany plik
     przez `ProjectApplication<FileProjectRepository>` i przekazuje do
     webview bytes oraz hostowy target;
   - `save_project_archive` przyjmuje bytes i metadane projektu, używa dialogu
     Save, gdy target nie jest jeszcze przypięty, a następnie zapisuje przez
     ten sam application/repository writer.
3. Pierwszy zapis dokumentu otwartego z bytes używa
   `ProjectApplication::save_detached`. Jest create-only i nie nadpisuje
   istniejącego celu.
4. Zapis istniejącego celu wymaga zgodnego ProjectId i bazowej rewizji.
   `FileProjectRepository` pozostaje jedynym właścicielem locka, stagingu
   `.part`, `sync_all`, atomowego rename i sprawdzenia symlink/reparse-point.
5. `ProjectDocumentController` wykrywa wyłącznie jawny
   `window.__TAURI__.core.invoke`; poza Tauri używa zwykłego browserowego
   flow. `withGlobalTauri` jest częścią konfiguracji desktopu.
6. Receipt przenosi klasę `DurabilityGuarantee` do DTO hosta. Windows nie
   deklaruje `power_loss_qualified`, gdy nie ma potwierdzonej bariery katalogu.

## Niezmienniki

- Open projektu nie wykonuje skryptu, nie przywraca runtime'u i nie uruchamia
  solvera.
- ProjectId nie jest SessionId ani hostową ścieżką.
- Webview nie otrzymuje prawa do bezpośredniego zapisu przez HTTP.
- Błąd walidacji, konflikt rewizji albo błąd publikacji pozostawia poprzedni
  plik czytelny; nie raportuje sukcesu bez receipt'u repozytorium.
- Nieznany schema pozostaje read-only.

## Konsekwencje

Hostowy Save jest dostępny dla desktopu bez tworzenia drugiego modelu danych.
Web zachowuje przenośny flow bez uprawnień filesystemu. Pierwszy zapis
detached ma osobny create-only semantics; aktualizacja istniejącego pliku
wykorzystuje optimistic concurrency na ProjectId/revision.

Fizyczny smoke w zbudowanym oknie Tauri pozostaje osobną bramką. Testy Rust i
TypeScript potwierdzają kontrakt adaptera, ale nie kwalifikują power-loss,
innych platform ani pełnego runtime API.

## Implementacja i rollback

Zaimplementowano `save_detached`, polecenia Tauri, globalny bridge, ścieżkę
kontrolera oraz regresje create-only/stale revision. Rollback może wyłączyć
hostowy adapter i pozostawić reader/Open oraz browserowy download; nie wolno
przywrócić drugiego writera ani cichego zapisu HTTP.

## Walidacja

- `cargo test --locked -p fullmag-application --offline`: 5 testów adaptera,
  13 testów lifecycle, 0 błędów;
- `cargo test --locked -p fullmag-desktop --offline`: 4 testy, 0 błędów;
- ukierunkowany Vitest kontrolera i komend: 2 pliki, 13 testów, 0 błędów;
- `pnpm --dir apps/control-room typecheck` oraz ESLint zmienionych plików:
  PASS;
- fizyczny Tauri/browser smoke: `NOT VERIFIED`.

## Amendment (2026-12-14): Server-Side Project I/O within DataRootPolicy

**Status:** accepted for implementation (scoped amendment to ADR 0033)

**Kontekst poprawki:**
Pierwotna reguła ADR 0033 („HTTP nie przyjmuje ścieżki hosta i nie publikuje celu plikowego”) zakładała architekturę wyłącznie lokalną (desktop Tauri + loopback `fullmag-api` współdzielące ten sam dysk). Przy migracji backendu na zdalne serwery obliczeniowe PCSS / MicroLab — zarówno w trybie `remote` (same-origin WebUI + API na PCSS), jak i `remote-controlled` (headless `fullmag-api` sterowany przez Remote Tab z lokalnego desktopu Tauri lub przeglądarki) — projekty `.fms` rezydują w przestrzeni dyskowej serwera, a lokalny mostek Tauri nie ma do nich dostępu.

**Zakresowana zmiana decyzji:**
1. `fullmag-api` udostępnia jawne endpointy serwerowego odczytu, zapisu, zapisu jako, rejestracji wyniku i transferu `.fms` (`/v2/persistence/projects/open-path`, `/save`, `/record-outcome`, `/upload`, `/download`), **wyłącznie dla ścieżek zwalidowanych i uwięzionych w `DataRootPolicy`** (`data_root`, `extra_data_roots`, dedykowany `session_dir` aktywnej sesji). W trybach `remote` i `remote-controlled` blokada korzenia (`browse_root_locked = true`) jest niewyłączalna; każda próba ucieczki (`..`, symlinki poza dozwolone korzenie, ścieżki spoza `DataRootPolicy`) kończy się deterministycznym błędem `403 path_outside_data_root`.
2. Rozszerzamy `crates/fullmag-application` (`RepositoryCommitRequest`, `FileProjectRepository::commit`, `ProjectApplication::save_as`) o jawny typ `CommitOverwritePolicy` (`CreateOnly`, `UpdateExistingSameProject`, `ReplaceExistingWritableProject`), umożliwiający kontrolowany serwerowy `Save As` z nadpisaniem bez omijania warstwy repozytorium.
3. Po stronie klienta desktopowego (Tauri) wywołania natywnego mostka FS (`open_project_archive_dialog`, `save_project_archive`, `project_record_outcome`) są uruchamiane **wyłącznie**, gdy fail-closed predykat `canUseLocalDesktopFs(runtimeContext)` zwraca `true` (`hasTauriBridge && !isExplicitRemote && isLoopbackApiBase && serverMode === "local"`). W trybach zdalnych oraz przed rozwiązaniem `public-context` (`serverMode === "unknown"`) klient zawsze korzysta z serwerowego flow (`ServerFileBrowserDialog` + `storageLocation.kind === "server"`).

**Zachowane niezmienniki ADR 0033 (bez żadnych wyjątków):**
1. **Jedyny właściciel formatu i zapisu:** wszystkie serwerowe operacje Open, Save, Save As i Record Outcome przechodzą przez `ProjectApplication<FileProjectRepository>`; zakaz tworzenia drugiego serializera ZIP/JSON. Współdzielona logika zapisu `project/provenance.json` i miniaturki (`project/preview/thumb.png`) rezyduje w jednym module `fullmag-workspace-inspect::provenance`.
2. **Open bez skutków ubocznych (ADR 0033, ADR 0039, ADR 0091 R1):** otwarcie `.fms` przez `open-path` lub `upload` wyłącznie parsuje i waliduje archiwum (oraz materializuje osadzone zasoby STL w prywatnym cache); nigdy nie uruchamia Pythona, solvera ani sesji runtime.
3. **Separacja tożsamości:** `ProjectId` ≠ `SessionId` ≠ `server_path`.
4. **Create-only, optimistic concurrency i bezpieczne nadpisanie Save As:**
   - pierwszy zapis na nowej ścieżce jest create-only (`409 file_already_exists` bez jawnego `overwrite: true`);
   - zapis in-place (`save_as: false`) egzekwuje zgodność `(expected_project_id, expected_revision)` pod lockiem `.fullmag-writer.lock` (`409 project_revision_conflict` / `409 project_identity_conflict`);
   - `CommitOverwritePolicy::ReplaceExistingWritableProject` pod lockiem `.fullmag-writer.lock` **bezwarunkowo odmawia nadpisania** symlinków/reparse points, projektów tylko do odczytu o nowszym schemacie (`can_write == false` → `409 project_read_only`) oraz dowolnych plików niebędących poprawnym, zapisywalnym projektem FullMag `.fms` (`409 target_not_writable_project`); zamiana innego zapisywalnego projektu wymaga jawnego `force_replace_different_project: true`.
5. **Atomowość, ochrona przed symlinkami i uczciwe `DurabilityGuarantee`:** `FileProjectRepository` zachowuje `.fullmag-writer.lock`, staging `.part`, `sync_all`, atomowy `rename`, odrzucanie symlinków na każdym komponencie ścieżki oraz uczciwe `power_loss_qualified: false` na współdzielonych systemach plików HPC (NFS/Lustre/GPFS) i Windows.
6. **Dyskryminacja manifestu `.fms` (ADR 0038):** czyste archiwa sesji (`manifest/session.json` bez `manifest/project.json` i bez `manifest/workspace.json`) zwracają `422 session_archive_requires_import`, podczas gdy starsze projekty zawierające `manifest/workspace.json` zachowują ścieżkę migracji `parse_legacy_archive`.
7. **Nieznany schemat pozostaje read-only:** dokumenty z `can_write == false` nie mogą zostać nadpisane ani przez Save, ani przez Save As (`force_replace_different_project: true`).
