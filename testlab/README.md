# TestLab

Samodzielna, wewnętrzna aplikacja WWW do zarządzania testami solverów bez UI (`solver_headless`) oraz testami UI / UI z solverem (`ui`).

## Uruchomienie (Docker Compose)

```bash
docker compose -f testlab/deploy/compose.yaml up -d --build
```

Portal dostępny jest pod jednym wewnętrznym adresem:

- `http://127.0.0.1:4180` (port można zmienić zmienną `TESTLAB_PORT`)

Opcjonalne uruchomienie usług szkieletu workerów (`runner-solver` i `runner-ui`, bez wystawionych portów operatorskich):

```bash
docker compose -f testlab/deploy/compose.yaml --profile workers up -d --build
```

## Struktura katalogów

- `contracts/` — schemat `scenario-v1.schema.json` (`testlab/v1`), walidacja `mode`/`ui_scope`, serializator `scenario.yaml`
- `portal/web/` — frontend React + TypeScript oparty na szablonie powłoki Fullmag Control Room
- `portal/api/` — serwer HTTP Node.js + TypeScript serwujący API (`/api/*`) oraz zbudowany frontend
- `portal/orchestration/` — trwała baza SQLite (migracje, scenariusze, wersje, kolejka, rezerwacje, protokół dzierżawy)
- `portal/verification/` — kontrakt weryfikacji asercji (`numeric.close`, kompletność dowodów i telemetrii)
- `workers/common/`, `workers/solver/`, `workers/ui/` — wspólny klient protokołu workerów i interfejsy adapterów na Etap 2
- `authoring/templates/` — neutralne szablony `ui/` (`scenario.yaml`, `scenario.spec.ts`) i `solver_headless/` (`scenario.yaml`, `scenario.py`)
- `deploy/` — `compose.yaml`, `Dockerfile.portal`, `Dockerfile.worker`
