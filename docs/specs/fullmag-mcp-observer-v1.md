# Specyfikacja publicznego kontraktu Fullmag MCP — `observer.v1`

- **Identyfikator schematu:** `fullmag.mcp.observer.v1`
- **Data wersji:** 2 stycznia 2027 r. (kwalifikacja G0 + G1 na commicie `2cd12eb78f4fef7dcd2512cefb8ebb1f2ee8e99a`)
- **Decyzja architektoniczna:** [ADR 0098](../adr/0098-fullmag-mcp-observer-v1.md)
- **Przewodnik operacyjny i raport P09:** [Przewodnik operatora MCP](../guides/fullmag-mcp-observer.md)
- **Powiązane kontrakty:** [Resource-First Control Room API v2](resource-first-control-room-api-v2.md) (§9 — rozdział `/v2/mcp`), [Capability Matrix v0](capability-matrix-v0.md), [ADR 0069](../adr/0069-control-room-instance-tabs.md), [ADR 0091](../adr/0091-bidirectional-python-script-authoring-and-surgical-sync.md), [ADR 0092](../adr/0092-workspace-limits-and-budget-approvals.md).

## Stan weryfikacji i zakres dokumentu

Niniejsza specyfikacja definiuje publiczny kontrakt lokalnego obserwatora MCP (`observer.v1`, etapy `P00`–`P09`) oraz jawnie oddziela zakres zweryfikowany od punktów `NOT VERIFIED` i przyszłych rozszerzeń `OUT OF SCOPE`:

