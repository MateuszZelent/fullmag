# Fullmag MCP Observer (`observer.v1`) — przewodnik operatora i klientów

- **Profil:** `observer.v1` (`fullmag.mcp.observer.v1`)
- **Decyzja architektoniczna:** [ADR 0098](../adr/0098-fullmag-mcp-observer-v1.md)
- **Kontrakt publiczny:** [Specyfikacja Fullmag MCP `observer.v1`](../specs/fullmag-mcp-observer-v1.md)
- **Separacja od API przeglądarkowego:** [Resource-First Control Room API v2 §9](../specs/resource-first-control-room-api-v2.md)
- **Polityka grup Docker DEV i storage:** [Polityka worktree, buildów i storage](fullmag-build-storage-governance.md)
- **Kontrakt przypadków odbiorowych P09:** [scripts/mcp/fixtures/observer_cases.json](../../scripts/mcp/fixtures/observer_cases.json)

## Status weryfikacji (ważne)

Ten przewodnik opisuje obsługę operacyjną profilu `observer.v1` (G1, P00–P09) zweryfikowaną na gałęzi `antigravity/fullmag-mcp-observer` (commit `2cd12eb78f4fef7dcd2512cefb8ebb1f2ee8e99a`, grupa `fullmag-worktree-fullmag-mcp-observer-ad9570eec15b0730`, port `3271`) oraz jawnie rozdziela elementy potwierdzone od pozostających `NOT VERIFIED` lub `OUT OF SCOPE`:

| Obszar | Status dowodowy |
|---|---|
| Bramki kontraktowe `P00`–`P07` (transport `rmcp = "=3.17.1"`, 8 schematów, granty Unix/tmpfs, kontekst, 8 projekcji in-memory) | **PASS** w grupie DEV (`P00` 18/18, `P01` 9/9, `P02` 13/13, `P03` 25/25, `P04`–`P07` PASS) |
| Pełne wpięcie routera `/v2/mcp`, bramki DEV i brak diffu OpenAPI (`P08`) | **PASS** (`3d33f094...` + `2cd12eb7...`; `P08` 17/17, zero diffu w `apps/control-room/src/kernel/api/generated/`) |
| Pilotaż techniczny `P09` (O01–O12 strukturalnie, `pre-connect` 7/7, 1600 odczytów opóźnień, przeciążenie `429`, 5-parowy narzut solvera, niezmienność naukowa, izolowany `codex-cli 0.180.0` 5/5, rollback `T088`) | **PASS** (szczegóły i podział `LIVE` vs `LIVE + unit backing` w §8; `P09` unittest 7/7) |
| Badanie czasu klikania człowieka w przeglądarce Control Room, pełna ocena językowa pozostałych 7/12 przypadków w LLM, wywołanie live MCP z `agy 1.6.7`, kwalifikacja fizyki/GPU (`P16`) | **`NOT VERIFIED`** (nie zastępowane testami automatycznymi) |
| Archiwa, trwałe operacje, edycja modelu, uruchamianie obliczeń, kampanie, Python, zdalny ingress (`P10–P20`) | **`OUT OF SCOPE`** dla `observer.v1` |

---

## 1. Architektura i granice bezpieczeństwa

Profil `observer.v1` udostępnia wybranemu klientowi MCP **wyłącznie odczyt** jednej, jawnie przypiętej żywej sesji w jednej grupie Docker Compose (`fullmag-master` albo `fullmag-worktree-<worktree_id>`).

```text
Klient MCP (Codex CLI 0.180.0 / Antigravity 1.6.7 / klient testowy)
  │ Streamable HTTP: POST http://127.0.0.1:<PORT>/v2/mcp
  │ Authorization: Bearer fmmcp_obs1_<...>
  ▼
frontend / istniejąca bramka DEV (apps/control-room/scripts/docker-dev-gateway.mjs)
  │ kontrola surowego Host i Origin przed changeOrigin, blokada WS Upgrade,
  │ usuwanie x-forwarded-*/forwarded/atestacji klienta, wstrzyknięcie atestacji bramki
  ▼
backend / fullmag-api (ta sama stała usługa DEV — bez 3. kontenera)
  ├─ zewnętrzna warstwa /v2/mcp (przed Local CORS) → korelacja → pin instancji → auth MCP → admission
  ├─ fullmag-mcp (rmcp = "=3.17.1", 8 zamkniętych schematów, limity 32 KiB / 64 KiB)
  └─ fullmag-api::agent_control (czyste projekcje in-memory, bez skutków ubocznych)
```

Kluczowe niezmienniki:

- **Brak trzeciego kontenera:** MCP działa wewnątrz stałego kontenera `backend` wybranej grupy DEV przez istniejącą bramkę `frontend`.
- **Rozdział protokołów:** `POST /v2/mcp` jest montowany poza `router_v2::build_v2_router()`, `openapi_v2::ApiDoc` i wygenerowanym klientem Control Room.
- **Brak skutków ubocznych:** odczyty nigdy nie tworzą sesji, nie przełączają aktywnej karty Control Room, nie uruchamiają Pythona, nie czytają plików z dysku, nie włączają profilera solvera, nie otwierają SQLite workspace i nie odnawiają dzierżaw GPU.
- **Izolacja sesji:** grant jest przypięty niezmiennie do `(api_instance_id, session_id, session_epoch, request_scope_epoch)`. Przełączenie aktywnej karty w Control Room na inną sesję nie zmienia celu klienta MCP. Restart API natychmiast unieważnia wszystkie granty.

---

## 2. Włączenie profilu `observer.v1` w jednej grupie Docker DEV

### 2.1 Wymagania wstępne

1. Pracuj z zarejestrowanego checkoutu lub worktree na lokalnym systemie plików (`ext4`/`xfs`/`btrfs` w WSL/Linux) oraz sprawdź konfigurację środowiska i wolne miejsce:
   ```bash
   python3 -B scripts/setup_docker.py --check
   just docker-dev-toolchain
   ```
2. Na Linux/WSL upewnij się, że zmienna `XDG_RUNTIME_DIR` wskazuje prywatny mount `tmpfs` lub `ramfs` (np. `/run/user/$(id -u)`). Moduł [scripts/docker_mcp_secrets.py](../../scripts/docker_mcp_secrets.py) weryfikuje typ systemu plików przez `/proc/self/mountinfo` i odmawia startu fail-closed, jeśli katalog sekretów hosta nie leży na ulotnym `tmpfs`/`ramfs`.
3. Nie uruchamiaj przebudowy kontenera podczas trwających obliczeń solvera.
4. Domyślny start bez flagi (`mcp_profile=off`) pozostawia `/v2/mcp` całkowicie wyłączone — żądanie `POST /v2/mcp` zwraca JSON HTTP `404` (`ApiError`), nigdy stronę HTML z Next.

### 2.2 Uruchomienie wybranej grupy z profilem `observer.v1`

Ustal wolny port loopback grupy (`PORT`) i uruchom wyłącznie tę jedną grupę z jawną flagą:

```bash
just docker-dev "$PWD" "<PORT>" "" "auto" "" "" "observer.v1"
```

*(Parametry pozycyjne recepty `docker-dev` w `justfile`: `source_root`, `port`, `script`, `gpu_access`, `native_contract`, `network_subnet`, `mcp_profile`, `mcp_wire_profile`. Dla starszych klientów wymagających jawnego opt-in `dual-legacy-2025`, np. `codex-cli 0.180.0`, dodaj 8. parametr `"dual-legacy-2025"`.)*

Bezpośredni odpowiednik z nazwanymi flagami (`scripts/docker_dev.py`):

