# ADR 0098 — Lokalny obserwator Fullmag MCP (`observer.v1`)

- **Data decyzji:** 1 stycznia 2027 r.
- **Status:** W trakcie realizacji (bramki kontraktowe G0–G1 `P00–P04` w weryfikacji po remediacji audytowej; etapy `P05–P09`, pełna integracja `/v2/mcp` i pilotaż `O01–O12`: `NOT VERIFIED`).
- **Punkt odniesienia (`origin/master`):** `f1772da2d40782c084d26b9704a616a3a377a779`.
- **Powiązane decyzje:** [ADR 0011](0011-resource-first-api.md), [ADR 0064](0064-docker-development-linux-wsl-host.md), [ADR 0069](0069-control-room-instance-tabs.md), [ADR 0076](0076-single-private-volume-per-dev-group.md), [ADR 0091](0091-bidirectional-python-script-authoring-and-surgical-sync.md), [ADR 0092](0092-workspace-limits-and-budget-approvals.md), [ADR 0097](0097-dev-package-origin-and-reuse.md).

## Kontekst

Wiarygodna diagnoza aktywnej sesji Fullmaga przez klienta AI (np. „Czy ta relaksacja na GPU osiągnęła tolerancję?”) wymaga spójnego połączenia kilku źródeł z tej samej sesji i tej samej próby obliczeniowej: tożsamości sesji, modelu, metadanych zastosowanego skryptu, poziomów wyboru i dowodu wykonania, rekordu etapu solvera, telemetrii okna profilera, sklasyfikowanej diagnostyki oraz próbek wyników.

Bez dedykowanego portu odczytu istniejące ścieżki HTTP GET oraz klient `fm.connect()` niosą ryzyko niezamierzonych skutków ubocznych lub błędnej interpretacji fizyki:

- część ścieżek GET potrafi uruchomić helper Pythona, odświeżyć lub zregenerować scenę/skrypt, odnowić albo zwolnić dzierżawę GPU, zainicjalizować lub naprawiać bazę SQLite workspace albo skanować katalogi z plikami;
- skrócone projekcje statusu potrafią uzupełniać brakujące rozstrzygnięcie urządzenia wartością żądaną, a status zakończenia zadania na limicie kroków (`max_steps`) bywa mylony ze zbieżnością fizyczną;
- przełączenie aktywnej karty w Control Room lub brak pinu instancji/epoki może cicho podmienić cel odczytu w trakcie rozmowy agenta.

Celem pierwszego wydania (`observer.v1`, etapy P00–P09) jest dostarczenie wyłącznie lokalnego, bezskutkowego obserwatora jednej, jawnie przypiętej sesji — bez ingerencji w kod numeryczny, bez trzeciego kontenera aplikacyjnego i bez zmian w publicznym API przeglądarkowym Control Room.

## Decyzja

### 1. Granica procesu i jednokierunkowy graf zależności Cargo

- Serwer MCP działa jako cienki adapter w istniejącym procesie `fullmag-api` w obrębie jednej grupy Docker Compose zadania (`fullmag-worktree-<worktree_id>` lub `fullmag-master`). Nie powstaje trzecia stała usługa ani osobny kontener MCP; zachowane pozostają stałe usługi `backend` i `frontend`.
- Graf zależności Cargo pozostaje ściśle acykliczny:
  - `fullmag-api -> fullmag-mcp -> fullmag-application` (obok istniejącej zależności `fullmag-api -> fullmag-application`).
  - `fullmag-application::agent_control` definiuje neutralny transportowo port `Observer`, typy tożsamości (`Principal`, `GrantId`, `GrantView`, `SessionPin`, `LiveRef`, `RevisionSet`, `ReadContext`) oraz zamknięte DTO odczytu (`ReadQuery`, `Observation`, `ObservationData`, `ReadError`). Moduł nie ma żadnych zależności od HTTP, Axum, Tower ani RMCP oraz nie wystawia otwartych pól `serde_json::Value`.
  - `fullmag-mcp` odpowiada wyłącznie za transport MCP, rejestr 8 narzędzi, schematy JSON Schema, limity wejścia/wyjścia, kursory stronicowania i mapowanie błędów. Nie zna `AppState`, rejestru sesji, ścieżek dyskowych, baz danych ani solverów.
  - `fullmag-api::agent_control` implementuje port `Observer`, weryfikację grantów, kanał wydawania grantów i czyste projekcje wyłącznie na dostępnych danych w pamięci.
