# TestLab

Samodzielna, wewnętrzna aplikacja WWW do zarządzania testami solverów bez UI (`solver_headless`) oraz testami UI / UI z solverem (`ui`).

## Uruchomienie (Docker Compose)

Uruchomienie portalu oraz obu wykonawców (`portal`, `runner-solver`, `runner-ui`):

```bash
docker compose -f testlab/deploy/compose.yaml up -d --build
```

Uruchomienie wraz z izolowaną, neutralną aplikacją docelową (`target-app.internal`) do odbioru Etapu 2:

```bash
docker compose -f testlab/deploy/compose.yaml --profile demo-target up -d --build
```

Portal dostępny jest pod jednym wewnętrznym adresem:

- `http://127.0.0.1:4180` (port można zmienić zmienną `TESTLAB_PORT`)
- usługi `runner-solver`, `runner-ui` oraz `target-app` nie wystawiają żadnych portów operatorowi.

## Weryfikacja i testy

```bash
# Pełny build, typecheck 9 pakietów i pakiet testów portalu
docker build --target test --progress=plain -f testlab/deploy/Dockerfile.portal testlab

# Realne testy wykonawcy solvera (Python + telemetry.jsonl + weryfikator portalu)
docker build --target test --progress=plain -f testlab/deploy/Dockerfile.solver testlab

# 10-punktowy odbiór E2E Etapu 2 przeciwko uruchomionemu stosowi Compose
node testlab/deploy/verify-stage2-e2e.mjs
```

## Struktura katalogów

- `contracts/` — schemat `scenario-v1.schema.json` (`testlab/v1`), walidacja `mode`/`ui_scope`, serializator `scenario.yaml`, typy pakietów, artefaktów i `result.json`
- `portal/web/` — frontend React + TypeScript oparty na szablonie powłoki Fullmag Control Room (katalog, szkice, kolejka, raporty asercji, telemetria, linki do artefaktów)
- `portal/api/` — serwer HTTP Node.js + TypeScript serwujący API (`/api/*`, wzorce `/api/references`, pakiety, artefakty i `result.json`) oraz zbudowany frontend
- `portal/orchestration/` — trwała baza SQLite (migracje `001`–`003`, scenariusze, wersje, wzorce, kolejka, rezerwacje, protokół dzierżawy, niezależna weryfikacja `numeric.close` i telemetrii)
- `portal/verification/` — niezależna ocena `numeric.close`, kompletności dowodów oraz profili telemetrii CPU/GPU
- `workers/common/` — `WorkerProtocolClient`, pętla `WorkerRunnerLoop`, kolektor telemetrii `ProcessTelemetryCollector` (`telemetry.jsonl`)
- `workers/playwright/` — biblioteka `@testlab/playwright` (`test`, `lab.check(...)`, zaufany obserwator i nagłówek sesji `X-TestLab-Session`)
- `workers/solver/` — wykonawca `runner-solver` (`ProcessSolverTargetAdapter`, izolowane `scenario.py`, bez przekazywania poświadczeń)
- `workers/ui/` — wykonawca `runner-ui` (`PlaywrightUiExecutor` + `HttpUiTargetObserverAdapter`, Chromium bez retry, `trace.zip`, wiązanie `target_execution_id`)
- `targets/neutral-app/` — neutralna aplikacja testowa (`target-app.internal`) dla odbioru `interface_only` i `interface_and_solver`
- `authoring/templates/` — neutralne szablony `ui/` (`scenario.yaml`, `scenario.spec.ts`) i `solver_headless/` (`scenario.yaml`, `scenario.py`)
- `deploy/` — `compose.yaml`, `Dockerfile.portal`, `Dockerfile.solver`, `Dockerfile.runner-ui`, `Dockerfile.target-app`, `verify-live-portal.mjs`, `verify-stage2-e2e.mjs`