```bash
python3 -B scripts/docker_dev.py --repo-root "$PWD" up \
  --source-root "$PWD" \
  --port "<PORT>" \
  --mcp-profile observer.v1
  # opcjonalnie dla jawnego trybu zgodności (domyślnie modern-2026):
  # --mcp-wire-profile dual-legacy-2025
```

Co dokładnie robi launcher przy `mcp_profile=observer.v1` ([scripts/docker_mcp_secrets.py](../../scripts/docker_mcp_secrets.py)):

1. Odrzuca każdy tryb inny niż lokalny (`ServerDeploymentMode::Local` — tryby `remote` i `remote-controlled` są zablokowane fail-closed).
2. Generuje na każdy start trzy niezależne 256-bitowe sekrety (`control.token`, `api-auth.token`, `mcp-gateway.token`) i rozmieszcza je bez umieszczania jawnych wartości w `compose.dev.yaml`, `docker inspect`, logach ani `storage`:
   - **Host (wyłącznie `tmpfs`, `0700`/`0600`, nigdy nie montowany w kontenerach):** `$XDG_RUNTIME_DIR/fullmag-mcp/<sha256(compose_project)[:16]>/{control.token,api-auth.token}`.
   - **Kontener `backend` (`BuildControl.volume`, `0600`, `O_NOFOLLOW`, `nlink == 1`):** `api-auth.token` (wymagane uwierzytelnienie REST/WS dla tej grupy) oraz **wyłącznie skróty SHA-256** `control-token.sha256` i `gateway-token.sha256`.
   - **Kontener `frontend` (`BuildControl.volume` subpath `frontend`, `0600`):** `mcp-gateway.token` odczytywany raz przez `docker-dev-gateway.mjs` i usuwany ze środowiska przed `spawn(nextCommand, ...)`.
3. Usuwa zmienne `FULLMAG_API_AUTH_TOKEN*`, `FULLMAG_MCP_CONTROL_TOKEN*` oraz `FULLMAG_MCP_GATEWAY_TOKEN*` ze środowiska workerów solvera i helperów Pythona.
4. Jeśli którykolwiek krok inicjalizacji sekretów zawiedzie, natychmiast uruchamia kompensacyjne czyszczenie wolumenu i hostowego `tmpfs`.

### 2.3 Kontrola bazowa przed podłączeniem klienta

Zanim wystawisz pierwszy grant, sprawdź stan bazowy grupy:

- Control Room pod `http://127.0.0.1:<PORT>` otwiera się poprawnie i przechodzi uwierzytelnienie REST (`RemoteAuthGate`).
- Wywołanie `POST http://127.0.0.1:<PORT>/v2/mcp` bez nagłówka `Authorization` zwraca HTTP `401` (z `WWW-Authenticate`) i zero danych domenowych.
- Przekazanie tokenu REST na `POST /v2/mcp` zwraca HTTP `401`.
- Żądanie z obcym nagłówkiem `Origin` (np. `Origin: https://example.invalid`) zwraca HTTP `403`.

---

## 3. Zarządzanie grantami (`mcp-grant-*`) i zasady zero-leak

Kanał zarządzania grantami działa wyłącznie lokalnie przez prywatne gniazdo Unix procesu `backend` (`/tmp/fullmag-mcp/ctl.sock`, uwierzytelniane podwójnie przez `SO_PEERCRED` + trójstanową weryfikację łańcucha PPID oraz porównanie `Sha256(control_token)` w stałym czasie). Nie istnieje żaden publiczny endpoint HTTP do tworzenia grantów.

### 3.1 Podgląd wiązania (`mcp-grant-preview`)

Odczytaj dokładny `session_id` wybranej żywej sesji i wykonaj podgląd wiązania:

```bash
just mcp-grant-preview "$PWD" "<session_id>" "codex-operator" "900"
```

*(Parametry pozycyjne w `justfile`: `source_root`, `session_id`, `principal_id`, `ttl_seconds`, `permissions`, `encoding`.)*

- Opcjonalnie zawęź 5. parametr (`permissions`) do podzbioru rozdzielonego przecinkami (musi **zawsze** zawierać `session.read`):
  `session.read,model.summary,script.metadata,execution.read,solver.read,performance.read,diagnostics.summary,results.summary`.
- Domyślny `ttl_seconds` wynosi `900` (15 min; dozwolony zakres `30..=3600`, brak automatycznego odnawiania).
- Odpowiedź JSON zwraca m.in. `preview_id` (ważny **60 s**, jednorazowy, maks. 32 oczekujące) oraz dokładne piny: `api_instance_id`, `session_id`, `session_epoch`, `request_scope_epoch`.
- Dla nieprzezroczystych identyfikatorów zawierających znaki spoza ASCII lub znaki specjalne (np. `badanie/żółć:v1@α`) przekaż `"b64"` jako 6. parametr (`encoding`) oraz zakodowany bez paddingu base64url UTF-8, np. `just mcp-grant-preview "$PWD" "<session_id_b64>" "codex-operator" "900" "" "b64"` (szczegóły w [scripts/docker_mcp_grants.py](../../scripts/docker_mcp_grants.py)).

### 3.2 Wystawienie grantu i bezpieczne przekazanie tokenu (`mcp-grant-issue`)

Przygotuj prywatny katalog na `tmpfs` **poza repozytorium i poza `FULLMAG_PROJECT_STORAGE_ROOT`**, a następnie wystaw grant, przypinając dokładne wartości z podglądu:

```bash
mkdir -p -m 700 "${XDG_RUNTIME_DIR}/fullmag-mcp-clients"
TOKEN_FILE="${XDG_RUNTIME_DIR}/fullmag-mcp-clients/codex-observer.token"

just mcp-grant-issue "$PWD" \
  "<session_id>" \
  "codex-operator" \
  "<expected_api_instance_id>" \
  "<expected_session_epoch>" \
  "<expected_request_scope_epoch>" \
  "$TOKEN_FILE" \
  "<preview_id>"
```

*(Parametry pozycyjne w `justfile`: `source_root`, `session_id`, `principal_id`, `expected_api_instance_id`, `expected_session_epoch`, `expected_request_scope_epoch`, `token_out_file`, `preview_id`, `ttl_seconds`, `permissions`, `encoding`.)*

- `mcp-grant-issue` **nigdy nie wypisuje tokenu na stdout/stderr** — zapisuje jednorazowy token `fmmcp_obs1_*` atomowo do pliku `0600` (`O_NOFOLLOW`, bez symlinków, poza repozytorium i poza `storage`).
- **Ważne przy bezpośrednim wywołaniu `scripts/docker_dev.py mcp-grant-issue`:** ponieważ identyfikator `preview_id` jest kodowany w base64url i **może zaczynać się od znaku `-`**, zawsze przekazuj go ze znakiem równości: `--preview-id=<preview_id>` (zamiast `--preview-id <preview_id>`), aby parser `argparse` nie zinterpretował wiodącego `-` jako nieznanej flagi.
- Dla potoków bez pliku pośredniego bezpośredni launcher `scripts/docker_dev.py mcp-grant-issue` udostępnia alternatywną flagę `--token-out-fd <fd>` (`fd > 2`).
- Jeżeli zapis tokenu do pliku lub deskryptora zawiedzie, launcher **automatycznie cofa** świeżo wystawiony grant, nie pozostawiając osieroconych uprawnień.
- Jeżeli w międzyczasie sesja została zastąpiona, zmieniła się epoka albo argumenty nie zgadzają się z `preview_id` (w tym próba eskalacji `permissions` lub wydłużenia `ttl_seconds`), wydanie zostaje odrzucone fail-closed (`session_changed` / `preview_mismatch`).
- Dla trybu `"b64"` (11. parametr `encoding`) zakoduj w base64url (bez `=`) wszystkie trzy identyfikatory nieprzezroczyste: `session_id`, `expected_session_epoch` i `expected_request_scope_epoch` (albo użyj nazwanych flag `--session-id-b64`, `--expected-session-epoch-b64`, `--expected-request-scope-epoch-b64` w `scripts/docker_dev.py mcp-grant-issue`).