- Nie powstaje równoległy Python DSL, alternatywny `ProblemIR`, drugi planer fizyki, drugi magazyn przebiegów, wewnętrzne wywołania HTTP do własnego serwera ani dostęp do C ABI solverów.

### 2. Protokół MCP, przypięty SDK i zgodność z Axum 0.7

- Adapter używa oficjalnego Rust SDK przypiętego dokładnie do `rmcp = "=3.17.1"` (`Apache-2.0`, edition `2024`, MSRV `1.88`) z `default-features = false` oraz minimalnym zestawem cech `server` i `transport-streamable-http-server`. Pozwala to uniknąć zbędnych zależności (`rmcp-macros`, `chrono`, klienta HTTP) i utrzymuje zgodność z aktualnym toolchainem `fullmag-application` (`rust-version = "1.89"`) oraz obrazem DEV (`docker/all-in-one/Dockerfile.{dev,backend}`).
- Integracja z `axum 0.7.9` i `tower 0.5.3` odbywa się przez cienki adapter Tower/Body (`McpService`) wykorzystujący wspólne dla całego workspace wersje `http 1.4.1`, `http-body 1.0.1`, `http-body-util 0.1.3` i `tower-service 0.3.3`. `axum` nie jest zależnością runtime `rmcp`, więc migracja aplikacji na Axum 0.8 nie jest wymagana ani wykonywana.
- Docelowym profilem wire jest bezstanowy **MCP `2026-07-28`** przez `POST /v2/mcp`:
  - obowiązkowa obsługa `server/discover` oraz bezpośrednich żądań bez wymogu `initialize` ani sesyjnego stanu transportu;
  - ścisła weryfikacja nagłówków `MCP-Protocol-Version` (z obowiązkowym `params._meta["io.modelcontextprotocol/protocolVersion"]`), `Mcp-Method` oraz (tam gdzie wymagane) `Mcp-Name` (z obsługą kodowania procentowego per Streamable HTTP `2026-07-28`) względem ciała JSON-RPC przed wywołaniem usługi; niezgodność zwraca HTTP `400` z błędem JSON-RPC `-32020` (`HeaderMismatch`) przy zerowej liczbie wywołań portu;
  - nieobsługiwana wersja protokołu zwraca błąd JSON-RPC `-32022` (`UnsupportedProtocolVersion`) z listą obsługiwanych wersji; konflikty deklaracji wersji przy `initialize` w trybie dualnym zwracają `-32020`;
  - samodzielny strumień `GET` jest wyłączony (uwierzytelnione `GET` zwraca HTTP `405 Method Not Allowed` z `Allow: POST`); wszystkie odpowiedzi zależne od grantu niosą `Cache-Control: no-store`, a `tools/list` dodatkowo jawnie ustawia SEP-2549 `ttlMs: 0` i `cacheScope: "private"`;
  - odpowiedzi narzędzi są bezpośrednim JSON (`json_response = true`) serializowanym przez `rmcp 3.17.1` ze `structuredContent` zgodnym z `outputSchema` (root `"type": "object"` dla zgodności z `2025-11-25`) oraz równoważną kopią JSON w `TextContent`, a bufor wyjściowy `McpService` wymusza twardy limit `65 536 B` na faktycznym zserializowanym ciele HTTP przed wysłaniem pierwszego bajtu.
- Profil kompatybilności **`2025-11-25`** (`initialize`, `notifications/initialized`, bez wymogów nagłówkowych ery `2026-07-28`) pozostaje wyłączony w trybie czystym i może zostać udostępniony wyłącznie przez jawny wybór profilu (`WireProfile::Dual2026AndLegacy2025`), po potwierdzeniu potrzeby na rzeczywistym kliencie. Błąd uwierzytelnienia lub błąd protokołu `2026-07-28` nigdy nie uruchamia cichego przejścia na starszą wersję.
- Pilot nie reklamuje MCP Tasks, subskrypcji, prompts, MCP Apps ani zasobów pobierania plików.

### 3. Lokalna aktywacja, separacja uwierzytelnienia i kanał wydawania grantów

