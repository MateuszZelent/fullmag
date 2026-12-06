---
name: testlab-authoring-codex
description: Author, validate, demonstrate, and publish TestLab testlab/v1 scenarios from Codex for both solver_headless and ui modes.
---

# TestLab Authoring Skill (Codex)

Ten skill pozwala Codexowi tworzyć i aktualizować scenariusze `testlab/v1` w obu głównych trybach (`solver_headless` oraz `ui`: `interface_only` / `interface_and_solver`) z użyciem wspólnego schematu `contracts/scenario-v1.schema.json`, szablonów `authoring/templates/` oraz poleceń CLI `testlab`.

## Procedura krok po kroku

1. **Szkic z portalu lub nowy katalog:**
   - Jeśli operator utworzył już szkic w portalu, pobierz go poleceniem:
     `testlab draft <scenario_id> --portal <TESTLAB_PORTAL_URL> --out <katalog_testow>`
   - Dla nowego scenariusza skopiuj właściwy szablon z `authoring/templates/solver_headless/` (`scenario.yaml` + `scenario.py`) albo `authoring/templates/ui/` (`scenario.yaml` + `scenario.spec.ts`) do katalogu o dokładnej nazwie `<scenario_id>`.
2. **Sesja demonstracji (wspólna rezerwacja zasobów z RUN):**
   - Rozpocznij sesję: `testlab session start --scenario <scenario_id> --client codex --portal <url>`
   - Zapisuj potwierdzone obserwacje (selektory UI albo parametry uruchomienia solvera):
     `testlab session action --session <session_id> --type <ui.click|solver.dry_run> --target <selektor> --effect "<zaobserwowany skutek>"`
   - Zamknij sesję i odbierz identyfikatory dowodów: `testlab session finish --session <session_id>`
3. **Kod i lokalna walidacja (`testlab validate`):**
   - W `scenario.spec.ts` użyj wyłącznie `import { test } from "@testlab/playwright";`, jednego `test("<scenario_id>", ...)` oraz wywołań `await lab.check("<assertion_id>")` dla każdej asercji z `scenario.yaml`.
   - W `scenario.py` zapisuj surowe wyniki do `Path(os.environ["TESTLAB_OUTPUT_DIR"]) / "result_summary.json"`.
   - Uruchom `testlab validate <katalog>` — odrzuca błędne rozszerzenia, odwołania do nieistniejącego `step_id`, niezgodność nazwy testu i błędne skróty `fixtures/`.
4. **Publikacja kandydata (`testlab publish`):**
   - Po zapisaniu plików w rewizji Git uruchom:
     `testlab publish <katalog> --portal <url> --revision <commit> --session <session_id> --client codex`
   - Zwrócony JSON zawiera `version_id`, `qualification_status: "pending_verification"` oraz link do karty `card_url`.
5. **Brak zależności od modelu w czasie RUN:**
   - Opublikowany pakiet wykonuje się całkowicie lokalnie przez `runner-solver` lub `runner-ui` bez dostępu do modeli AI.