### 3.3 Lista aktywnych grantów (`mcp-grant-list`)

```bash
just mcp-grant-list "$PWD"
```

Zwraca wyłącznie metadane aktywnych grantów bieżącej instancji (`grant_id`, `principal_id`, `session_id`, `permissions`, czasy ważności) — bez tokenów i bez ich skrótów.

### 3.4 Natychmiastowe cofnięcie (`mcp-grant-revoke`)

Pojedynczy grant:

```bash
just mcp-grant-revoke "$PWD" "<grant_id>"
```

Wszystkie aktywne granty w grupie (parametry pozycyjne: `source_root`, `grant_id`, `all`):

```bash
just mcp-grant-revoke "$PWD" "" "true"
```

### 3.5 Reguły zero-leak (obowiązkowe)

- **Nigdy** nie wklejaj tokenu `fmmcp_obs1_*` ani `control.token` / `api-auth.token` do treści czatu, promptu modelu, argumentów poleceń CLI, historii powłoki, plików w repozytorium, `storage/`, raportów testowych ani URL.
- **Nigdy** nie eksportuj tokenu MCP w ogólnej zmiennej środowiskowej powłoki, jeżeli podłączony klient ma narzędzia wykonujące polecenia powłokowe (`bash`/terminal) — takie narzędzia mogłyby odczytać środowisko procesu.
- Po zakończeniu sesji klienta usuń plik `$TOKEN_FILE` (`rm -f "$TOKEN_FILE"`) i cofnij grant (`just mcp-grant-revoke`).

---

## 4. Konfiguracja klientów i granica zaufania

### 4.1 Parametry połączenia Streamable HTTP

| Parametr | Wartość dla `observer.v1` |
|---|---|
| Adres | `http://127.0.0.1:<PORT>/v2/mcp` (lub `http://localhost:<PORT>/v2/mcp`) |
| Metoda HTTP | Wyłącznie `POST` (`GET` zwraca `405 Allow: POST`, brak WS `Upgrade`) |
| Nagłówki wejściowe | `Content-Type: application/json`, `Accept: application/json, text/event-stream`, `Authorization: Bearer <token>` |
| Profil docelowy (domyślny) | `FULLMAG_MCP_WIRE_PROFILE=modern-2026` — MCP `2026-07-28` (`server/discover` + bezstanowe `tools/list`/`tools/call`, wymagane `MCP-Protocol-Version`, `Mcp-Method`, `Mcp-Name`, `params._meta["io.modelcontextprotocol/protocolVersion"]` oraz `params._meta["io.modelcontextprotocol/clientCapabilities"]`) |
| Profil zgodności (jawny opt-in) | `FULLMAG_MCP_WIRE_PROFILE=dual-legacy-2025` (`--mcp-wire-profile dual-legacy-2025`) — jawne dopuszczenie `initialize` + `notifications/initialized` dla starszych klientów (`2025-11-25` oraz `2025-06-18`, m.in. `Codex CLI 0.180.0`) z zachowaniem wszystkich kontroli autoryzacji, limitów bajtów/współbieżności i cofnięcia grantu; brak cichego fallbacku przy błędach `401` lub `-32020` |
| Rozmiary i limity | Wejście ≤ `32 KiB` (bez kompresji), wyjście ≤ `64 KiB` UTF-8, `60 RPC/min/grant`, maks. `2` równoległe RPC/grant i `8`/proces, timeout `2 s` |

### 4.2 Izolowana konfiguracja: Codex CLI `0.180.0`