- Domyślny stan w każdej grupie to `FULLMAG_MCP_PROFILE=off`: trasa `/v2/mcp` jest nieaktywna, nie kieruje do aplikacji Next i nie zwraca zastępczej strony HTML.
- Aktywacja wymaga jawnego ustawienia `FULLMAG_MCP_PROFILE=observer.v1` w wybranej lokalnej grupie Docker DEV. Nieznana wartość profilu, tryb `remote` / `remote-controlled` lub brak aktywnej ochrony REST blokują uruchomienie profilu MCP (fail-closed). Zwykła grupa z MCP wyłączonym zachowuje dotychczasowe ustawienia.
- Uwierzytelnienie REST i uwierzytelnienie MCP są ściśle rozdzielone:
  - trasa `/v2/mcp` korzysta z dedykowanej polityki Bearer z odbiorcą (`audience`) `fullmag-mcp-observer`, przed jakimkolwiek przekazaniem żądania;
  - zamiana tokenu REST i tokenu MCP kończy się odmową; brak lub nieważność tokenu zwraca HTTP `401`, przekroczenie uprawnień `403`, a zduplikowane lub niejednoznaczne nagłówki są odrzucane;
  - aktywacja ochrony REST w grupie z `observer.v1` zachowuje pełną dostępność Control Room bez eksponowania sekretu REST jako publicznej zmiennej frontendu i bez osłabiania ochrony pozostałych tras REST/WebSocket.
- Nie powstaje publiczny endpoint HTTP do wydawania grantów. Zarządzanie grantami (`mcp-grant-preview`, `mcp-grant-issue`, `mcp-grant-list`, `mcp-grant-revoke`) odbywa się wyłącznie przez lokalny kanał kontrolny wybranej grupy:
  - prywatne gniazdo Unix w przestrzeni prywatnej kontenera `backend` (nigdy w bind-mouncie użytkownika i bez dodatkowego portu TCP);
  - weryfikacja tożsamości procesu nadawcy (`SO_PEERCRED` oraz sprawdzenie łańcucha PPID wykluczającego procesy potomne `fullmag-api`, takie jak workery lub helpery Pythona) oraz osobnego, niedziedziczonego poświadczenia kontrolnego przekazywanego zaufanemu klientowi zarządzającemu przez launcher; sam dostęp do ścieżki gniazda nie wystarcza do wydania grantu;
  - `issue` wymaga potwierdzenia konkretnej tożsamości instancji API i kanonicznego scope sesji z etapu `preview` (zastąpienie sesji lub procesu przerywa wydanie).
- Granty istnieją wyłącznie w pamięci procesu `backend` (restart wygasza wszystkie granty), przechowywane są wyłącznie jako skróty kryptograficzne (porównanie w stałym czasie, zeroizowanie buforów sekretu, brak sekretu w logach, argumentach, raportach i receiptach). Domyślna polityka pilota: TTL 15 min bez automatycznego odnawiania, 60 wywołań/min na grant, maks. 2 równoległe RPC na grant i 8 na proces (`429` z `Retry-After`), maks. 2 s na żądanie.

### 4. Przypięcie tożsamości sesji, spójność i brak efektów ubocznych

- Każdy odczyt rozwiązuje cel wyłącznie z przypiętego grantu poprzez rejestr sesji (`get_live_session`), kanoniczny `session_scope_for_live_snapshot` (`session_id`, `session_epoch`, `request_scope_epoch`) oraz `api_instance_id`. Ścieżka `/v2/mcp` jest odseparowana od domyślnej karty `current` Control Room i nigdy nie przełącza aktywnej karty ani nie wykonuje fallbacku do innej sesji.
- `fm_get_session` zwraca strukturę `LiveRef` z 9 obowiązkowymi kluczami (`api_instance_id`, `session_id`, `session_epoch`, `request_scope_epoch`, `scene_revision`, `script_revision`, `run_id`, `attempt_id`, `ownership_epoch`). Pozostałe 7 narzędzi wymaga przekazania `expected: LiveRef` i ponownej walidacji grantu, instancji, epok i relewantnych rewizji (`RevisionSet`) po każdym punkcie `.await` (tik telemetrii nie unieważnia spójnego odczytu sceny, natomiast cofnięcie grantu, zmiana epoki, rewizji sceny, runu lub próby odrzuca wynik).
- Wszystkie 8 narzędzi czyta wyłącznie bieżący, już dostępny stan w pamięci:
  - brak uruchamiania Pythona i brak generowania/odświeżania sceny lub skryptu;
  - brak odnawiania, zwalniania i uzgadniania dzierżaw GPU;
  - brak otwierania/inicjalizacji/naprawy bazy SQLite workspace i brak włączania profilera;
  - brak skanowania katalogów, generowania miniatur, eksportu surowego STL/Python, odtwarzania treści logów oraz zwracania ścieżek dyskowych lub swobodnych nazw użytkownika.
