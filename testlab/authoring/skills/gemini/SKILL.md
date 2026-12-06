---
name: testlab-authoring-gemini
description: Author, validate, demonstrate, and publish TestLab testlab/v1 scenarios from Gemini CLI for both solver_headless and ui modes.
---

# TestLab Authoring Skill (Gemini)

Ten skill prowadzi Gemini przez identyczny kontrakt `testlab/v1`, szablony `authoring/templates/` oraz narzędzia `testlab` co klient Codex — bez różnic w formacie plików, walidacji i publikacji.

## Procedura krok po kroku

1. **Kontynuacja szkicu z portalu lub nowy scenariusz:**
   - Pobierz szkic utworzony przez operatora w portalu:
     `testlab draft <scenario_id> --portal <TESTLAB_PORTAL_URL> --out <katalog_testow>`
   - Lub utwórz katalog `<scenario_id>` na bazie `authoring/templates/solver_headless/` (`scenario.yaml` + `scenario.py`) bądź `authoring/templates/ui/` (`scenario.yaml` + `scenario.spec.ts`).
2. **Demonstracja z kontrolą budżetu i rezerwacją zasobów:**
   - Otwórz sesję: `testlab session start --scenario <scenario_id> --client gemini --portal <url>`
   - Rejestruj wyłącznie dozwolone operacje trybu (`ui.*` dla `interface_only`, `solver.*` dla `solver_headless`, oba dla `interface_and_solver`):
     `testlab session action --session <session_id> --type <typ> --target <cel> --effect "<skutek>"`
   - Zakończ sesję: `testlab session finish --session <session_id>`
3. **Walidacja przed publikacją:**
   - Wywołaj `testlab validate <katalog>`. Polecenie kontroluje schemat `testlab/v1`, zgodność trybu i zakresu (`ui_scope`), dokładne rozszerzenie pliku (`scenario.py` vs `scenario.spec.ts`), istniejące `step_id`, nazwę testu Playwright oraz skróty SHA-256 `fixtures/`.
4. **Publikacja wersji kandydującej:**
   - Wywołaj:
     `testlab publish <katalog> --portal <url> --revision <commit> --session <session_id> --client gemini`
   - Przekaż operatorowi zwrócony `version_id` oraz bezpośredni link do karty scenariusza `card_url`.
5. **Wykonanie RUN bez dostępu do modeli:**
   - Kwalifikacja (`POST /api/versions/:id/verify`) i regularne `RUN` działają w `runner-solver` i `runner-ui` bez obecności klientów AI i bez połączeń do usług modeli.