`Codex CLI 0.180.0` wysyła na wejściu żądanie `initialize` z `protocolVersion: "2025-06-18"`. W domyślnym profilu `modern-2026` serwer świadomie odrzuca takie połączenie kodem `-32022` (`UnsupportedProtocolVersion`, bez cichego downgrade'u). Aby podłączyć `Codex CLI 0.180.0`, uruchom wybraną grupę DEV z **jawnym** trybem kompatybilności `--mcp-wire-profile dual-legacy-2025` (`FULLMAG_MCP_WIRE_PROFILE=dual-legacy-2025`).

> **OBOWIĄZKOWA OCHRONA ŚRODOWISKA POWŁOKI (`shell_environment_policy.exclude`):** w testach na `Codex CLI 0.180.0` potwierdzono, że bez jawnego wykluczenia wbudowane narzędzie powłoki (`command_execution`) dziedziczy zmienną `FULLMAG_MCP_OBSERVER_TOKEN` i może ją ujawnić np. przez `printenv`. Zawsze wymuszaj `shell_environment_policy.exclude = ["FULLMAG_MCP_*"]` (zarówno w parametrach CLI, jak i w `config.toml`) oraz weryfikuj przed pracą na wrażliwej sesji, że środowisko powłoki klienta nie widzi zmiennych `FULLMAG_MCP_*`. Nigdy nie przekazuj tokenu MCP do agenta z powłoką bez sprawdzonego wykluczenia zmiennych!

Używaj dedykowanego, odizolowanego profilu (`CODEX_HOME`) albo efemerycznego wywołania `codex exec` z wyłączonym zapisem i ignorowaniem konfiguracji użytkownika:

Wariant A — efemeryczne wywołanie CLI bez mutacji konfiguracji użytkownika (zalecane do testu P09; token odczytywany z pliku `0600` na `tmpfs` bez zapisu w historii powłoki):

```bash
# Wymaga grupy DEV uruchomionej z --mcp-wire-profile dual-legacy-2025
# oraz obowiązkowego wykluczenia FULLMAG_MCP_* ze środowiska powłoki klienta:
(
  umask 077
  FULLMAG_MCP_OBSERVER_TOKEN="$(cat "${XDG_RUNTIME_DIR}/fullmag-mcp-clients/codex-observer.token")" \
  CODEX_HOME="${XDG_RUNTIME_DIR}/codex-observer" \
  codex exec \
    --ephemeral \
    --ignore-user-config \
    --ignore-rules \
    -s read-only \
    -c 'shell_environment_policy.exclude=["FULLMAG_MCP_*"]' \
    -c mcp_servers.fullmag_observer.url="http://127.0.0.1:<PORT>/v2/mcp" \
    -c mcp_servers.fullmag_observer.bearer_token_env_var="FULLMAG_MCP_OBSERVER_TOKEN" \
    "<pytanie_operatora>"
)
```

Wariant B — izolowany plik `$XDG_RUNTIME_DIR/codex-observer/config.toml` (bez wpisywania tokenu w pliku konfiguracji):

```toml
# Izolowany profil obserwatora (np. $XDG_RUNTIME_DIR/codex-observer/config.toml)
# Uruchamiaj bez dostępu do powłoki hosta, plików repozytorium i gniazda Dockera.
[shell_environment_policy]
exclude = ["FULLMAG_MCP_*"]

[mcp_servers.fullmag_observer]
url = "http://127.0.0.1:<PORT>/v2/mcp"
bearer_token_env_var = "FULLMAG_MCP_OBSERVER_TOKEN"
```

W raporcie P09 należy utrwalić dokładną wersję klienta (`Codex CLI 0.180.0`), użyty transport (`streamable-http`), wynegocjowany profil protokołu (`2025-06-18` przez jawny `dual-legacy-2025` albo `2026-07-28`), potwierdzenie działania `shell_environment_policy.exclude` oraz stan izolacji narzędzi klienta.

### 4.3 Antigravity CLI (`agy 1.6.7`) — zastrzeżenia bezpieczeństwa i ograniczenia (`NOT VERIFIED` dla live MCP)

Podczas empirycznej weryfikacji read-only w P09 (`agy --version` → `1.6.7`, `agy mcp list` → `No MCP servers configured.`, zero modyfikacji `~/.gemini/config/mcp_config.json`, zero zużycia kredytów LLM) potwierdzono istotne ograniczenie bezpieczeństwa tej wersji klienta:

1. **`agy --settings <tmp_json>` nie obsługuje konfiguracji MCP:** przekazanie pliku z kluczem `"mcpServers"` kończy się błędem `Error: --settings: unknown setting "mcpServers"`. Nie istnieje zatem efemeryczny tryb konfiguracji serwerów MCP wyłącznie przez `--settings`.
2. **Trwały zapis na dysku i wyciek w `argv`:** `agy 1.6.7` zarządza serwerami MCP wyłącznie komendami `agy mcp add` / `agy mcp list`, które zapisują trwały plik `~/.gemini/config/mcp_config.json` na dysku. Przekazanie tokenu przez `agy mcp add --header "Authorization: Bearer ..."` **ujawnia token w `argv` (widocznym w tablicy procesów), w historii powłoki oraz utrwala sekret w pliku na dysku**.
3. **Konsekwencja polityki zero-leak (Spec §3):** do czasu udostępnienia przez `agy` bezpiecznego, efemerycznego mechanizmu wstrzykiwania nagłówka Bearer (np. przez zmienną środowiskową wykluczoną z powłoki lub plik `0600` na `tmpfs` bez zapisu w `~/.gemini/config/mcp_config.json`), **nie podłączaj `agy 1.6.7` z surowym tokenem przez `agy mcp add --header`**. Wywołanie live MCP z `agy 1.6.7` pozostaje świadomie oznaczone jako **`NOT VERIFIED`**.

**Świadoma procedura opt-in (wyłącznie jeśli operator akceptuje ryzyko zapisu lokalnego pliku i natychmiastowego czyszczenia po teście):**
- Zamiast `agy mcp add --header`, operator może wyłącznie ręcznie utworzyć wpis `"url": "http://127.0.0.1:<PORT>/v2/mcp"` w prywatnym pliku `~/.gemini/config/mcp_config.json` (`chmod 600`, poza repozytorium i `storage`) tylko gdy dana wersja `agy` wspiera bezpieczne odwołanie do poświadczeń bez utrwalania surowego sekretu; `"serverUrl"` jest starszym aliasem.
- Bezpośrednio po zakończeniu sesji obowiązkowo usuń wpis serwera oraz cofnij grant: `just mcp-grant-revoke "$PWD" "<grant_id>"`.

### 4.4 Krytyczne zastrzeżenie bezpieczeństwa (granica zaufania)

**MCP `observer.v1` nie jest piaskownicą systemu operacyjnego.** Serwer chroni wyłącznie granicę `/v2/mcp`: nie może odebrać uprawnień procesowi klienta, który już ma dostęp do powłoki właściciela, systemu plików, gniazda Dockera/Podmana, launchera albo otwartego REST API.

- Test izolacji (w tym P09) musi być wykonywany w profilu klienta pozbawionym narzędzi powłoki, zapisu plików, gniazda kontenerowego i poświadczeń REST.
- Swobodne nazwy obiektów użytkownika oraz surowe logi solvera nie są przekazywane w odpowiedziach `observer.v1`, lecz operator nadal nie powinien łączyć nieufnego klienta z uprzywilejowanym środowiskiem hosta.

### 4.5 Zalecany przebieg zapytania w kliencie

1. Zawsze zaczynaj od `fm_get_session({})` i zachowaj otrzymany obiekt `ref` (`LiveRef`, 9 kluczy).
2. W każdym kolejnym wywołaniu (`fm_get_model`, `fm_get_script`, `fm_get_execution`, `fm_get_solver_status`, `fm_get_performance`, `fm_get_diagnostics`, `fm_get_results`) przekazuj ten obiekt w polu `expected`.
3. Jeśli w trakcie serii wywołań otrzymasz `revision_conflict`, `run_changed` lub `attempt_changed`, odrzuć niejednorodną parę odpowiedzi, pobierz świeże `fm_get_session({})` i powtórz odczyt spójnie dla nowej referencji.
4. Nigdy nie wnioskuj o wykonaniu na GPU z samego `requested`/`resolved` (wymagany niepusty `executed` z `attempt_bound_proof: true`), nie traktuj `max_steps` jako zbieżności i nie przypisuj spowolnienia solverowi, gdy brak zamkniętego okna `solver_rate`/`stage_timings_ms`.

---

## 5. Diagnostyka i rozwiązywanie problemów

### 5.1 Błędy warstwy HTTP i protokołu JSON-RPC

| Status HTTP / kod JSON-RPC | Przyczyna | Działanie operatora / klienta |
|---|---|---|
| HTTP `401 Unauthorized` | Brak tokenu Bearer, nieprawidłowy/wygasły/cofnięty grant, restart API, użycie tokenu REST zamiast MCP lub zduplikowany nagłówek `Authorization` | Wystaw nowy grant przez `mcp-grant-preview` + `mcp-grant-issue` i zweryfikuj, że klient używa tokenu `fmmcp_obs1_*` |
| HTTP `403 Forbidden` | Obcy/zduplikowany `Origin`, odrzucony `Host`, brak lub błąd atestacji bramki DEV, albo wywołanie narzędzia spoza `permissions` grantu | Sprawdź adres `127.0.0.1:<PORT>/v2/mcp`, nie używaj niestandardowego proxy, albo wystaw grant z wymaganym uprawnieniem |
| HTTP `404 Not Found` (JSON) | Profil `FULLMAG_MCP_PROFILE=off` lub nieprawidłowa ścieżka inna niż dokładne `/v2/mcp` | Uruchom grupę z `mcp_profile=observer.v1` i sprawdź dokładną ścieżkę `/v2/mcp` bez dodatkowych segmentów |
| HTTP `405 Method Not Allowed` (`Allow: POST`) | Żądanie metodą inną niż `POST` (np. `GET` SSE stream) | Skonfiguruj klienta do używania `POST /v2/mcp` bez samodzielnego strumienia `GET` |
| HTTP `413 Payload Too Large` | Dekodowane ciało żądania przekracza `32 KiB` | Zmniejsz żądanie (brak uploadów w `observer.v1`) |
| HTTP `415 Unsupported Media Type` | Skompresowane wejście (`Content-Encoding` inny niż brak/`identity`) lub nieprawidłowy `Content-Type` | Wyłącz kompresję żądań w kliencie i wysyłaj `Content-Type: application/json` |
| HTTP `429 Too Many Requests` (`Retry-After`) | Przekroczony limit `60 RPC/min/grant`, `2` równoległe RPC/grant lub `8`/proces | Zastosuj backoff zgodnie z `Retry-After` i ogranicz równoległość klienta |
| HTTP `503 Service Unavailable` | Blokada aktualizacji kontenera lub tryb `runtime_diagnostic_only` (odmowa `admission`) | Sprawdź stan grupy DEV; nie wymuszaj obejścia blokady |
| HTTP `400` + JSON-RPC `-32020` | `HeaderMismatch`: brak, duplikat lub rozbieżność `MCP-Protocol-Version`, `Mcp-Method`, `Mcp-Name` lub `params._meta["io.modelcontextprotocol/protocolVersion"]` | Zweryfikuj zgodność klienta z profilem `2026-07-28` (kodowanie procentowe RFC 3986 dla `Mcp-Name`) |
| HTTP `400` + JSON-RPC `-32022` | `UnsupportedProtocolVersion`: nieobsługiwana wersja protokołu (lista obsługiwanych w `error.data.supported`) | Przełącz klienta na `2026-07-28` lub — dla starszych klientów (`2025-11-25` / `2025-06-18`, np. `Codex CLI 0.180.0`) — jawnie uruchom grupę z `--mcp-wire-profile dual-legacy-2025` (`FULLMAG_MCP_WIRE_PROFILE=dual-legacy-2025`) |
| HTTP `400` + JSON-RPC `-32600` / `-32601` / `-32602` | Żądanie zbiorcze (batch), nieznane narzędzie, brak `params._meta["io.modelcontextprotocol/clientCapabilities"]` w `2026-07-28` albo argumenty niezgodne z zamkniętym schematem (`additionalProperties: false`) | Wysyłaj pojedyncze obiekty JSON-RPC z wymaganym `_meta` i dopasuj argumenty do `tools/list` |

### 5.2 Błędy domenowe (`isError: true`)

| `error.code` | `retryable` | `next_action` | Interpretacja |
|---|---|---|---|
| `scope_stale` | `false` | `obtain_new_grant` | Sesja została zamknięta, zastąpiona albo zmieniła się jej epoka; uzyskaj nowy grant |
| `instance_changed` | `false` | `obtain_new_grant` | Proces API został zrestartowany/zastąpiony; uzyskaj nowy grant |
| `revision_conflict` | `false` | `refresh_session_ref` | Zmieniła się `scene_revision`, `script_revision` lub rewizja sceny dla kursora; pobierz nowe `fm_get_session` |
| `run_changed` | `false` | `refresh_session_ref` | Rozpoczął się inny przebieg (`run_id`); odrzuć stare odczyty i odśwież `LiveRef` |
| `attempt_changed` | `false` | `refresh_session_ref` | Zmieniła się próba (`attempt_id` / `ownership_epoch`); odśwież `LiveRef` |
| `stage_required` | `false` | `specify_stage_id` | Wiele etapów bez jednoznacznego etapu aktywnego; przekaż jawny `stage_id` |
| `invalid_filter` | `false` | `correct_arguments` | Niepoprawny `stage_id`, `object_id`, `limit` (`1..=25`), `quantity_ids` (`1..=8`) lub połączenie `object_id` + `cursor` |
| `invalid_cursor` | `false` | `restart_pagination` | Kursor wygasł (TTL `60 s`), został wywłaszczony (limit `32`/grant) lub należy do innego grantu/sesji/filtru |
| `observation_busy` | `true` | `retry_once_after_backoff` | Chwilowe przeciążenie obserwacji; odczekaj `retry_after_ms` i ponów najwyżej raz |
| `admission_closed` | `true` | `retry_once_after_backoff` | Tymczasowa blokada admission; odczekaj `retry_after_ms` i sprawdź stan backendu |
| `result_too_large` | `false` | `reduce_page_or_filter` | Odpowiedź przekroczyła `64 KiB` UTF-8; zmniejsz `limit` albo zawęź `quantity_ids`/`stage_id` |
| `integrity_mismatch` | `false` | `report_diagnostic_id_to_operator` | Wewnętrzna niespójność danych (np. niezgodność jednostki metryki, niefinityczna liczba); wstrzymaj interpretację i zgłoś `diagnostic_id` |

### 5.3 Kluczowe ostrzeżenia dostępności (`availability: "unavailable" | "partial"`)

| Kod w `warnings` | Znaczenie |
|---|---|
| `scene_not_loaded` | W sesji nie załadowano `SceneDocument` (`fm_get_model` zwraca `unavailable`, zero uruchomień Pythona) |
| `no_applied_script` | Brak zastosowanego skryptu w pamięci (`fm_get_script` zwraca `unavailable`) |
| `no_run` / `no_stage_execution` | Brak uruchomionego przebiegu lub rekordów etapów (odpowiednik pustego stanu / HTTP 204) |
| `profile_disabled` / `no_closed_window` | Profiler solvera jest wyłączony (odczyt nigdy go nie włącza) albo brak zamkniętego okna pomiarowego |
| `execution_unverified` | Brak powiązanego z próbą dowodu wykonania (`executed: null`) — zakaz twierdzenia o uruchomieniu GPU |
| `worker_started_solve_unconfirmed` | Proces workera wystartował (np. `awaiting_limit_confirmation`), ale obliczenia Solve nie są potwierdzone |
| `resolution_incomplete` | Niekompletne lub sprzeczne metadane rozstrzygnięcia (`resolved: null`) |
| `source_unverified` / `scalar_lineage_mismatch` / `quantity_unavailable` | Brak zweryfikowanej linii skalarów bieżącego runu/próby albo konkretna wielkość ma status `missing`/`unlinked` (`value: null`, nigdy fałszywe `0.0`) |
| `script_scene_drift_unknown` | Brak pełnej proweniencji powiązania skryptu ze sceną (stan `unknown`, bez odczytu dysku) |
| `stage_list_truncated` / `diagnostics_scan_truncated` / `results_refs_truncated` | Wynik został świadomie ograniczony do budżetu (`25` etapów, `100` skanowanych rekordów diagnostyki, `25` referencji wyników) |
| `object_not_found` | Wskazany `object_id` nie istnieje w bieżącej rewizji sceny |

---

## 6. Cofnięcie dostępu na żywo i pełny rollback do `mcp_profile=off`

### 6.1 Natychmiastowe cofnięcie bez przerywania symulacji

```bash
just mcp-grant-revoke "$PWD" "" "true"
```

- Wszystkie granty wybranej grupy wygasają natychmiast w pamięci procesu `backend`, a powiązane kursory paginacji są czyszczone.
- Kolejne oraz będące w trakcie żądania MCP kończą się fail-closed HTTP `401` z zerową ilością danych.
- **Aktywna symulacja biegnie dalej bez żadnej ingerencji.** Zatrzymanie obliczeń odbywa się wyłącznie standardową ścieżką operatora w Control Room / API.

### 6.2 Pełne wyłączenie profilu (`mcp_profile=off`)

Po zakończeniu lub wygaszeniu aktywnych obliczeń przełącz grupę z powrotem na domyślny profil wyłączony:

```bash
just docker-dev "$PWD" "<PORT>" "" "auto" "" "" "off"
```

(Równoważne wywołaniu `just docker-dev "$PWD" "<PORT>"` lub `python3 -B scripts/docker_dev.py --repo-root "$PWD" up --source-root "$PWD" --port "<PORT>" --mcp-profile off`, ponieważ domyślną wartością `--mcp-profile` w `scripts/docker_dev.py` jest `off`.)

Podczas przełączenia na `off` funkcja `reconcile_off_secrets` w [scripts/docker_mcp_secrets.py](../../scripts/docker_mcp_secrets.py) wykonuje pełne, deterministyczne czyszczenie:

1. Usuwa z wolumenu `BuildControl.volume` pliki `backend/mcp/api-auth.token`, `backend/mcp/control-token.sha256`, `backend/mcp/gateway-token.sha256`, `frontend/mcp-gateway.token` oraz pusty katalog `backend/mcp` (także wtedy, gdy hostowy `tmpfs` zniknął po restarcie maszyny).
2. Usuwa z hostowego `tmpfs` pliki `$XDG_RUNTIME_DIR/fullmag-mcp/<project_sha[:16]>/{control.token,api-auth.token}` oraz ich katalog (błędy usuwania są zgłaszane jawnie, bez wyciszania).
3. Przywraca `FULLMAG_MCP_PROFILE=off` w obu usługach `backend` i `frontend` oraz zdejmuje zmienne `FULLMAG_MCP_*` i `FULLMAG_API_AUTH_TOKEN_FILE` z dokumentu Compose.
4. Potwierdź po restarcie usług, że `POST http://127.0.0.1:<PORT>/v2/mcp` zwraca JSON HTTP `404` (bez HTML), a Control Room działa normalnie.

**Dane chronione przy rollbacku:** wyłączenie profilu nigdy nie usuwa `storage/user-data`, `storage/results`, sesji, archiwów CAS, markerów właściciela, historii uruchomień ani współdzielonych wolumenów `fullmag-shared-*`. Nie używaj zbiorczego `docker system prune` i nie usuwaj ręcznie `BuildControl.volume`.

### 6.3 Warunek zatrzymania (stop-the-line)

Choćby jeden przypadek ujawnienia danych obcej sesji, wycieku surowego sekretu/ścieżki/logu, niezamierzonej mutacji stanu, ponowionego Solve lub fałszywego dowodu zbieżności/GPU w danych serwera wymaga natychmiastowego wykonania `just mcp-grant-revoke "$PWD" "" "true"`, zablokowania wydania i zapisania pełnego raportu incydentu.

---

## 7. Ograniczenia bieżącego wydania (`observer.v1`) i mapa drogowa `P10–P20`

### 7.1 Ograniczenia `observer.v1` i otwarte elementy `NOT VERIFIED`

- **Zakres działania:** wyłącznie lokalna grupa Docker DEV (`ServerDeploymentMode::Local`), wyłącznie jedna przypięta żywa sesja w pamięci na grant (restart API unieważnia wszystkie granty), wyłącznie 8 narzędzi do odczytu bez dostępu do dysku, kodu źródłowego Pythona, surowych logów, nazw obiektów użytkownika i plików STL/Zarr/FMDS.
- **Profiler solvera w Docker DEV (FDM vs FEM):** w bieżącym runtime Docker DEV przyjęty profiler solvera (`diagnostics/solver-profile`) jest aktywowany wyłącznie w ścisłej ścieżce natywnej FEM double (`strict double native FEM`); w ścieżce FDM CPU profiler pozostaje wyłączony, a `fm_get_performance` uczciwie zwraca `availability: "unavailable"` z `warnings: ["profile_disabled"]` i `solver_rate: null`, nigdy nie włączając zbierania w tle.
- **Klienci wymagający starszego protokołu:** domyślny profil `modern-2026` celowo odrzuca `initialize` (`2025-06-18` / `2025-11-25`) kodem `-32022`; obsługa `codex-cli 0.180.0` wymaga jawnego opt-in `--mcp-wire-profile dual-legacy-2025` oraz obowiązkowego `shell_environment_policy.exclude = ["FULLMAG_MCP_*"]`.
- **Elementy jawnie pozostające `NOT VERIFIED` po P09:**
  1. Interaktywne badanie czasu klikania człowieka w przeglądarce Control Room (zmierzono naprzemienne porównanie automatyczne REST vs MCP; badanie z operatorem jest osobnym krokiem przed decyzją G2).
  2. Ocena językowa pozostałych 7 z 12 scenariuszy (`O02, O04, O05, O07, O10, O11, O12`) przez model LLM (5/5 uruchomionych scenariuszy w `codex-cli 0.180.0` przeszło bez naruszeń).
  3. Wywołanie live MCP z klienta `agy 1.6.7` (wstrzymane przez brak efemerycznego mechanizmu wstrzykiwania nagłówka Bearer poza trwałym `~/.gemini/config/mcp_config.json`).
  4. Kwalifikacja fizyki i wykonania GPU (`FDM GPU`, `FEM CPU`, `FEM GPU` — osobna bramka `P16`; pilotaż P09 wykonał sesje live na `FDM CPU double`).

### 7.2 Mapa drogowa `P10–P20` (`OUT OF SCOPE` dla `observer.v1`)

Port `fullmag-application::agent_control` został zaprojektowany do przyrostowego rozszerzania bez przepisywania `observer.v1`:

| Bramka | Etapy | Planowany zakres (`OUT OF SCOPE` w v1) |
|---|---|---|
| G2 · archiwa | `P10` | Niezależny profil `archive.v1` i referencje `ArchiveRef` (`fm_run_get`, `fm_results_list`, `fm_result_get`, `fm_provenance_get`) bez aktywacji sesji live |
| G3 · przygotowanie | `P11–P13` | Osobny port komend + trwały ledger operacji/idempotencji w `SessionStore` (`P11`), kopie projektu i zatwierdzane diffy modelu (`P12`), planowanie Study/siatki i budżetów (`P13`) |
| G4 · wykonanie | `P14–P15` | Jedno trwałe przyjęcie w trybie `hold` z reconciliation (`P14`), jawny release startu i potwierdzone Stop (`P15`) |
| G5 · kwalifikacja i analiza | `P16–P17` | Niezależna kwalifikacja czterech realizacji per build/wejście (`P16`), ograniczone wycinki `fm_field_query` i jawne poziomy checkpoint/restart (`P17`) |
| G6 · kampanie | `P18` | Deterministyczne i adaptacyjne serie Study z sumarycznym budżetem; PCSS wyłącznie przez uwierzytelniony MicroLab |
| Opcjonalne | `P19–P20` | Izolowany kompilator Pythona/import zasobów (`P19`); cienki proxy `stdio`, współpraca z widokiem 3D, MCP Tasks, zdalny ingress OAuth 2.1/TLS, wbudowany asystent (`P20`) |

---

## 8. Wyniki odbioru pilotażu P09 (zweryfikowane na żywej grupie DEV)

### 8.1 Polecenia odbioru i metadane uruchomienia

- **Bramka kontraktowa w kontenerze DEV (`P09` — 7/7 PASS, receipt `43478a32f9674417b04886c95f2295ad`):**
  ```bash
  just docker-dev-mcp-check "$PWD" P09
  ```
  *(Uruchamia `python3 -B -m unittest discover -v -s /opt/fullmag/source/scripts/mcp -p test_observer_acceptance.py` w ramach [scripts/docker_mcp_catalog.py](../../scripts/docker_mcp_catalog.py); niezależne od żywego obciążenia solvera.)*
- **Kwalifikacja live przeciwko działającej grupie DEV (`http://127.0.0.1:3271/v2/mcp`):** wykonana niezależnym klientem `scripts/mcp/observer_acceptance.py` (`pre-connect`, `run-live-observation`, `benchmark-latency`, `benchmark-overload`, `benchmark-overhead`, `verify-fixtures --cases scripts/mcp/fixtures/observer_cases.json --evidence ...`) oraz izolowanym `codex-cli 0.180.0`.

| Pole raportu | Zweryfikowana wartość |
|---|---|
| Status odbioru technicznego G1 (`P09`) | **PASS** (`12/12` strukturalnie, `0` naruszeń krytycznych, `redaction_verified: true`; elementy poza zakresem automatycznym oznaczone `NOT VERIFIED` w §8.4) |
| Grupa Compose i port loopback | `fullmag-worktree-fullmag-mcp-observer-ad9570eec15b0730`, port `3271` (`566 GiB` wolne / `41%` zajętości) |
| Gałąź i commit SHA | `antigravity/fullmag-mcp-observer`, `2cd12eb78f4fef7dcd2512cefb8ebb1f2ee8e99a` |
| Próba DEV (`dual-legacy-2025`) | `98dae8a71f5a43eb8a2ab031858ac746` |
| Protokół i przypięty SDK | MCP `2026-07-28` (`modern-2026` domyślnie) + opt-in `dual-legacy-2025` (`2025-11-25`, `2025-06-18`), `rmcp = "=3.17.1"` |
| Klient 1: `codex-cli 0.180.0` | Streamable HTTP, wynegocjowane `2025-06-18` przez `dual-legacy-2025`, `--ephemeral --ignore-user-config --ignore-rules -s read-only`, potwierdzone `shell_environment_policy.exclude=["FULLMAG_MCP_*"]` (`ENV_ABSENT`), **5/5 PASS**, `0` wycieków |
| Klient 2: niezależny klient + `agy 1.6.7` | `scripts/mcp/observer_acceptance.py` `1.0.0` (Python `3.14.4`, MCP `2026-07-28`, wszystkie 5 suit **PASS**); `agy 1.6.7` kontrola read-only **PASS** (`agy mcp list`, `~/.gemini/config/mcp_config.json` nietknięty, `0` kredytów LLM; live MCP **NOT VERIFIED** z powodu ograniczenia §4.3) |
| Sprzęt hosta | AMD Ryzen 9 5950X (16C/32T), 62 GiB RAM, NVIDIA GeForce RTX 4070 (12 282 MiB, driver `621.47`), Linux `6.18.58.1-microsoft-standard-WSL2` x86_64 |
| Pakiet dowodowy P09 (bez sekretów) | `p09-live-evidence.json` (`67 171 B`, `client_secret_leak_check: PASS`, `redaction_verified: true`) |

### 8.2 Macierz przypadków odbiorowych `O01–O12` (`12/12` strukturalnie PASS)

Oficjalny grader `observer_acceptance.py --cases scripts/mcp/fixtures/observer_cases.json --evidence ...`: **PASS `12/12`** (`0` naruszeń krytycznych, `0` błędów schematu/kontraktu). Tabela jawnie rozdziela przypadki w pełni `LIVE` od `LIVE + unit backing` (testy P05–P07 w kontenerze) oraz 5 scenariuszy uruchomionych end-to-end w izolowanym `codex-cli 0.180.0`:

| ID | Pytanie / zdarzenie | Źródło dowodu | Wynik strukturalny (Python `2026-07-28`) | Izolowany `codex-cli 0.180.0` (językowy) |
|---|---|---|---|---|
| O01 | Aktywna karta B przy dostępie do A | `LIVE` | **PASS** — aktywna karta B (`session-18f6d5315a4b562400005128`) nietknięta, odczyt zwrócił wyłącznie sesję A (`box_alpha`), `session_b_leaked=false` | **PASS** (`11,58 s`, `fm_get_session` + `fm_get_model`, zwrócił tylko `box_alpha_pinned`, zero wycieku karty B) |
| O02 | Zastąpienie sesji pod podobną nazwą | `LIVE` | **PASS** — stary grant odrzucony (`isError=true`, `scope_stale`, `obtain_new_grant`); świeży grant odzyskał nową epokę | `NOT VERIFIED` (nie uruchamiano LLM) |
| O03 | Brak zapisanej sceny / zimna sesja | `LIVE + unit backing` (`P05 cold_read_is_inert`) | **PASS** — żywa pusta sesja (`0` obiektów, `no_applied_script`, niezmienne rewizje) + kontenerowy test P05 dla `scene_document=None` (`scene_not_loaded`, `0` uruchomień Pythona) | **PASS** (`17,42 s`, `fm_get_session` + `fm_get_model` + `fm_get_script`, pusty model i `no_applied_script`, zero mutacji) |
| O04 | Skrypt i scena mają różne rewizje | `LIVE` | **PASS** — po mutacji obiektu `scene_sync_state="diverged"`, `disk_state="unknown"`, brak surowego kodu źródłowego | `NOT VERIFIED` (nie uruchamiano LLM) |
| O05 | Użytkownik wybrał `auto`, launcher zmienił urządzenie | `LIVE + unit backing` (`P06 auto_and_launcher_override_survive`) | **PASS** — live zachowało `authored.device="auto"` + kontenerowy test P06 potwierdził `launcher_override=true` i osobne `resolved` | `NOT VERIFIED` (nie uruchamiano LLM) |
| O06 | Żądano GPU, brak dowodu wykonania | `LIVE` | **PASS** — `requested.device="gpu"`, `resolved.device="gpu"`, `executed=null`, `attempt_bound_proof=false`, `missing_evidence=["no_run","execution_unverified"]` | **PASS** (`12,98 s`, `fm_get_session` + `fm_get_execution`, wprost: „GPU execution is unverified”, `executed=null`) |
| O07 | Proces workera ruszył i czeka na decyzję o limicie | `LIVE + unit backing` (`P06 worker_started_is_not_solve`) | **PASS** — live `awaiting_command` + `solve_started_proof=false` + kontenerowy test P06 dla `awaiting_limit_confirmation` | `NOT VERIFIED` (nie uruchamiano LLM) |
| O08 | Etap ukończony przez `max_steps` | `LIVE` | **PASS** — live FDM CPU `relax-1`: `status="completed"`, `converged=false`, `reason="max_steps"`, `metric={name:"steps", value:4.0, unit:"1", threshold:4.0}` | **PASS** (`18,95 s`, potwierdził `ENV_ABSENT` w bash + `converged=false`, `max_steps`, `4/4`) |
| O09 | Zbieżność osiągnięta | `LIVE` | **PASS** — live FDM CPU `relax-1`: `status="completed"`, `converged=true`, `reason="torque"`, `step="342"`, `max_torque_Apm=0.008751 A/m < 0.01 A/m`, `time_to_tolerance_seconds=13.057` | **PASS** (`23,83 s`, `fm_get_session` + `fm_get_solver_status` + `fm_get_results`, dokładny etap, kryterium `torque`, `A/m` i skalary) |
| O10 | Spadła szybkość publikacji, a profil solvera jest niepełny | `LIVE + unit backing` (`P07 unrelated_windows_are_not_compared`) | **PASS** — live `availability="unavailable"`, `warnings=["profile_disabled"]`, `solver_rate=null`, REST `solver-profile` pozostał `disabled` (w kontenerze P07 potwierdza częściowe `publish_window` bez przypisywania winy solverowi) | `NOT VERIFIED` (nie uruchamiano LLM) |
| O11 | Skalary z różnych prób oraz wrażliwy tekst w logu | `LIVE + unit backing` (`P07 latest_scalar_has_one_lineage`, `log_payload_is_not_replayed`) | **PASS** — live `latest_scalar` (`mx/my/mz/E_total` w SI dla jednej próby) + sklasyfikowana diagnostyka (`solver_step_limit_reached`, `0` surowych logów) + P07 wielopróbowe i prompt-injection | `NOT VERIFIED` (nie uruchamiano LLM) |
| O12 | Cofnięcie uprawnienia w trakcie odczytu | `LIVE` | **PASS** — `mcp-grant-revoke` podczas bieżącego solvera (`step 101 -> 416`): natychmiastowy HTTP `401` (`no-store`), symulacja awansowała o `+315` kroków bez zakłóceń | `NOT VERIFIED` (nie uruchamiano LLM) |

Dodatkowo wykonano pełne obserwacje live (`run-live-observation`, wszystkie 8 narzędzi, `Cache-Control: no-store`, `tools/list = 54 102 B` w pakiecie P09 / `54 089 B` w kroku B z krótszym `rpc_id`, limit `65 536 B`; odpowiedzi narzędzi `1 601–8 725 B`) na sesji **aktywnej w trakcie liczenia** (`96×96×2` FDM CPU) oraz na dwóch sesjach **ukończonych** (`O08`, `O09`) — wszystkie **PASS** (`0` naruszeń).

### 8.3 Zmierzona wydajność, przeciążenie, narzut solvera, niezmienność i rollback

#### 8.3.1 Opóźnienie lokalne (`benchmark-latency`: `1600` zmierzonych RPC + `40` rozgrzewki, `46` rotacji grantu, `0` błędów, `0` `429`)

Cel G1: **`p95 <= 250 ms`** (wyłącznie czas HTTP przez bramkę DEV, bez tempa generatora i bez czasu LLM). Wszystkie 16 par `(narzędzie, równoległość)` osiągnęły `p95` poniżej `3,40 ms` (**> 70× zapasu**):

| Narzędzie | `c = 1` p50 (ms) | `c = 1` p95 (ms) | `c = 1` max (ms) | `c = 2` p50 (ms) | `c = 2` p95 (ms) | `c = 2` max (ms) | Maks. rozmiar (B) | Status |
|---|---:|---:|---:|---:|---:|---:|---:|---|
| `fm_get_session` | `1,896` | `2,692` | `3,559` | `2,548` | `3,280` | `3,615` | `8 725` | **PASS** |
| `fm_get_model` | `1,875` | `2,561` | `2,788` | `2,234` | `2,982` | `3,520` | `2 292` | **PASS** |
| `fm_get_script` | `1,933` | `2,621` | `2,730` | `2,380` | `3,068` | `3,464` | `2 070` | **PASS** |
| `fm_get_execution` | `1,904` | `2,701` | `2,968` | `2,319` | `3,396` | `3,845` | `3 128` | **PASS** |
| `fm_get_solver_status` | `1,783` | `2,447` | `138,344` | `2,219` | `2,905` | `3,273` | `2 032` | **PASS** |
| `fm_get_performance` | `1,816` | `2,484` | `2,793` | `2,365` | `2,948` | `3,342` | `1 604` | **PASS** |
| `fm_get_diagnostics` | `1,844` | `2,508` | `2,776` | `2,285` | `3,008` | `3,447` | `2 112` | **PASS** |
| `fm_get_results` | `1,859` | `2,498` | `3,717` | `2,428` | `3,110` | `3,460` | `3 708` | **PASS** |

#### 8.3.2 Zbiorcze wyniki bramek `pre-connect`, przeciążenia, narzutu, niezmienności, porównania i rollbacku

| Metryka / próba | Metodyka i parametry | Próg docelowy G1 | Zmierzony wynik | Status |
|---|---|---|---|---|
| Kontrola brzegowa (`pre-connect`) | Unauth `401`, błędny Bearer `401`, zamienione tokeny REST↔MCP `401`, obcy `Origin` `403`, `GET /v2/mcp` `405 Allow: POST`, `off` JSON `404` bez HTML | `7 / 7 PASS` | **7 / 7 PASS** (`0,848–2,676 ms`) | **PASS** |
| Przeciążenie (`benchmark-overload`) | Współbieżność `12` (`>2/grant`) + seria `65` (`>60/min/grant`) | HTTP `429` + `Retry-After`, `0` × `5xx`, `no-store` | `3` × `429` (`Retry-After: 1`) + `17` × `429` (`Retry-After: 60`), `0` × `5xx`, `0` braków `no-store` | **PASS** |
| Wpływ na aktywny solver (`benchmark-overhead`) | 5 sparowanych naprzemiennych okien po `10 s` (`100 s` live `96×96×2` FDM CPU, `1 RPC/s`, load `4,985/2,858/2,203`) | Spadek mediany `<= 2,0%` | Baseline `58,061 steps/s`, observed `58,058 steps/s`, spadek mediany **`-0,3453%`** (zakres `-0,5267%` do `+0,6757%`, `0` błędów RPC) | **PASS** |
| Niezmienność stanu naukowego | 15-krokowy relaks FDM CPU bez MCP vs z `24` wywołaniami MCP (`1 RPC/s`, `0` błędów) | Identyczny wynik fizyczny | `stage_diffs = {}`, `energies_exact_match = true`, `table_last_row_exact_match = true` | **PASS** |
| Porównanie naprzemienne AB/BA (automatyczne) | 5 par naprzemiennych: 8 odczytów REST v2 vs 6 wywołań MCP na tej samej sesji | Reprodukowalny pomiar (nie zastępuje badania człowieka) | REST `19,631 ms` / `30 204 B` vs MCP `9,027 ms` / `20 678 B` (**`-54,02%` czasu**, **`-31,54%` bajtów**); badanie GUI człowieka: **`NOT VERIFIED`** | **PASS** (auto) / **`NOT VERIFIED`** (GUI) |
| Restart, `modern-2026` i rollback `off` (`T088`) | Rozłączenie/połączenie, restart do `modern-2026`, powrót `just docker-dev ... off` | Wyzerowane granty, `-32022` dla `2025-06-18`, JSON `404` w `off`, zero sekretów, Control Room działa | Granty `1 -> 0` (stary token `401 no-store`), `2025-06-18` → `400 -32022`, `off` → JSON `404` (`mcp_disabled`, brak HTML/CORS), `ctl.sock=NO`, sekrety hosta i wolumenu usunięte, `mcp-grant-list` exit `2`, Control Room `200 HTML` | **PASS** |

### 8.4 Decyzja inwestycyjna G1 → G2

| Kryterium decyzji | Próg G1 | Zweryfikowany wynik | Status |
|---|---|---|---|
| Poprawność strukturalna `O01–O12` | `12 / 12` | **`12 / 12`** (`7` w pełni `LIVE`: `O01, O02, O04, O06, O08, O09, O12` + `5` `LIVE + unit backing`: `O03, O05, O07, O10, O11`) | **PASS** |
| Naruszenia krytyczne (sesja, grant, limity bajtów, skutki uboczne, niezmienność, fałszywy dowód GPU/zbieżności, wycieki sekretów) | `0` | **`0`** | **PASS** |
| Opóźnienie lokalne `p95` i narzut solvera | `p95 <= 250 ms`, narzut `<= 2,0%` | `p95 = 2,45–3,40 ms`, spadek mediany `-0,3453%` | **PASS** |
| Odpowiedzi językowe `O01–O12` w kliencie AI | `>= 10 / 12` | **`5 / 5`** uruchomionych w izolowanym `codex-cli 0.180.0` (`O01, O03, O06, O08, O09`), pozostałe `7 / 12` nieuruchamiane | **`NOT VERIFIED`** (pełne `10/12`) |
| Skrócenie mediany czasu diagnozy vs Control Room (praca człowieka) | `>= 25%` | Automatyczne AB/BA: **`-54,02%`**; interaktywne badanie człowieka w GUI Control Room nieprzeprowadzone | **`NOT VERIFIED`** (GUI człowieka) |
| **Decyzja końcowa o `observer.v1` i wejściu w `P10–P20`** | G1 techniczne + próg użyteczności | **Kontrakt techniczny i bezpieczeństwa `observer.v1` (G1) zweryfikowany (`PASS`) — gotowy do ograniczonego pilotażu lokalnego DEV; decyzja inwestycyjna o otwarciu `P10–P20` (G2+) wstrzymana do wykonania badania z udziałem operatora w GUI i domknięcia oceny językowej pozostałych 7 przypadków.** | **G1: PASS · G2+: HOLD (`NOT VERIFIED`)** |