- Jedyne dopuszczone efekty infrastrukturalne po stronie serwera to uwierzytelnienie, zliczenie limitu żądań, korelacja żądania, krótki permit admission oraz ograniczony pierścień audytu w pamięci (do 1000 wpisów, bez sekretów, argumentów, payloadów i prywatnych nazw).

### 5. Uczciwość naukowa i rozdzielenie czterech realizacji

- Kontrakt zachowuje jeden publiczny Python DSL, jeden `ProblemIR`, jednostki SI i ścisłe rozdzielenie czterech realizacji: **FDM CPU**, **FDM GPU**, **FEM CPU**, **FEM GPU**.
- `fm_get_execution` utrzymuje osobne warstwy: `authored`, `requested` (zachowujące `auto` oraz ewentualne nadpisanie launchera), `resolved` (`null` przy niepełnym lub rozbieżnym rozstrzygnięciu), `executed` (`null`, dopóki nie istnieje przypisany do próby dowód wykonania), `evidence` (rozróżniające start procesu workera od potwierdzonego uruchomienia Solve), `fallback` oraz `qualification` (statusy planera `supported | semantic_only | deferred | unsupported | stale | unknown`). Wykrycie GPU, obecność kodu źródłowego ani rozstrzygnięcie planera nie stanowią dowodu wykonania ani kwalifikacji naukowej.
- `fm_get_solver_status` przenosi z rekordu etapu dokładny powód zatrzymania, flagę `converged`, rodzaj metryki (rozdzielając `max_torque_Apm`, `max_torque_T` i `max_rhs_norm_per_s` bez mieszania pól), wartość, próg oraz jednostkę SI. Ukończenie etapu z powodu `max_steps` zawsze oznacza `converged = false`; zbieżność nigdy nie jest zgadywana ze skalarów.
- `fm_get_results` zwraca wyłącznie próbkę o potwierdzonej, spójnej tożsamości przebiegu i próby oraz ograniczone nieprzezroczyste referencje etapu; odróżnia zweryfikowane `0.0` od braku danych (`missing`) i braku powiązania (`unlinked`).
- `fm_get_model` raportuje wyłącznie jawnie włączone moduły fizyki z zapisanej sceny (nazwa użytkownika ani typ prezentacyjny nigdy nie aktywują fizyki).

### 6. Granica `/v2/mcp` poza kontraktem przeglądarkowym OpenAPI i bramką DEV

- Bramka DEV (`apps/control-room/scripts/docker-dev-gateway.mjs`) kieruje do backendu wyłącznie dokładną ścieżkę `/v2/mcp` na skonfigurowanym loopbacku, blokuje upgrade WebSocket, sprawdza oryginalny `Host` i `Origin` przed `changeOrigin` (obcy/zduplikowany `Origin` → HTTP `403`) oraz usuwa nieufne nagłówki proxy. Backend stosuje zewnętrzną warstwę wejścia dla `/v2/mcp` jeszcze przed globalną warstwą CORS (`AllowOrigin::Any` w trybie lokalnym), akceptując ruch wyłącznie ze zweryfikowanego wejścia bramki i zachowując istniejące warstwy korelacji, pinu instancji, auth i admission (w tym odmowę fail-closed podczas blokady aktualizacji oraz w trybie po awarii).
- `/v2/mcp` jest osobnym protokołem JSON-RPC poza transportem przeglądarkowym Control Room:
  - nie wchodzi do wygenerowanego klienta przeglądarkowego OpenAPI, resource hooks ani drzewa viewportu;
  - nie znosi kontroli prefiksu `/v2` ani bramek inwentaryzacji tras — jawny wyjątek protokołu JSON-RPC jest przypięty wyłącznie do dokładnej trasy `/v2/mcp` w teście inwentaryzacji;
  - brak zmian w zasobach HTTP Control Room wymaga zerowego diffu w wygenerowanym kliencie TypeScript.