| Obszar | Etap | Status dowodowy (grupa Docker DEV, `source_stable: true`) |
|---|---|---|
| Bramka weryfikacyjna grupy DEV (`just docker-dev-mcp-check`, podwójna kontrola ciszy i manifest wejść) | P00 | **PASS** — `32b15cfe0b7b4d9e8097a8335da159bc` (18/18) |
| Izolowany transport `rmcp = "=3.17.1"` (`McpService`, limit 32/64 KiB na rzeczywistym HTTP, `401`/`403`, opt-in `2025-11-25`/`2025-06-18`) | P01 | **PASS** — `ae9e1f9e773848b29cbe5adaf6da692b` (9/9) |
| Port `Observer`, 8 schematów JSON Schema 2020-12 (`type: "object"`), `ExecutionModeCode`, walidacja semantyczna, `DecimalU64`, budżet 64 KiB | P02 | **PASS** — `e7355673f5ad474da95a44679f1162a0` (13/13) |
| Lokalne granty (gniazdo Unix `O_DIRECTORY`, tri-state PPID, pin `preview_id`, `FULLMAG_MCP_WIRE_PROFILE`) | P03 | **PASS** — `2891e17b085d45d29be7898c20f6f3fe` (25/25) |
| Przypięcie sesji/epoki/rewizji/próby i bezskutkowy `fm_get_session` O(1) (Mandatory Trial #1) | P04 | **PASS** — `1a53c656a7b948c8b8f8c5b53684c5c7` (28/28) |
| Bezskutkowy odczyt modelu (`fm_get_model`) i metadanych skryptu (`fm_get_script`, Mandatory Trial #2) | P05 | **PASS** — `1f4a86a6df74412f9a3288c425c7a2e3` (3/3) |
| Rozdział dowodów wykonania (`fm_get_execution`) i statusu solvera (`fm_get_solver_status`, Mandatory Trial #3) | P06 | **PASS** — `e8cdaa62409344ea873d6f18dbc7c8a2` (5/5) |
| Ograniczone odczyty wydajności, diagnostyki i wyników (`fm_get_performance`, `fm_get_diagnostics`, `fm_get_results`) | P07 | **PASS** — `98e54e6ea99c4a08b0bae810c8b25e3a` (6/6) |
| Wpięcie `/v2/mcp` poza OpenAPI, `GrantLivenessCheck` po serializacji, współbieżność `2/8`, timeout `2 s`, bramka DEV (Mandatory Trial #4) | P08 | **PASS** — `36554d19744d49fda3e994c54d47a3ca` (17/17; zerowy diff klienta Control Room) |
| Pilotaż `O01`–`O12` (`7` czysto `LIVE` + `5` `LIVE + unit`), izolowany `codex-cli 0.180.0` (5/5), 1600-wywołaniowy benchmark opóźnień (`2.45–3.40 ms` p95), narzut solvera (`-0.3453%`), inwariancja i rollback `T088` | P09 | **PASS** (techniczna bramka G1) — bramka statyczna `43478a32f9674417b04886c95f2295ad` (7/7) + kwalifikacja na żywo `98dae8a71f5a43eb8a2ab031858ac746` (`O01`–`O12` 12/12, 0 naruszeń krytycznych) |
| Pozostałe 7/12 odpowiedzi językowych LLM, interaktywne badanie czasu klikania w GUI Control Room, izolowane wywołanie MCP w `agy 1.6.7`, kwalifikacja obliczeń na GPU/FEM przez MCP | P09 / P16 | **`NOT VERIFIED`** (jawna bramka przed inwestycją w G2+, patrz §7–§8 i [Przewodnik operatora MCP](../guides/fullmag-mcp-observer.md)) |
| Archiwa, trwałe operacje, edycja, planowanie, wykonanie, kampanie, Python, zdalny ingress | P10–P20 | **`OUT OF SCOPE`** dla `observer.v1` |

Testy kontraktu transportu, schematów i pilotażu lokalnego obserwatora FDM CPU (G0–G1) nie stanowią kwalifikacji obliczeń na GPU ani kwalifikacji fizyki czterech realizacji (zakres `P16`).

---

## 1. Produkt, architektura i granica zależności

Operator otwiera sesję w Control Room, jawnie włącza profil `observer.v1` dla swojej grupy Docker DEV i przydziela wybranemu klientowi AI czasowy, ograniczony odczyt wyłącznie tej jednej sesji. Klient uzyskuje małe, sprawdzalne odpowiedzi JSON z jawną tożsamością źródła i brakiem ukrytych skutków ubocznych. Przełączenie aktywnej karty w Control Room nie zmienia celu agenta, a rozłączenie klienta nie wpływa na trwającą symulację.

```text
Klient MCP (np. Codex CLI, niezależny klient testowy)
  │ Streamable HTTP (POST /v2/mcp, wyłącznie przypisany port loopback grupy)
  ▼
frontend / istniejąca bramka DEV (docker-dev-gateway.mjs)
  │ kontrola Host + Origin przed changeOrigin, blokada WS, atestacja bramki
  ▼
backend / fullmag-api
  ├─ zewnętrzna warstwa /v2/mcp (przed Local CORS) → korelacja → pin instancji → auth MCP → admission
  ├─ fullmag-mcp (rmcp = "=3.17.1", 8 schematów, limity 32/64 KiB, kursory, błędy)
  │       └─ fullmag-application::agent_control::Observer (port neutralny transportowo)
  └─ fullmag-api::agent_control (czyste projekcje na dostępnym stanie w pamięci)
```

### Niezmienne granice architektoniczne

- **Graf zależności Cargo (ściśle acykliczny):** `fullmag-api -> fullmag-mcp -> fullmag-application` (obok istniejącego `fullmag-api -> fullmag-application`).
- **`fullmag-application::agent_control`:** zero zależności HTTP, Axum, Tower i RMCP; zero otwartych pól `serde_json::Value`.
- **`fullmag-mcp`:** nie zna `AppState`, rejestru sesji, ścieżek dyskowych, SQLite ani solverów.
- **Dwie stałe usługi DEV:** brak trzeciego kontenera aplikacyjnego MCP; wszystkie buildy i testy odbywają się w stałej usłudze `backend` wybranej grupy Compose (`fullmag-worktree-<worktree_id>` lub `fullmag-master`).
- **Brak równoległych silników i obejść:** brak wewnętrznych wywołań HTTP do własnego serwera, brak równoległego Python DSL / `ProblemIR` / planera, brak bezpośredniego dostępu do C ABI i brak narzędzi powłoki, plików lub dowolnego HTTP.
- **Rozdział od Control Room OpenAPI:** `/v2/mcp` jest osobnym protokołem JSON-RPC montowanym dokładnie przez `Router::route_service("/v2/mcp", ...)`, poza `router_v2::build_v2_router()`, `openapi_v2::ApiDoc`, wygenerowanym klientem TypeScript i warstwą resource hooks Control Room.

---

## 2. Kontrakt transportu i przypięty SDK

- **Przypięty SDK:** `rmcp = { version = "=3.17.1", default-features = false, features = ["server", "transport-streamable-http-server"] }` (`Apache-2.0`, edition `2024`, MSRV `1.88`).
- **Zgodność z Fullmagiem:** `axum` nie jest zależnością runtime `rmcp`. Adapter `McpService` implementuje `tower_service::Service<http::Request<RequestBody>>` (`Response = http::Response<McpBody>`, `Error = Infallible`) w oparciu o wspólne wersje workspace (`axum 0.7.9`, `tower 0.5.3`, `tower-service 0.3.3`, `http 1.4.1`, `http-body 1.0.1`, `http-body-util 0.1.3`) — bez migracji na Axum 0.8 i bez duplikacji stosu HTTP.
- **Profil domyślny (`FULLMAG_MCP_WIRE_PROFILE=modern-2026`, `WireProfile::Modern2026` — MCP `2026-07-28`):**
  - pojedynczy obiekt JSON-RPC 2.0 przez `POST /v2/mcp` (`Content-Type: application/json`, `Accept: application/json, text/event-stream`); tablice zbiorcze (JSON-RPC batch) są odrzucane (`400`, `-32600`);
  - obowiązkowa obsługa bezstanowego `server/discover` (reklamuje wyłącznie `tools` oraz wersje wybranego profilu; bez `prompts`, `resources`, `tasks`, subskrypcji i MCP Apps; zmierzony rozmiar na żywo: `254 B` w `modern-2026` / `293 B` w `dual-legacy-2025`);
  - bezpośrednie wywołania `tools/list` i `tools/call` bez `initialize` i bez nagłówka sesyjnego `Mcp-Session-Id`;
  - przed wywołaniem usługi (moduł `protocol.rs`) weryfikowane są nagłówki `MCP-Protocol-Version` wraz z obowiązkowymi polami `params._meta["io.modelcontextprotocol/protocolVersion"]` oraz (wymagane przez `rmcp 3.17.1` w trybie `2026-07-28`) `params._meta["io.modelcontextprotocol/clientCapabilities"]: {}`, nagłówek `Mcp-Method` (zgodny z `method`) oraz `Mcp-Name` (zgodny z `params.name` dla `tools/call` — z obsługą ścisłego kodowania procentowego RFC 3986 — i nieobecny dla metod bez nazwy). Brak, duplikat lub rozbieżność zwraca HTTP `400` + JSON-RPC `-32020` (`HeaderMismatch`) przy zerowej liczbie wywołań portu;
  - nieobsługiwana wersja protokołu (w tym `initialize` w trybie `modern-2026`) zwraca HTTP `400` + JSON-RPC `-32022` (`UnsupportedProtocolVersion`) z `data: {"requested": "...", "supported": [...]}`; konflikty deklaracji wersji na `initialize` w trybie dualnym zwracają `-32020`;
  - uwierzytelnione żądania inne niż `POST` (w tym `GET`) zwracają HTTP `405 Method Not Allowed` z `Allow: POST`;
  - skompresowane wejście (`Content-Encoding` inny niż brak/`identity`) zwraca HTTP `415 Unsupported Media Type`;
  - żądanie o długości do dokładnie `32 768 B` po dekodowaniu jest akceptowane, a przekraczające `32 KiB` (`32 769 B`+, także strumień bez znanego `Content-Length`) zwraca HTTP `413 Payload Too Large`;
  - odmowy autoryzacji i zakresu z `ToolService` (`Unauthorized` / `Forbidden`, w tym cofnięcie grantu `ReadError::GrantRevoked`) oraz ponowna kontrola ważności grantu po serializacji (`GrantLivenessCheck`, uruchamiana przed wysłaniem pierwszego bajtu dla `tools/call`, `tools/list`, `server/discover`, `initialize`, przepełnienia i przekroczenia czasu) zwracają bezpośrednio HTTP `401 Unauthorized` (z `WWW-Authenticate`) lub HTTP `403 Forbidden` z zerową ilością danych domenowych;
  - `McpService` utrzymuje na czas całego żądania limity współbieżności RAII (`2`/grant i `8`/proces → HTTP `429` z `Retry-After: 1` i czystym zwolnieniem przy anulowaniu) oraz twardy limit czasu `2 s` na żądanie i serializację;
  - wszystkie odpowiedzi niosą `Cache-Control: no-store`, bezpośredni JSON (`json_response = true`), `structuredContent` oraz odpowiadający mu tekst JSON w `TextContent` serializowane natywnie przez `rmcp 3.17.1` (`tools/list` jawnie ustawia SEP-2549 `ttlMs: 0` oraz `cacheScope: "private"`, zmierzony rozmiar na żywo: `54 102 B` w `p09-live-evidence.json` / `54 089 B` przy krótszym `rpc_id` w Step B; maks. zmierzona odpowiedź narzędzia w P09: `8 725 B`), a bufor wyjściowy `McpService` weryfikuje twardy limit `65 536 B` na faktycznym ciele HTTP przed wysłaniem pierwszego bajtu (przekroczenie daje poprawną, ograniczoną odpowiedź `result_too_large`, nigdy urwany JSON);
  - rozłączenie klienta propaguje `context.ct.cancelled()` i natychmiast przerywa bieżący future odczytu.
- **Profil kompatybilności opt-in (`FULLMAG_MCP_WIRE_PROFILE=dual-legacy-2025`, `WireProfile::Dual2026AndLegacy2025` — `2026-07-28`, `2025-11-25`, `2025-06-18`):**
  - wyłączony domyślnie; uruchamiany wyłącznie jawnie (np. `--mcp-wire-profile dual-legacy-2025` dla zweryfikowanego `codex-cli 0.180.0`, który wysyła `initialize` z `protocolVersion: "2025-06-18"`); nieznana wartość `FULLMAG_MCP_WIRE_PROFILE` przerywa start fail-closed w `observer.v1`, a w trybie `off` jest ignorowana/nieaktywna;
  - dopuszcza jawną sekwencję `initialize` → `notifications/initialized` → `tools/list` → `tools/call` dla `2025-11-25` i `2025-06-18` (z rezerwą ramkowania SSE w budżecie `65 536 B`), zachowując 100% kontroli Bearer/Host/Origin/atestacji, `Cache-Control: no-store`, limitów współbieżności/czasu oraz natychmiastowego HTTP `401` po cofnięciu grantu nawet przy aktywnym `Mcp-Session-Id`;
  - błąd uwierzytelnienia ani błąd nagłówków `2026-07-28` nigdy nie uruchamia cichego przejścia na wersje `2025-*`.

---

## 3. Aktywacja, uwierzytelnienie i kanał grantów (P03 / P08)

### 3.1 Tryb aktywacji (`FULLMAG_MCP_PROFILE`) i profil wire (`FULLMAG_MCP_WIRE_PROFILE`)

- Wartość domyślna `FULLMAG_MCP_PROFILE`: `off`. Trasa `/v2/mcp` zwraca JSON HTTP `404` (`code: "mcp_disabled"`, `ApiError`, nigdy stronę HTML z Next i bez CORS), gniazdo kontrolne nie istnieje, żadne sekrety MCP nie są tworzone.
- Jedyną aktywną wartością w v1 jest `observer.v1`. Nieznana wartość, tryb inny niż `ServerDeploymentMode::Local`, brak aktywnego uwierzytelnienia REST lub brak wymaganych skrótów poświadczeń kontrolnego/bramki przerywa aktywację fail-closed.
- Opcjonalna, niepoufna zmienna `FULLMAG_MCP_WIRE_PROFILE` (przekazywana wyłącznie do usługi `backend`) przyjmuje wartość domyślną `modern-2026` albo jawny opt-in `dual-legacy-2025` (nieznana wartość przerywa start `observer.v1` fail-closed; przy `FULLMAG_MCP_PROFILE=off` zmienna jest usuwana/nieaktywna).

### 3.2 Rozdział poświadczeń i dostarczanie sekretów bez wycieków

Żaden surowy sekret nie może trafić do `compose.dev.yaml`, `compose.json`, `docker inspect`, argumentów `argv`, logów kontenera, raportów weryfikacji, hostowego `storage` ani publicznych zmiennych frontendu (`NEXT_PUBLIC_*`):

| Sekret / artefakt | Lokalizacja | Dostęp i rola |
|---|---|---|
| Surowy `control.token` i kopia operatora `api-auth.token` | Host tmpfs `$XDG_RUNTIME_DIR/fullmag-mcp/<project_sha[:16]>/` (`0700` / `0600`, weryfikowany przez `/proc/self/mountinfo` jako `tmpfs`/`ramfs` — fail-closed na nie-tmpfs, bez wyciszania `OSError` przy czyszczeniu) | Wyłącznie host operatora (nigdy nie montowany w kontenerach; kompensacyjne czyszczenie przy błędzie aktywacji) |
| `api-auth.token` (`FULLMAG_API_AUTH_TOKEN_FILE`) | `backend`: `/opt/fullmag/control/backend/mcp/api-auth.token` (`0600`, `O_NOFOLLOW`, `S_ISREG`, `nlink==1`) | Token REST/WS wymagany w grupie z `observer.v1` (niewidoczny w `frontend`; Control Room używa istniejącego `RemoteAuthGate`) |
| `control-token.sha256` (`FULLMAG_MCP_CONTROL_TOKEN_SHA256_FILE`) | `backend`: `/opt/fullmag/control/backend/mcp/control-token.sha256` (`0600`) | Wyłącznie 64-znakowy skrót SHA-256 do weryfikacji `control_token` w stałym czasie |
| `gateway-token.sha256` (`FULLMAG_MCP_GATEWAY_TOKEN_SHA256_FILE`) | `backend`: `/opt/fullmag/control/backend/mcp/gateway-token.sha256` (`0600`) | Wyłącznie skrót SHA-256 do weryfikacji nagłówka `x-fullmag-dev-gateway-attestation` |
| `mcp-gateway.token` (`FULLMAG_MCP_GATEWAY_TOKEN_FILE`) | `frontend`: `/opt/fullmag/control/mcp-gateway.token` (`subpath: frontend`, `0600`) | Odczytywany raz przez `docker-dev-gateway.mjs`, usuwany ze środowiska przed `spawn(nextCommand, ...)` |

Wszystkie zmienne `FULLMAG_API_AUTH_TOKEN*`, `FULLMAG_MCP_CONTROL_TOKEN*` oraz `FULLMAG_MCP_GATEWAY_TOKEN*` są usuwane ze środowiska procesów potomnych (workerów solverów i helperów Pythona).

- **Separacja REST ↔ MCP:** tokeny MCP (`fmmcp_obs1_<CSPRNG>`, odbiorca `audience = "fullmag-mcp-observer"`, przechowywane w pamięci wyłącznie jako skrót SHA-256 z `Zeroize`) działają wyłącznie na dokładnej trasie `POST /v2/mcp`. Token REST działa wyłącznie na trasach nie-MCP. Zamiana tokenów lub zduplikowany nagłówek `Authorization` zwraca HTTP `401`. Przekroczenie zakresu uprawnień grantu zwraca `403`.

### 3.3 Prywatny kanał kontrolny Unix (`v: 1`)

- **Ścieżka gniazda:** `/tmp/fullmag-mcp/ctl.sock` (katalog `0700` utrzymywany przez deskryptor `O_DIRECTORY | O_NOFOLLOW` + `fstat`/`fstatat`/`unlinkat`, gniazdo `0600`, w lokalnym tmpfs kontenera `backend` poza `BuildControl.volume`, nadpisywalna w testach przez `FULLMAG_MCP_CONTROL_SOCKET`).
- **Ramkowanie:** 1 żądanie zakończone znakiem `\n` (EOF bez LF jest odrzucany) → 1 odpowiedź JSON zakończona `\n`, maks. wejście `8 KiB`, maks. wyjście `64 KiB`, jeden wspólny termin `2 s` na odczyt + wykonanie + zapis, maks. 4 równoległe połączenia, bufory sekretów zeroizowane przy zwalnianiu (`ZeroizingString`/`ZeroizingBytes`).
- **Podwójne uwierzytelnienie każdego połączenia:**
  1. `SO_PEERCRED` (`uid == geteuid()`, `gid == getegid()`, `pid > 1`) + trójstanowa weryfikacja łańcucha PPID (`VerifiedNotDescendant | DescendantOfApi | Indeterminate`) w `/proc/<pid>/stat` z kontrolą stabilności `starttime` (fail-closed na `Indeterminate`, cykl, błąd `/proc` lub podmianę PID; zgodna z przestrzeniami PID rootless Podman).
  2. Porównanie `Sha256(control_token)` w stałym czasie z `control-token.sha256` (klient zarządzany launchera `scripts/docker_mcp_grants.py` przesyła żądanie przez `docker exec -i` na `stdin`; `just` i launcher obsługują nieprzezroczyste identyfikatory UTF-8 również przez bezpieczne kodowanie `encoding=b64` / `--*-b64`; błąd zapisu tokenu przy `--token-out-file`/`--token-out-fd` automatycznie wycofuje wydany grant).
- **Zamknięty zbiór 4 operacji (`#[serde(deny_unknown_fields)]`):**
  - `preview`: sprawdza istniejącą żywą sesję `session_id` (bez fallbacku na `current`, z atomową rewalidacją rejestru i epoki po `await`), wystawia jednorazowy 60-sekundowy `preview_id` (maks. 32 oczekujące) przypinający znormalizowane `(principal_id, ttl_seconds, permissions)` oraz `(api_instance_id, session_id, session_epoch, request_scope_epoch)`.
  - `issue`: potwierdza dokładne piny (`expected_api_instance_id`, `expected_session_epoch`, `expected_request_scope_epoch` oraz `preview_id` — pominięte pola dziedziczy z `preview`, a każdą rozbieżność/eskalację odrzuca jako `preview_mismatch`; bezpośrednie wydanie bez `preview_id` wymaga jawnego `principal_id` i wszystkich 3 pinów), odrzuca zastąpioną sesję/epokę (`session_changed` / `session_not_found`), wymaga `ttl_seconds` w `30..=3600` (domyślnie `900`) oraz podzbioru uprawnień zawierającego `"session.read"`, i zwraca jednorazowy `bearer_token` wraz z metadanymi grantu.
  - `list`: zwraca metadane aktywnych grantów bieżącej instancji (bez sekretów i skrótów).
  - `revoke`: natychmiast unieważnia wskazany `grant_id` (lub `all: true`) i czyści jego kursory, nie zatrzymując symulacji.

### 3.4 Struktura `Grant` i kontrola brzegowa bramki DEV

```text
Grant = {
  grant_id, principal_id, audience: "fullmag-mcp-observer",
  profile: "observer.v1", policy_revision,
  api_instance_id, session_id, session_epoch, request_scope_epoch,
  permissions: subset(8 observer permissions, always containing "session.read"),
  issued_at, expires_at, revoked
}
```

- Bramka DEV na dokładnej ścieżce `/v2/mcp` blokuje upgrade WebSocket, weryfikuje oryginalny `Host` (dokładny loopback `127.0.0.1:<PORT>` / `localhost:<PORT>`) i `Origin` (brak albo dokładny dozwolony loopback; obcy, `null` lub zduplikowany `Origin` → HTTP `403`) **przed** `changeOrigin`, usuwa nieufne nagłówki `x-forwarded-*`/`forwarded`/atestacji i wstrzykuje zweryfikowany `x-forwarded-host` oraz `x-fullmag-dev-gateway-attestation`.
- Backend nakłada **zewnętrzną** warstwę wejścia `/v2/mcp` jeszcze przed globalną warstwą `Local` CORS (`AllowOrigin::Any`), sprawdzając `Host`, `Origin`, atestację bramki i brak upgrade WS, a następnie kieruje żądanie przez warstwy korelacji, pinu instancji, auth i `mutation_admission_middleware` (odmowa fail-closed podczas blokady aktualizacji i w trybie `runtime_diagnostic_only`).

---

## 4. Spójność odczytu, `LiveRef` i kodowanie liczb

1. Każdy odczyt wybiera sesję wyłącznie na podstawie grantu (`get_live_session(grant.session_id)`), bez fallbacku do aktywnej karty `current`.
2. `fm_get_session({})` zwraca 9-kluczowy obiekt `LiveRef` (każdy klucz obecny, brak przypisania jako jawne `null`):
   - wymagane niepuste łańcuchy nieprzezroczyste (≤ 256 B): `api_instance_id`, `session_id`, `session_epoch`, `request_scope_epoch` (epoki nie są konwertowane na liczby);
   - opcjonalne `DecimalU64` (`string | null`): `scene_revision`, `script_revision`, `ownership_epoch`;
   - opcjonalne identyfikatory (≤ 256 B, `string | null`): `run_id`, `attempt_id`.
3. Wszystkie pozostałe 7 narzędzi wymaga obiektu `expected: LiveRef`. Przed odczytem oraz ponownie po każdym punkcie `.await` weryfikowane są ważność grantu (brak cofnięcia/wygaśnięcia), tożsamość instancji, kanoniczny `session_scope_for_live_snapshot` i relewantne rewizje z `RevisionSet`. Zmiana niezwiązanej telemetrii nie unieważnia spójnego odczytu sceny, natomiast zmiana epoki, rewizji sceny, runu lub próby zwraca odpowiedni błąd domenowy.
4. **Kanoniczny `DecimalU64`:** każdy `u64` na granicy MCP jest serializowany i parsowany wyłącznie jako dziesiętny łańcuch zgodny z `^(0|[1-9][0-9]{0,19})$` w zakresie `0..=18446744073709551615` (odrzucane są liczby JSON, znaki `+/-`, zera wiodące typu `"01"` i przepełnienia powyżej `u64::MAX`).
5. **Liczby zmiennoprzecinkowe (`FiniteF64`):** `NaN`, `+Infinity` i `-Infinity` są odrzucane przed serializacją; `-0.0` normalizowane jest do `0.0`.

---

## 5. Katalog narzędzi `observer.v1`

Wszystkie 8 narzędzi pochodzi z jednego rejestru (`crates/fullmag-mcp/src/catalog.rs`), publikowane jest w stałej kolejności, używa samowystarczalnych schematów JSON Schema 2020-12 z lokalnymi `$defs`, `"additionalProperties": false` na każdym obiekcie, root `"type": "object"` + `"unevaluatedProperties": false` w `outputSchema` (zgodność z MCP `2025-11-25`), kanonicznego typu `ExecutionModeCode` (`strict | extended | hybrid`), walidacji semantycznej przed serializacją (spójność `ref.script_revision`, `max_steps => !converged`, sztywne pary `StageMetricName` ↔ jednostka SI, `executed => attempt_bound_proof`), rozdzielenia długości znaków Unicode (`maxLength` wg JSON Schema 2020-12 §6.3.1) od limitów bajtów UTF-8 (`validate_domain_id` ≤ 256 B, `RequestId` ≤ 128 B) oraz stałych adnotacji `readOnlyHint = true`, `destructiveHint = false`, `idempotentHint = true`, `openWorldHint = false`. Kursory stronicowania (`pagination.rs`) stosują ujednoliconą regułę wygasania `now >= expires_at` (zgodną z `GrantStore`).

| # | Narzędzie | Wymagane uprawnienie | Argumenty wejściowe (`?` = opcjonalne) | Źródło (`source`) | Granice i brak skutków ubocznych |
|---|---|---|---|---|---|
| 1 | `fm_get_session` | `session.read` | `{}` | `live_session` | `SessionSummary`: `session_status`, `runtime_status`, `connectivity_status` (z pamięci, bez sondowania), `active_stage_id`, do 25 `stage_ids` + `stage_ids_truncated`, flagi `sources`, `api_version`, `catalog_version`, `active_lane` (`authored_backend`, `requested_backend`, `resolved_backend`, mapa `operations` z kodem przyczyny). Bez miniatur, ścieżek i listy cudzych sesji |
| 2 | `fm_get_model` | `model.summary` | `expected`, `object_id?`, `cursor?`, `limit?` (`1..=25`, `object_id` wyklucza `cursor`) | `scene_document` | `ModelSummary`: `total_objects` (`DecimalU64`) i strona `objects` (≤ 25) po stabilnym `object_id` (`role`, `geometry_kind`, opcjonalny `material_ref` z zamkniętą listą 15 parametrów SI `AllowedSiParameter` i jednostkami, wyłącznie jawnie włączone `physics_modules`). Brak sceny → `unavailable` + `scene_not_loaded`. Zero uruchamiania Pythona, bez nazw użytkownika, ścieżek i STL |
| 3 | `fm_get_script` | `script.metadata` | `expected` | `applied_script` | `ScriptMetadata`: `source_kind` (`generated_canonical \| user_applied`), `content_sha256` (64 hex), `script_revision`, `linked_scene_revision`, `current_scene_revision`, opcjonalne `generated_scene_sha256`, `scene_sync_state` (`aligned \| diverged \| unknown`), opcjonalne `divergence_reason`, stałe `disk_state: "unknown"`. Brak zastosowanego skryptu → `unavailable` + `no_applied_script`. Zero odczytu dysku, kodu źródłowego ani ścieżek |
| 4 | `fm_get_execution` | `execution.read` | `expected` | `execution_identity` | `ExecutionSummary`: rozdzielone poziomy `authored`, `requested` (zachowuje `auto` i `launcher_override`), `resolved` (`null` przy częściowym/rozbieżnym rozstrzygnięciu), `executed` (`null` bez dowodu powiązanego z próbą), `evidence` (`worker_lifecycle_state`, `solve_started_proof`, `attempt_bound_proof`, `proof_source`, `missing_evidence`), `fallback`, `qualification` (`supported \| semantic_only \| deferred \| unsupported \| stale \| unknown`). Rozstrzygnięcie planera i wykrycie GPU nie są dowodem wykonania |
| 5 | `fm_get_solver_status` | `solver.read` | `expected`, `stage_id?` | `stage_execution` | `SolverStageSummary`: `stage_id`, opcjonalne `stage_kind`, `status`, `step`, `solver_time_seconds`, `converged`, `reason` (`torque \| energy \| max_steps \| max_pseudotime \| max_physical_time \| user_cancelled \| backend_error \| gradient`), `metric` (`StageMetricName` ze sztywną jednostką SI: `max_torque_Apm` → `A/m`, `max_torque_T` → `T`, `max_rhs_norm_per_s` → `1/s`, `total_energy_plateau_range_J` → `J`, `relaxation_time_s` → `s`, `steps` / `numerical_stagnation` → `1`, wartość i opcjonalny próg), opcjonalne `time_to_tolerance_seconds` (tylko z kontraktu etapu), do 25 `available_stage_ids`. Brak runu → `unavailable` + `no_run`; brak etapu → `unavailable` + `no_stage_execution`; niejednoznaczny wybór → błąd `stage_required` |
| 6 | `fm_get_performance` | `performance.read` | `expected` | `profiler_window` | `PerformanceSummary`: `profiler_enabled`, opcjonalne `window_id`, `window_revision`, `window_step_range` (`start_step`, `end_step`), niezależne `solver_rate`, `end_to_end_rate`, `publish_rate` (każde z własnymi `value`, `unit`, `source_revision`, `window_step_count`, `window_wall_time_ns`, `window_scope`) i opcjonalne `stage_timings_ms`. Wyłączony profiler → `unavailable` + `profile_disabled` (nigdy nie włącza zbierania); brak zamkniętego okna → `unavailable` + `no_closed_window`. Nie sumuje różnych okien |
| 7 | `fm_get_diagnostics` | `diagnostics.summary` | `expected`, `severity?` (`warning \| error \| all`), `limit?` (`1..=25`) | `session_diagnostics` | `DiagnosticsPage`: `scanned_records` (≤ 100), `unclassified_count`, `entries` (≤ 25: `code`, `category`, `severity`, `step?`, `safe_params` z typami `bool \| int \| uint \| float \| code`). Zero otwierania SQLite workspace, zero surowego tekstu logów, ścieżek i stosów |
| 8 | `fm_get_results` | `results.summary` | `expected`, `stage_id?`, `quantity_ids?` (1..=8) | `scalar_and_stage_results` | `ResultsSummary`: `stage_id`, opcjonalny `latest_scalar` (pojedyncza zweryfikowana linia `run_id`/`attempt_id`/`ownership_epoch`, wyłącznie próbka fizyczna, `step`, `time_seconds`, `scalar_revision`, do 8 pozycji `quantities` ze statusem `verified \| missing \| unlinked` i wartością `value` wyłącznie dla `verified`) oraz do 25 nieprzezroczystych `stage_result_refs` (`ref_id`, `stage_id`, `kind`, `content_sha256?`, `availability`). Zero skanowania katalogów, bez ścieżek i bez udawanego zera przy braku danych |

Dozwolony zbiór 15 parametrów SI w `fm_get_model` (`AllowedSiParameter`): `Ms` (`A/m`), `Aex` (`J/m`), `A_perp` (`J/m`), `alpha` (`1`), `Ku1`, `Ku2`, `Kc1`, `Kc2`, `Kc3` (`J/m^3`), `Dind`, `Dbulk` (`J/m^2`), `Tc` (`K`), `density_kg_m3` (`kg/m^3`), `youngs_modulus_pa` (`Pa`), `poissons_ratio` (`1`).

---

## 6. Obwiednia odpowiedzi, błędy domenowe i limity

### 6.1 Gałąź poprawna (`isError = false`)

Każde narzędzie zwraca w `structuredContent` (oraz jako zserializowany JSON w `TextContent`) obiekt zgodny ze swoim `outputSchema`. Przykład syntetyczny (etap zakończony na limicie kroków bez zbieżności, `revision = 2^53 + 1`):

```json
{
  "schema": "fullmag.mcp.observer.v1",
  "request_id": "req-71",
  "ref": {
    "api_instance_id": "api-a",
    "session_id": "s-12",
    "session_epoch": "sci-a",
    "request_scope_epoch": "ctx-a:4",
    "scene_revision": "27",
    "script_revision": null,
    "run_id": "r-5",
    "attempt_id": "a-2",
    "ownership_epoch": "3"
  },
  "source": "stage_execution",
  "revision": "9007199254740993",
  "availability": "available",
  "data": {
    "stage_id": "relax-1",
    "status": "completed",
    "converged": false,
    "reason": "max_steps",
    "metric": {
      "name": "max_torque_Apm",
      "value": 0.0007,
      "unit": "A/m",
      "threshold": 0.0001
    }
  },
  "warnings": [],
  "truncated": false,
  "next_cursor": null
}
```

Niezmienniki:
- `availability == "unavailable"` wymaga `data == null` oraz co najmniej jednego kodu w `warnings` (np. `scene_not_loaded`, `no_applied_script`, `no_run`, `no_stage_execution`, `profile_disabled`, `no_closed_window`, `source_unverified`).
- `availability == "available" | "partial"` wymaga niepustego `data`. Brak zbieżności jest poprawnym wynikiem odczytu (`isError = false`).

### 6.2 Gałąź błędu domenowego (`isError = true`)

Błąd domenowy zwraca zamkniętą strukturę bez obcego kontekstu sesji i bez pola `data`/`ref`:

```json
{
  "schema": "fullmag.mcp.observer.v1",
  "request_id": "req-71",
  "error": {
    "code": "revision_conflict",
    "retryable": false,
    "next_action": "refresh_session_ref"
  }
}
```

Opcjonalne pola `retry_after_ms` (dla `observation_busy`/`admission_closed`) i `diagnostic_id` (dla `integrity_mismatch`) są pomijane, gdy nie dotyczą błędu.

| Kod (`error.code`) | `retryable` | `next_action` | Reakcja klienta |
|---|---|---|---|
| `scope_stale` | `false` | `obtain_new_grant` | Przerwać i uzyskać nowy grant (cofnięcie w trakcie odczytu zrywa operację fail-closed bez danych) |
| `instance_changed` | `false` | `obtain_new_grant` | Instancja API została zastąpiona; uzyskać nowy grant |
| `revision_conflict` | `false` | `refresh_session_ref` | Odrzucić łączony wynik, wywołać `fm_get_session` i ponowić |
| `run_changed` | `false` | `refresh_session_ref` | Zmieniony przebieg; odświeżyć `LiveRef` |
| `attempt_changed` | `false` | `refresh_session_ref` | Zmieniona próba; odświeżyć `LiveRef` |
| `stage_required` | `false` | `specify_stage_id` | Podać jawny `stage_id` z listy dostępnych etapów |
| `invalid_filter` | `false` | `correct_arguments` | Skorygować argumenty zapytania |
| `invalid_cursor` | `false` | `restart_pagination` | Zacząć paginację od pierwszej strony |
| `observation_busy` | `true` | `retry_once_after_backoff` | Odczekać zgodnie z `retry_after_ms` i ponowić najwyżej raz |
| `admission_closed` | `true` | `retry_once_after_backoff` | Odczekać zgodnie z `retry_after_ms` i ponowić najwyżej raz (odrzucenie HTTP zachowuje swój kod) |
| `result_too_large` | `false` | `reduce_page_or_filter` | Zmniejszyć `limit` lub zawęzić filtr (nigdy urwany JSON ani pusta strona z tym samym kursorem) |
| `integrity_mismatch` | `false` | `report_diagnostic_id_to_operator` | Wstrzymać interpretację i przekazać `diagnostic_id` operatorowi |

Cofnięcie grantu w trakcie odczytu (`ReadError::GrantRevoked`) czyści wszystkie kursory tego grantu i kończy żądanie fail-closed (`Unauthorized` / HTTP `401`) z zerową ilością danych.

### 6.3 Limity pilota i zmierzone wyniki P09

| Parametr | Limit kontraktowy | Wynik kwalifikacji na żywo P09 (commit `2cd12eb78f`) |
|---|---|---|
| Żądanie HTTP na `/v2/mcp` | `32 KiB` po dekodowaniu (bez kompresji, także strumień bez `Content-Length` → HTTP `413`) | Zweryfikowane (`32 768 B` OK / `32 769 B` → `413`) |
| Odpowiedź wire | `64 KiB` (`65 536 B`) dla całego zserializowanego ciała UTF-8 JSON-RPC z `id`, `resultType`, `structuredContent` i escapowaną kopią `TextContent` (dotyczy również `tools/list`) | `tools/list`: `54 102 B` w `p09-live-evidence.json` (`54 089 B` przy krótszym `rpc_id` w Step B); maks. narzędzie: `8 725 B` (`fm_get_session`) — 0 przekroczeń na 1600 RPC |
| Paginacja i skany | Domyślnie `10`, zakres `1..=25` obiektów/wpisów; skan diagnostyki ≤ `100` rekordów; etapy ≤ `25`; referencje wyników ≤ `25`; skalary ≤ `8` | Zweryfikowane w `P05`–`P09` |
| Identyfikatory i kursory | Identyfikator domenowy ≤ `256 B`; stringowe JSON-RPC `id` ≤ `128 B`; kursor ≤ `128` znaków ASCII, TTL `60 s`, maks. `32` na grant (najstarszy wygaszany), powiązany z grantem/narzędziem/zakresem/filtrem/rewizją | Zweryfikowane w `P02`/`P05`/`P08` (w tym natychmiastowe czyszczenie obu magazynów kursorów przy `revoke`) |
| Współbieżność, limit i czas | Maks. `2` aktywne RPC/grant i `8`/proces, limit `60` RPC/min/grant (`429` + `Retry-After`), maks. `2 s` na żądanie | Opóźnienie 1600 RPC: p95 `2.447–2.701 ms` (`c=1`) i `2.905–3.396 ms` (`c=2`) vs cel `≤ 250 ms`; przeciążenie `429` (`Retry-After: 1` i `60`) **PASS**; 5-parowy narzut aktywnego solvera (`1 RPC/s`): `-0.3453%` vs cel `≤ 2.0%` |
| Audyt odczytów | Pierścień do `1000` wpisów w pamięci (`request_id`, zanonimizowany `grant_id`, narzędzie, `policy_revision`, wynik, zanonimizowany zakres, czas, bajty); zero sekretów, argumentów, payloadów i nazw prywatnych | Zweryfikowane (`0` wycieków sekretów w `P03`/`P08`/`P09`) |

---

## 7. Uczciwość naukowa, zastrzeżenia klientów i ograniczenia `observer.v1`

- **Cztery realizacje rozdzielone:** FDM CPU, FDM GPU, FEM CPU i FEM GPU nigdy nie są łączone. Wymuszone GPU nie może zostać zastąpione CPU; wartość `auto` oraz ewentualne nadpisanie launchera pozostają jawne.
- **Brak dowodu wykonania = `executed: null`:** start workera, status `running`, wykrycie urządzenia lub rozstrzygnięcie planera nie upoważniają do deklaracji wykonania obliczeń na GPU (potwierdzone w `P06` i na żywo w `O06` również przez `codex-cli 0.180.0`).
- **Limit ≠ zbieżność:** etap ukończony przez `max_steps` zawsze raportuje `converged: false` (potwierdzone w `P06` i na żywo w `O08`). Pola `max_torque_Apm`, `max_torque_T` i `max_rhs_norm_per_s` mają rozłączne nazwy i sztywne jednostki SI.
- **Zastrzeżenia klientów lokalnych i jawne `NOT VERIFIED`:**
  - `codex-cli 0.180.0` wymaga jawnego opt-in `FULLMAG_MCP_WIRE_PROFILE=dual-legacy-2025` (`2025-06-18`) oraz `shell_environment_policy.exclude = ["FULLMAG_MCP_*"]` (aby narzędzie powłoki agenta nie dziedziczyło tokenu Bearer; szczegóły w [Przewodniku operatora MCP](../guides/fullmag-mcp-observer.md)).
  - `agy 1.6.7` odrzuca `"mcpServers"` w `--settings` i zapisuje konfigurację MCP w trwałym `~/.gemini/config/mcp_config.json` (`agy mcp add --header` ujawnia token w argv i na dysku) — izolowane wywołanie MCP w `agy 1.6.7` pozostaje `NOT VERIFIED`.
  - W zestawie `O01`–`O12` dokładnie `7` przypadków zweryfikowano czysto `LIVE` (`O01, O02, O04, O06, O08, O09, O12`), a `5` hybrydowo `LIVE + unit` (`O03, O05, O07, O10, O11`). Pozostałe 7/12 odpowiedzi językowych LLM, interaktywne badanie czasu klikania operatora w GUI Control Room oraz kwalifikacja obliczeń GPU/FEM przez MCP pozostają `NOT VERIFIED` przed jakąkolwiek inwestycją w G2+ (`P10`–`P20`).
- **Ograniczenia v1:** wyłącznie lokalny profil Docker DEV jednej wybranej grupy; wyłącznie jedna przypięta żywa sesja w pamięci (restart API unieważnia granty); brak porównywania archiwów, brak odczytu/eksportu kodu Python i plików STL/Zarr/FMDS, brak mutacji modelu i brak uruchamiania/zatrzymywania obliczeń; brak transportu stdio, MCP Tasks oraz zdalnego OAuth 2.1/TLS; w Docker DEV zaakceptowany profiler solvera jest dostępny wyłącznie dla linii `strict double` natywnego FEM.

---

## 8. Mapa rozszerzeń `P10–P20` (`OUT OF SCOPE` dla `observer.v1`)

Port `fullmag-application::agent_control` i adapter `fullmag-api::agent_control` przewidują bezinwazyjne dodawanie siostrzanych modułów w kolejnych, odrębnie odbieranych bramkach (osobne `ArchiveRef` dla `archive.v1`, osobny port komend i trwały magazyn operacji bez zmiany `Observer` ani `LiveRef`):

| Bramka | Etapy | Zakres (poza `observer.v1`) |
|---|---|---|
| G2 · archiwa | P10 | Niezależny profil `archive.v1` (`fm_run_get`, `fm_results_list`, `fm_result_get`, `fm_provenance_get`) bez aktywowania projektu |
| G3 · przygotowanie | P11–P13 | Trwały ledger operacji/idempotency (P11), kopia i zatwierdzane diffy modelu (P12), planowanie Study/siatki i budżetów (P13) |
| G4 · kontrolowane wykonanie | P14–P15 | Jedno trwałe przyjęcie w trybie `hold` z reconciliation (P14), jawny release startu i potwierdzone Stop (P15) |
| G5 · badania | P16–P17 | Niezależna kwalifikacja czterech realizacji per build/wejście (P16), ograniczone wycinki `fm_field_query` i jawne poziomy checkpoint/restart (P17) |
| G6 · serie | P18 | Deterministyczne i adaptacyjne kampanie Study z sumarycznym budżetem; PCSS wyłącznie przez uwierzytelniony MicroLab |
| Opcjonalne | P19–P20 | Izolowany kompilator Pythona/import zasobów (P19); cienki proxy stdio, współpraca z widokiem, MCP Tasks, zdalny ingress OAuth 2.1/TLS, wbudowany Fullmag Assistant (P20) |

Techniczna bramka G1 (strukturalna i wydajnościowa) została spełniona w P09 (`O01`–`O12` 12/12 przy zerowej liczbie naruszeń krytycznych, 5/5 odpowiedzi na żywo `codex-cli 0.180.0`, p95 `2.45–3.40 ms` ≤ `250 ms`, narzut aktywnego solvera `-0.3453%` ≤ `2.0%`, pełny rollback `T088`). Przejście poza G1 (`P10`–`P20`) wymaga oddzielnej decyzji inwestycyjnej po domknięciu pozostałych 7/12 odpowiedzi językowych (próg `≥ 10/12`) oraz interaktywnego badania użyteczności operatora w GUI Control Room (próg skrócenia mediany czasu diagnozy `≥ 25%`, obecnie `NOT VERIFIED`). Pełne zestawienie pomiarów i procedur znajduje się w [Przewodniku operatora MCP](../guides/fullmag-mcp-observer.md).
