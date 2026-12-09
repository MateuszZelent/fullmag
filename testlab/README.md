# FullMagValid (dawniej TestLab)

Samodzielna, centralna platforma walidacji zespołu Fullmag do zarządzania testami solverów bez UI (`solver_headless`) oraz testami UI / UI z solverem (`ui`), z logowaniem GitHub OAuth, odwoływalnymi tokenami stacji roboczych (`fmv_...`), międzyzespołową deduplikacją commitów oraz automatycznym zgłaszaniem regresji do GitHub Issues.

## Tryby wdrożenia

1. **Centralny Hub natywnie na Windows (zalecane dla zespołu)**:
   - Zobacz [`deploy/windows/README.md`](deploy/windows/README.md) (`install-hub.ps1`, `migrate-from-docker.ps1`, `Caddyfile.template` z Cloudflare DNS-01 TLS 1.3 na porcie `8443`).
2. **Zdalne stacje robocze (tylko runnery w Dockerze)**:
   - Zobacz [`deploy/remote-runner/README.md`](deploy/remote-runner/README.md) (`deploy/remote-runner/compose.yaml`).
3. **Lokalny tryb deweloperski (Docker Compose)**:

Uruchomienie portalu oraz obu wykonawców (`portal`, `runner-solver`, `runner-ui`):

```bash
docker compose -f testlab/deploy/compose.yaml up -d --build
```

Uruchomienie wraz z izolowaną, neutralną aplikacją docelową (`target-app.internal`) do odbioru Etapów 2–3:

```bash
docker compose -f testlab/deploy/compose.yaml --profile demo-target up -d --build
```

Portal dostępny jest pod jednym wewnętrznym adresem:

- `http://127.0.0.1:4180` (port można zmienić zmienną `TESTLAB_PORT`)
- usługi `runner-solver`, `runner-ui` oraz `target-app` nie wystawiają żadnych portów operatorowi
- komunikacja wykonawców (`/api/workers/*`) wymaga oddzielnych tokenów powiązanych po stronie portalu z tożsamością, typem i dozwolonymi środowiskami (`TESTLAB_SOLVER_WORKER_TOKEN`, `TESTLAB_UI_WORKER_TOKEN` lub `TESTLAB_WORKER_CREDENTIALS_JSON`).

## Weryfikacja i testy

```bash
# Pełny powtarzalny build (npm ci), typecheck 10 pakietów i pakiet testów portalu oraz CLI
docker build --target test --progress=plain -f testlab/deploy/Dockerfile.portal testlab

# Realne testy wykonawcy solvera (Python + telemetry.jsonl multi-GPU + weryfikator portalu)
docker build --target test --progress=plain -f testlab/deploy/Dockerfile.solver testlab

# Odbiór E2E Etapu 2 przeciwko uruchomionemu stosowi Compose
node testlab/deploy/verify-stage2-e2e.mjs

# Odbiór E2E Etapu 3 (CLI validate/publish/draft/session dla Codex i Gemini, 3x kwalifikacja, diff, aktywacja, rollback)
docker exec -i testlab-portal-1 env TESTLAB_URL=http://127.0.0.1:8080 TESTLAB_CLI_PATH=/app/authoring/cli/dist/cli.js node --input-type=module - < testlab/deploy/verify-stage3-e2e.mjs
```

## Struktura katalogów

- `contracts/` — schemat `scenario-v1.schema.json` (`testlab/v1`), walidacja `mode`/`ui_scope`, kanoniczny serializator `scenario.yaml`, typy pakietów, artefaktów, uzgodnień i `result.json`
- `authoring/cli/` — wspólne narzędzie `@testlab/cli` (`testlab validate`, `testlab publish`, `testlab draft`, `testlab session`) współdzielone przez Codex i Gemini
- `authoring/skills/` — instrukcje skilli `codex/SKILL.md` oraz `gemini/SKILL.md`
- `authoring/templates/` — neutralne szablony `ui/` (`scenario.yaml`, `scenario.spec.ts`) i `solver_headless/` (`scenario.yaml`, `scenario.py`)
- `portal/web/` — frontend React + TypeScript oparty na szablonie powłoki Fullmag Control Room (katalog, szkice, diff wersji, kwalifikacja, aktywacja/rollback, kolejka, raporty asercji, telemetria, linki do artefaktów)
- `portal/api/` — serwer HTTP Node.js + TypeScript serwujący API (`/api/*`, wzorce `/api/references`, sesje demonstracji, diff/verify/activate/rollback, uzgodnienia `/api/attempts/:id/reconcile`, poświadczenia workerów) oraz zbudowany frontend
- `portal/orchestration/` — trwała baza SQLite (migracje `001`–`007`, ścisłe ograniczenia `CHECK`, atomowe pakiety, scenariusze, wersje, wzorce, kolejka, rezerwacje, protokół dzierżawy, niezależna weryfikacja `numeric.close`, sesje użytkowników, tokeny API SHA-256, deduplikacja `validation_key` i linki GitHub Issues)
- `portal/verification/` — niezależna ocena `numeric.close` (z kontrolą rangi skalar/wektor), kompletności dowodów oraz profili telemetrii CPU/GPU
- `workers/common/` — `WorkerProtocolClient`, pętla `WorkerRunnerLoop`, kolektor telemetrii `ProcessTelemetryCollector` (`telemetry.jsonl` z obsługą wielu kart GPU)
- `workers/playwright/` — biblioteka `@testlab/playwright` (`test`, `lab.check(...)`, zaufany obserwator i nagłówek sesji `X-TestLab-Session`)
- `workers/solver/` — wykonawca `runner-solver` (`ProcessSolverTargetAdapter`, izolowane `scenario.py`, bez przekazywania poświadczeń)
- `workers/ui/` — wykonawca `runner-ui` (`PlaywrightUiExecutor` + `HttpUiTargetObserverAdapter`, Chromium bez retry, `trace.zip`, wiązanie `target_execution_id`)
- `targets/neutral-app/` — neutralna aplikacja testowa (`target-app.internal`) dla odbioru `interface_only` i `interface_and_solver`
- `deploy/` — `compose.yaml`, `Dockerfile.portal`, `Dockerfile.solver`, `Dockerfile.runner-ui`, `Dockerfile.target-app`, `verify-live-portal.mjs`, `verify-stage2-e2e.mjs`, `verify-stage3-e2e.mjs`