### 7. Katalog `observer.v1`, zamknięte schematy i budżety

- Profil publikuje dokładnie 8 narzędzi w stałej kolejności z jednego rejestru (`fm_get_session`, `fm_get_model`, `fm_get_script`, `fm_get_execution`, `fm_get_solver_status`, `fm_get_performance`, `fm_get_diagnostics`, `fm_get_results`), każde z adnotacjami `readOnlyHint = true`, `destructiveHint = false`, `idempotentHint = true`, `openWorldHint = false` oraz lokalnymi schematami JSON Schema 2020-12 z `additionalProperties = false`.
- Każdy `u64` na granicy MCP jest kodowany jako kanoniczny dziesiętny łańcuch (`0..=18446744073709551615`, bez znaku i zer wiodących poza `"0"`). Wartości `NaN` i nieskończone są odrzucane przed serializacją.
- Obowiązujące limity pilota (kwalifikowane w P09): żądanie ≤ 32 KiB po dekodowaniu (bez kompresji, także dla strumieni bez `Content-Length` → HTTP `413`), łączna odpowiedź ≤ 64 KiB UTF-8 z obwiednią JSON-RPC i kopią `TextContent`, strony domyślnie 10 (1–25), skan diagnostyki ≤ 100 rekordów, wyniki ≤ 25 referencji i ≤ 8 skalarów, nieprzezroczysty kursor ≤ 128 znaków (TTL 60 s, maks. 32/grant, powiązany z grantem/narzędziem/zakresem/filtrem/rewizją), identyfikatory domenowe ≤ 256 B, stringowe ID JSON-RPC ≤ 128 B.
- Błędy domenowe (`scope_stale`, `instance_changed`, `revision_conflict`, `run_changed`, `attempt_changed`, `stage_required`, `invalid_filter`, `invalid_cursor`, `observation_busy`, `admission_closed`, `result_too_large`, `integrity_mismatch`) są zwracane w osobnej zamkniętej gałęzi schematu `{schema, request_id, error: {code, retryable, next_action, ...}}` z `isError = true`.

## Konsekwencje

- **Pozytywne:** brak duplikacji logiki domenowej i stosu HTTP, brak mutacji aktywnych symulacji podczas obserwacji, pełna separacja praw klienta AI od REST/Control Room, jednoznaczna granica dowodów naukowych oraz czysta ścieżka rozbudowy o P10–P20 bez przebudowy `Observer`.
- **Koszty i ograniczenia:** `observer.v1` wymaga aktywnego uwierzytelnienia REST w grupie DEV z włączonym MCP oraz zarządzanego kanału grantów w launcherze; odczytuje wyłącznie stan bieżącej żywej sesji (nie porównuje archiwów, nie eksportuje kodu Python i nie uruchamia obliczeń); kompatybilność z konkretnymi klientami (`codex-cli`, niezależny klient testowy) wymaga empirycznego potwierdzenia w P09.
- **Chronione niezmienniki:** brak zmian w `ProblemIR`, Python DSL, planerze fizyki, semantyce solverów, wygenerowanym kliencie Control Room i formacie zapisu projektów/wyników.

## Obowiązki wdrożeniowe

Zmiana obejmuje wyłącznie następujące moduły, dokumenty i testy (etapy P00–P09):

- **Bramki i operacje DEV (P00, P03, P09):** `justfile`, `scripts/docker_dev.py`, `scripts/docker_volume_dev.py`, `scripts/docker_mcp_checks.py`, `scripts/test_docker_mcp_checks.py`, `scripts/docker_mcp_grants.py`, `scripts/test_docker_mcp_grants.py`, `scripts/mcp/observer_acceptance.py`, `scripts/mcp/fixtures/observer_cases.json`.
- **Warstwa aplikacyjna (P02):** `crates/fullmag-application/src/lib.rs` oraz `crates/fullmag-application/src/agent_control/{mod,identity,observation}.rs`.
- **Adapter MCP (P01, P02, P08):** `Cargo.toml`, `Cargo.lock`, `crates/fullmag-mcp/Cargo.toml`, `crates/fullmag-mcp/src/{lib,transport,protocol,pagination,catalog,wire,limits,errors,observer}.rs` oraz testy `crates/fullmag-mcp/tests/{transport,contracts,observer}.rs` i `tests/fixtures/observer-v1/`.
- **Integracja API i bramki DEV (P03–P08):** `crates/fullmag-api/Cargo.toml`, `crates/fullmag-api/src/agent_control/{mod,config,auth,issuer,audit,context,session,model,script,execution,solver,performance,diagnostics,results,ingress}.rs`, wybrane punkty wpięcia w `crates/fullmag-api/src/{main.rs,server_mode.rs,router_v2/mod.rs,router_v2/middleware/{auth,development_admission}.rs}`, testy jednostkowe/integracyjne w `crates/fullmag-api/src/agent_control/*_tests.rs` oraz `apps/control-room/scripts/docker-dev-gateway.mjs` i `apps/control-room/scripts/docker-dev-gateway.contract.mjs`.
- **Dokumentacja śledzona w Git:** niniejszy [ADR 0098](0098-fullmag-mcp-observer-v1.md), `docs/specs/fullmag-mcp-observer-v1.md`, `docs/guides/fullmag-mcp-observer.md`, wpis w `docs/specs/README.md` oraz krótka nota o rozdziale protokołu `/v2/mcp` w `docs/specs/resource-first-control-room-api-v2.md`. Archiwa planistyczne z `docs/superpowers/` i `docs/plans/active/` pozostają poza Git.

## Stany wdrożenia, zakres wyłączony i wycofanie

| Kategoria | Zakres | Status |
|---|---|---|
| **Zaimplementowane (testy kontraktowe G0–G1)** | Bramka `docker-dev-mcp-check` (P00), izolowany transport `rmcp = "=3.17.1"` z twardym limitem 32/64 KiB na rzeczywistym ciele HTTP i mapowaniem HTTP 401/403 (P01), port `Observer` + 8 schematów JSON Schema 2020-12 + walidacja semantyczna (P02), lokalne granty przez gniazdo Unix z `O_DIRECTORY`/tri-state PPID (P03), przypięcie sesji/rewizji/próby i bezskutkowy `fm_get_session` O(1) (P04) | Testy kontraktowe i jednostkowe `P00–P04` przechodzą w kontenerze DEV po remediacji audytowej; w weryfikacji końcowej (pełny runtime i pilotaż `NOT VERIFIED`) |
| **W realizacji (G1 · P05–P09)** | Bezskutkowy odczyt modelu/skryptu (P05), dowody wykonania i status solvera (P06), wydajność/diagnostyka/wyniki (P07), wpięcie `/v2/mcp` w router i bramkę DEV (P08), odbiór pilotażu `O01–O12` (P09) | `NOT VERIFIED` (do realizacji po domknięciu przeglądu P00–P04) |
| **Zaplanowane (G2–G6 · P10–P20)** | Archiwa `archive.v1` (P10), trwały ledger operacji (P11), fork/draft authoring (P12), planowanie Study/kosztów (P13), wstrzymany submit i ręczny release/Stop (P14–P15), kwalifikacja 4 realizacji (P16), ograniczone wycinki/checkpointy (P17), kampanie/MicroLab (P18), izolowany import/Python (P19), opcjonalne stdio/view/Tasks/zdalne OAuth 2.1/Fullmag Assistant (P20) | `OUT OF SCOPE` dla wydania `observer.v1`; każda kolejna faza wymaga osobnego odbioru i decyzji |
| **Niebezpieczne / zakazane** | Domyślne włączenie MCP, uruchomienie bez ochrony REST, tryb `remote`/`remote-controlled` bez kwalifikacji OAuth 2.1/TLS, niejawny fallback na aktywną kartę `current`, ciche przejście wymuszonego GPU na CPU, wykonywanie Pythona lub mutacje przez ścieżki odczytu, logowanie surowych tokenów, ujawnianie ścieżek hosta / surowych logów, ogólne narzędzia shell/HTTP/plików | Zablokowane kontraktowo i testami negatywnymi |

### Plan wycofania i warunek zatrzymania

- **Natychmiastowe cofnięcie dostępu:** `mcp-grant-revoke` unieważnia wskazany grant w działającym procesie `backend` (również przed wydaniem wyniku operacji w toku), bez zatrzymywania i bez wpływu na trwającą symulację.
- **Wyłączenie całej funkcji:** ustawienie `FULLMAG_MCP_PROFILE=off` (lub usunięcie zmiennej) wyłącza trasę `/v2/mcp` i kanał grantów po ponownym uruchomieniu usługi `backend`, przy zachowaniu pełnej pracy Control Room i bez usuwania danych użytkownika, markerów właściciela, CAS ani historii.
- **Kryterium natychmiastowego zatrzymania wydania:** choćby jedno ujawnienie obcej sesji lub surowego sekretu, niezamierzona mutacja stanu sesji, wywołanie Pythona/Solve podczas odczytu albo fałszywy dowód wykonania GPU/zbieżności w odpowiedzi serwera blokuje wydanie i wymaga natychmiastowego cofnięcia dostępu.

## Testy i walidacja

Wszystkie kompilowane testy i kontrole grupy wykonuje się wyłącznie w stałej usłudze `backend` grupy Docker Compose zadania przez zarządzaną receptę `just docker-dev-mcp-check "$PWD" Pxx` (z zapisem raportów technicznych w wolumenie Docker, poza hostowym `storage`, z uwzględnieniem testów binarium `fullmag-api`, ponieważ biblioteka ma `test = false`, oraz z twardą blokadą przy zerowej liczbie wykonanych testów):

- **G0 · fundament (P00–P02):** `test_rejects_foreign_group_and_empty_selection`, pozytywny i wymuszony negatywny przebieg `P00`, testy transportu `P01` (`discover_and_direct_list`, `reject_header_mismatch_before_dispatch`, `legacy_handshake_is_explicit`) oraz testy kontraktów `P02` (`observer_catalog_is_exact`, `decimal_identity_roundtrip`, `failed_data_matches_error_schema`, `wire_budget_includes_text_copy` dla 65 535 / 65 536 / 65 537 B).
- **G1 · obserwator (P03–P08):** testy uprawnień i kanału kontrolnego (`off_is_inert`, `grant_is_bound_and_expires`, `wrong_audience_has_no_access`, `issuer_rejects_replaced_session`, `no_secret_in_logs_or_receipt`), przypięcia sesji (`explicit_target_survives_tab_switch`, `replaced_epoch_invalidates_ref`, `absent_session_never_falls_back`, `stale_after_await`, `telemetry_tick_does_not_invalidate_scene`), bezskutkowego odczytu modelu/skryptu (`cold_read_is_inert`), rozdziału dowodów wykonania (`limit_is_not_convergence`, `worker_started_is_not_solve`, `partial_resolution_is_unknown`, `auto_and_launcher_override_survive`, `wrong_attempt_is_rejected`), granic telemetrii/diagnostyki/wyników (`profile_read_never_enables_collection`, `no_lease_or_workspace_change`, `log_payload_is_not_replayed`, `latest_scalar_has_one_lineage`, `unrelated_windows_are_not_compared`) oraz pełnego routera i bramki DEV (`mcp_route_is_exact`, `ordinary_api_stays_protected`, `revoke_during_read`, `foreign_cursor_fails`, `handoff_fails_closed`, `origin_checked_before_rewrite`, brak zmian w wygenerowanym kliencie Control Room).
- **Odbiór pilota (P09):** 12 przypadków `O01–O12` na żywej sesji (w trakcie pracy i po zakończeniu, z jawnym oznaczeniem przypadków syntetycznych) przy użyciu rzeczywistego klienta Codex CLI i niezależnego klienta testowego, porównanie z Control Room w układzie naprzemiennym, pomiar p95 opóźnienia (cel ≤ 250 ms) i wpływu na przepustowość solvera (cel ≤ 2% spadku mediany przy 1 RPC/s) oraz próba wycofania (`revoke` i `FULLMAG_MCP_PROFILE=off`).

Stan weryfikacji: bramki kontraktowe i jednostkowe `P00–P04` przeszły w kontenerze DEV po remediacji audytowej (oczekują na finalne zatwierdzenie przeglądu); etapy `P05–P09`, pełna integracja `/v2/mcp` oraz pilotaż `O01–O12` pozostają **NOT VERIFIED**.
