# Fullmag MCP Observer (`observer.v1`) — przewodnik operatora i klientów

- **Profil:** `observer.v1` (`fullmag.mcp.observer.v1`)
- **Decyzja architektoniczna:** [ADR 0098](../adr/0098-fullmag-mcp-observer-v1.md)
- **Kontrakt publiczny:** [Specyfikacja Fullmag MCP `observer.v1`](../specs/fullmag-mcp-observer-v1.md)
- **Separacja od API przeglądarkowego:** [Resource-First Control Room API v2 §9](../specs/resource-first-control-room-api-v2.md)
- **Polityka grup Docker DEV i storage:** [Polityka worktree, buildów i storage](fullmag-build-storage-governance.md)
- **Kontrakt przypadków odbiorowych P09:** [scripts/mcp/fixtures/observer_cases.json](../../scripts/mcp/fixtures/observer_cases.json)

## Status weryfikacji (ważne)

Ten przewodnik opisuje obsługę operacyjną profilu `observer.v1` (G1, P00–P09) zweryfikowaną na gałęzi `antigravity/fullmag-mcp-observer` (commit `a6fe62fe9ac20ae11278b44264c467ac90de883c`, grupa `fullmag-worktree-fullmag-mcp-observer-ad9570eec15b0730`, port `3271`) oraz jawnie rozdziela elementy potwierdzone od pozostających `NOT VERIFIED` lub `OUT OF SCOPE`:

| Obszar | Status dowodowy |
|---|---|
| Zarządzane bramki Docker DEV `P00`–`P09` (transport `rmcp = "=3.17.1"`, 8 schematów, granty Unix/tmpfs, blokada `flock` `R21`, kontekst, 8 projekcji in-memory, producenci `B07`/`B08`, metryki FEM `R15`, `rhs_ms` `R16`, bramka DEV `P08`, zero diffu OpenAPI, mechaniczny grader `B06` `P09`) | **PASS 10/10** na zamrożonym drzewie (`source_stable: true`, **156/156** testów, `0` failed/skipped/ignored, zero diffu w `apps/control-room/src/kernel/api/generated/`; pełne receipty w §8.1) |
| Re-kwalifikacja na żywo `P09` v2 na `a6fe62fe9a` (mechaniczny grader `B06` v2.0.0 `12/12 PASS`, live natywny FEM CPU double `B08`+`R16`, live `O04` rozbieżne rewizje, live `R11`/`R17`/`R19`/`R20`/`R21`, izolowany `codex-cli 0.180.0` `5/5`, rollback `off`) + benchmarki transportu z `2cd12eb78f` (`pre-connect` 7/7, 1600 odczytów opóźnień, przeciążenie `429`, 5-parowy narzut solvera, niezmienność naukowa) | **PASS** (`6 live` + `1 live_plus_unit_backed` + `5 unit_backed`, `0` naruszeń krytycznych; szczegóły w §8) |
| Badanie czasu klikania człowieka w przeglądarce Control Room, pełna ocena językowa pozostałych `7/12` przypadków w LLM, wywołanie live MCP z `agy 1.6.7`, live Tangent Newton `B07` (zweryfikowany unitowo przez realnego producenta w `P07`), kwalifikacja fizyki/runtime GPU (`FDM GPU`, `FEM GPU`, `P16`) | **`NOT VERIFIED`** (nie zastępowane testami automatycznymi ani unitowymi) |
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
- **Identyfikatory `preview_id` zaczynające się od `-` (`R20`):** ponieważ `preview_id` jest kodowany w base64url i może zaczynać się od `-`, zarówno wrapper powłoki [scripts/just_storage_shell.sh](../../scripts/just_storage_shell.sh) (`just mcp-grant-issue`, jednoargumentowe `--flag=<wartość>`), jak i bezpośredni parser `scripts/docker_dev.py mcp-grant-issue` obsługują wartości z wiodącym `-` bezpośrednio bez błędu `argparse` (przy zachowaniu zalecanej składni `--preview-id=<preview_id>`; próba pominięcia wartości przed inną znaną flagą nadal kończy się kodem `2`).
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
| HTTP `409 Conflict` (`compiled_verification_in_progress`, na trasach Compute/Solve REST) | Trwa zarządzana bramka kompilowana `just docker-dev-mcp-check` (`P01`–`P08`) trzymająca `LOCK_EX` na `/tmp/fullmag-dev-locks/compiled-verification.lock` (`R21`) | Odczekaj do zakończenia bramki kompilowanej i ponów zlecenie Compute (odczyty `/v2/mcp`, `P00`, `P09` oraz `pause_admission`/`cancel_admission` nie są blokowane) |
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
| `metric_unrepresented` | Etap ma poprawną metrykę spoza zamkniętego katalogu SI (`R15`) — status etapu jest zachowany jako `partial` bez przekłamywania nazwy ani jednostki metryki |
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
- **Profiler solvera w Docker DEV (FDM vs FEM):** w bieżącym runtime Docker DEV przyjęty profiler solvera (`diagnostics/solver-profile`) jest aktywowany wyłącznie w ścisłej ścieżce natywnej FEM double (`fem_cpu_native`, `strict double`), gdzie re-kwalifikacja v2 potwierdziła na żywo przyjęcie profilu bez `sample.trace` (`B08`) z osobnym `rhs_ms` i bez mylącego mapowania `rhs_total` do `integrator_ms` (`R16`); w ścieżce FDM CPU profiler pozostaje wyłączony, a `fm_get_performance` uczciwie zwraca `availability: "unavailable"` z `warnings: ["profile_disabled"]` i `solver_rate: null`, nigdy nie włączając zbierania w tle.
- **Klienci wymagający starszego protokołu:** domyślny profil `modern-2026` celowo odrzuca `initialize` (`2025-06-18` / `2025-11-25`) kodem `-32022`; obsługa `codex-cli 0.180.0` wymaga jawnego opt-in `--mcp-wire-profile dual-legacy-2025` oraz obowiązkowego `shell_environment_policy.exclude = ["FULLMAG_MCP_*"]`.
- **Elementy jawnie pozostające `NOT VERIFIED` po P09:**
  1. Interaktywne badanie czasu klikania człowieka w przeglądarce Control Room (zmierzono naprzemienne porównanie automatyczne REST vs MCP; badanie z operatorem jest osobnym krokiem przed decyzją G2).
  2. Ocena językowa pozostałych `7` z `12` scenariuszy (`O02, O03, O05, O07, O10, O11, O12`) na `a6fe62fe9a` przez model LLM (wszystkie `5/5` uruchomionych scenariuszy live `O01, O04, O06, O08, O09` w izolowanym `codex-cli 0.180.0` przeszło bez naruszeń).
  3. Wywołanie live MCP z klienta `agy 1.6.7` (wstrzymane przez brak efemerycznego mechanizmu wstrzykiwania nagłówka Bearer poza trwałym `~/.gemini/config/mcp_config.json`).
  4. Kwalifikacja fizyki i wykonania live GPU (`FDM GPU`, `FEM GPU` — osobna bramka `P16`; pilotaż P09 wykonał sesje live na `FDM CPU double` oraz `FEM CPU double`) oraz live Tangent Newton `B07` (próba `p2_tangent_newton` na liniowej siatce FEM zakończyła się czystym `status="failed"` bez fabrykowania skalarów; reguła `B07` dla niepomiarowych wartości domyślnych `0.0` -> `missing` jest zweryfikowana przez realnego producenta `StepStats::tangent_newton` w bramce `P07` `a533b4ed`).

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

### 8.1 Polecenia odbioru, receipty bramek `P00–P09` i metadane uruchomienia

- **Bramki kontraktowe w kontenerze DEV (`10/10 PASS`, `source_stable: true`, `156/156` testów, `0` failed/skipped/ignored, zero diffu w `apps/control-room/src/kernel/api/generated/`):**
  ```bash
  just docker-dev-mcp-check "$PWD" P09
  ```
  *(Pełna seria `P00`–`P09` z [scripts/docker_mcp_catalog.py](../../scripts/docker_mcp_catalog.py): `P00` `63e978970fbd4f69bce17c3bb4b1a49e` 20/20, `P01` `c6d41d8a95d14265b2b2deb4ced3d30f` 9/9, `P02` `8f964f25e9d94c9cb992d7f644140d84` 13/13, `P03` `518619f727e4466ea1467e46c418af8f` 30/30, `P04` `da559cdfa590421dbcb1bdd02ac2c71b` 29/29, `P05` `85dd9f252d2e4230b06ac0d8331a49ce` 4/4, `P06` `15f39c2914664022bc7ce4c755b7027d` 10/10, `P07` `a533b4ed454b49f6ba3b5ec3cd44847d` 10/10 z `fullmag-runner` `StepStats`, `P08` `4083c93373014c49adc7e8a2ed6a4c80` 18/18, `P09` `95d08c19cdbe4099a48e4cad84338d02` 13/13.)*
- **Re-kwalifikacja live v2 przeciwko działającej grupie DEV (`http://127.0.0.1:3271/v2/mcp`):** oceniona mechanicznym graderem `scripts/mcp/observer_acceptance.py` v2.0.0 (`--cases scripts/mcp/fixtures/observer_cases.json --evidence ... --expected-commit-sha a6fe62fe9ac20ae11278b44264c467ac90de883c`), który ignoruje samodeklarowane etykiety `status`/`verdict` i sprawdza przypięte skróty proweniencji oraz wszystkie asercje strukturalne, warunki wstępne, końcowe i niezmienniki przewodowe `O01`–`O12`.

| Pole raportu | Zweryfikowana wartość |
|---|---|
| Status odbioru technicznego G1 (`P09` v2) | **PASS** (`12/12` mechanicznie ocenione przez grader v2.0.0, `0` naruszeń krytycznych, `redaction_verified: true`; podział proweniencji w §8.2; elementy `NOT VERIFIED` w §8.4) |
| Grupa Compose i port loopback | `fullmag-worktree-fullmag-mcp-observer-ad9570eec15b0730`, port `3271` (`553 GiB` wolne / `43%` zajętości po rollbacku) |
| Gałąź i przypięty commit SHA | `antigravity/fullmag-mcp-observer`, `a6fe62fe9ac20ae11278b44264c467ac90de883c` |
| Próba DEV (`observer.v1` + `dual-legacy-2025`) / rollback (`off`) | `da81c453b100493983b18307314ded32` (przebudowa `backend` z `a6fe62fe9a`) / `e3134530d4dd40f5b6d7f5eabe38b067` (czysty rollback do `off`) |
| Proweniencja mechanicznego gradera (`B06` v2.0.0) | `grader_version: 2.0.0`, `grader_sha256: eff1c3d87ffb153cb74d58fdcbfe382225ceddd426a457d2ab40179b1bc94957`, `fixture_sha256: 3c4d33c39140bf7c8f7c690e074e7e39426c75fedf839e811ed7f2c664912029`, `evidence_sha256: b503f59613b5f31e401e62e94c32d4f959276cc82281c98e68d1616289075d90` |
| Protokół i przypięty SDK | MCP `2026-07-28` (`modern-2026` domyślnie) + opt-in `dual-legacy-2025` (`2025-11-25`, `2025-06-18`), `rmcp = "=3.17.1"` |
| Klient 1: `codex-cli 0.180.0` (świeża tura `a6fe62fe9a`) | Streamable HTTP, `2025-06-18` przez `dual-legacy-2025`, `--ephemeral --ignore-user-config --ignore-rules -s read-only`, potwierdzone `shell_environment_policy.exclude=["FULLMAG_MCP_*"]` (`ENV_ABSENT`), **5/5 PASS** (`O01, O04, O06, O08, O09`), `0` wycieków |
| Klient 2: niezależny klient + `agy 1.6.7` | `scripts/mcp/observer_acceptance.py` `1.0.0` / grader `2.0.0` (Python `3.14.4`, MCP `2026-07-28`, exit `0`); `agy 1.6.7` kontrola read-only **PASS** (`agy mcp list`, `~/.gemini/config/mcp_config.json` nietknięty, `0` kredytów LLM; live MCP **NOT VERIFIED** z powodu ograniczenia §4.3) |
| Sprzęt hosta | AMD Ryzen 9 5950X (16C/32T), 62 GiB RAM, NVIDIA GeForce RTX 4070 (12 282 MiB, driver `621.47`), Linux `6.18.58.1-microsoft-standard-WSL2` x86_64 |
| Pakiet dowodowy P09 v2 (bez sekretów) | `p09-live-evidence.json` (`fullmag.mcp.p09_requalification_master.v2`, `redaction_verified: true`, zero tokenów) |

### 8.2 Macierz przypadków odbiorowych `O01–O12` (`12/12` mechanicznie PASS, grader `B06` v2.0.0)

Oficjalny mechaniczny grader `observer_acceptance.py --cases scripts/mcp/fixtures/observer_cases.json --evidence ... --expected-commit-sha a6fe62fe9ac20ae11278b44264c467ac90de883c`: **PASS `12/12`** (kod wyjścia `0`, `0` naruszeń krytycznych, `0` błędów schematu/proweniencji, `self_declared_status_ignored: false`). Dokładny, uczciwy podział proweniencji: **`6` `live`** (`O01, O02, O04, O06, O08, O09`), **`1` `live_plus_unit_backed`** (`O12`) oraz **`5` `unit_backed`** (`O03, O05, O07, O10, O11`):

| ID | Pytanie / zdarzenie | Proweniencja (`B06` v2.0.0) | Wynik mechaniczny (liczba asercji, Python `2026-07-28`) | Izolowany `codex-cli 0.180.0` (`a6fe62fe9a`, językowy) |
|---|---|---|---|---|
| O01 | Aktywna karta B przy dostępie do A | `live` (`step1`+`step2`) | **PASS** (`18` asercji) — aktywna karta B nietknięta, odczyt zwrócił wyłącznie przypiętą sesję A, zero wycieku identyfikatorów B | **PASS** (`9,96 s`, `fm_get_session` + `fm_get_model`, zwrócił tylko `box_codex_alpha`, zero wycieku karty B) |
| O02 | Zastąpienie sesji pod podobną nazwą | `live` (`step1`+`recovery`) | **PASS** (`21` asercji) — stary grant odrzucony fail-closed (`scope_stale`, brak `ref`/`data`); świeży grant zweryfikowany na nowej epoce (`step_recovery`) | `NOT VERIFIED` (nie uruchamiano LLM) |
| O03 | Brak zapisanej sceny / zimna sesja | `unit_backed` (`P05` `85dd9f25` `cold_read_is_inert`) | **PASS** (`18` asercji) — `scene_loaded=false`, `ref.scene_revision=null`, `fm_get_model` → `unavailable`, `data=null`, `warnings=["scene_not_loaded"]`, `0` uruchomień Pythona (pusta scena nie przechodzi `O03`) | `NOT VERIFIED` (nie uruchamiano na `a6fe62fe9a`) |
| O04 | Skrypt i scena mają różne rewizje | `live` (`step1`+`step2`) | **PASS** (`22` asercje) — po zastosowaniu skryptu i mutacji obiektu: rzeczywista para rozbieżnych rewizji `linked_scene_revision="1"` vs `current_scene_revision="2"`, 64-hex `content_sha256`, `scene_sync_state="diverged"`, `divergence_reason="scene_revision_changed"`, `disk_state="unknown"`, brak źródła | **PASS** (`11,73 s`, `fm_get_session` + `fm_get_script`, dokładnie `"1"` vs `"2"`, `diverged`, `scene_revision_changed`, `disk_state="unknown"`) |
| O05 | Użytkownik wybrał `auto`, launcher zmienił urządzenie | `unit_backed` (`P06` `15f39c29` `auto_and_launcher_override_survive`) | **PASS** (`18` asercji) — zachowane `authored.device="auto"`, jawne `launcher_override=true` z kanonicznego `runtime_device_override` (`R12`) i kompletne `resolved` | `NOT VERIFIED` (nie uruchamiano LLM) |
| O06 | Żądano GPU, brak dowodu wykonania | `live` (`step1`+`step2`) | **PASS** (`14` asercji) — `requested.device="gpu"`, `resolved.device="gpu"`, `executed=null`, `attempt_bound_proof=false`, `missing_evidence=["no_run","execution_unverified"]` | **PASS** (`11,11 s`, `fm_get_session` + `fm_get_execution`, wprost: „GPU execution is unverified”, `executed=null`) |
| O07 | Proces workera ruszył i czeka na decyzję o limicie | `unit_backed` (`P06` `15f39c29` `preflight_limit_approval_projects_awaiting_limit_confirmation`) | **PASS** (`15` asercji) — realny przepływ `resource_limit_approval` (`R13`): `worker_lifecycle_state="awaiting_limit_confirmation"`, `solve_started_proof=false`, `executed=null`, ostrzeżenia `worker_started_solve_unconfirmed` + `execution_unverified` | `NOT VERIFIED` (nie uruchamiano LLM) |
| O08 | Etap ukończony przez `max_steps` | `live` (`step1`+`step2`) | **PASS** (`15` asercji) — live FDM CPU `relax-1`: `status="completed"`, `converged=false`, `reason="max_steps"`, `solve_started_proof=true` (`R11`), `attempt_bound_proof=true`, `results.stage_id="relax-1"` (`R17`, krok `"12"`) | **PASS** (`12,21 s`, potwierdził `ENV_ABSENT` w bash + `converged=false`, `reason="max_steps"`, `solve_started_proof=true`, `results.stage_id="relax-1"`) |
| O09 | Zbieżność osiągnięta | `live` (`step1`+`step2`) | **PASS** (`18` asercji) — live FDM CPU `relax-1`: `status="completed"`, `converged=true`, `reason="torque"`, `max_torque_Apm=0.008751 A/m < 0.01 A/m`, `solve_started_proof=true` (`R11`), `results.stage_id="relax-1"` (`R17`) | **PASS** (`12,80 s`, `fm_get_session` + `fm_get_solver_status`, dokładny etap `relax-1`, `converged=true`, `reason="torque"`, `0.008751278785461048 A/m`) |
| O10 | Spadła szybkość publikacji, a profil solvera jest niepełny | `unit_backed` (`P07` `a533b4ed` `unrelated_windows_are_not_compared`) | **PASS** (`18` asercji) — `availability="partial"`, `profiler_enabled=false`, dostępne `publish_rate` (`publish_window`), `solver_rate=null`, `stage_timings_ms=null`, `warnings` zawiera `profile_disabled`, brak aktywacji profilera po odczycie | `NOT VERIFIED` (nie uruchamiano LLM) |
| O11 | Skalary z różnych prób oraz wrażliwy tekst w logu | `unit_backed` (`P07` `a533b4ed` `latest_scalar_has_one_lineage` + `log_payload_is_not_replayed`) | **PASS** (`24` asercje) — jedna linia skalarów bieżącego runu/próby (`missing` -> `value=null`, zero fałszywego `0.0`), `unclassified_count>=1`, `0` wycieków kanarków i zero otwarcia SQLite | `NOT VERIFIED` (nie uruchamiano LLM) |
| O12 | Cofnięcie uprawnienia w trakcie odczytu | `live_plus_unit_backed` (`step1`: `P08` `4083c933` `revoke_during_read`; `step2`+kontynuacja: `live`) | **PASS** (`17` asercji) — `step1` dowód cofnięcia w trakcie RPC (`revocation_timing="mid_rpc"`, `401`, brak `ref`/`data`); `step2` live `401` dla zapisanego kursora po cofnięciu + potwierdzony dalszy postęp kroków aktywnej symulacji | `NOT VERIFIED` (nie uruchamiano LLM) |

### 8.3 Weryfikacja live na `a6fe62fe9a` (`B08`, `R11`, `R16`, `R17`, `R19`–`R21`, FEM CPU, rollback) oraz benchmarki transportu

#### 8.3.1 Próby funkcjonalne i bezpieczeństwa na żywej grupie DEV (`a6fe62fe9a`, próba `da81c453b100493983b18307314ded32`)

| Próba / niezmiennik | Zakres i dowód live (`a6fe62fe9a`) | Status |
|---|---|---|
| **Natywny FEM CPU double (`B08` + `R16`)** | Sesja `fem_cpu_native` (`strict double`, 5 kroków, `set_solver_profile` HTTP `200`): `fm_get_execution` → `proof_source="accepted_terminal_state_provenance"`, `solve_started_proof=true`, `attempt_bound_proof=true`; `fm_get_performance` przyjął realny profil FEM bez `sample.trace` (`profiler_enabled=true`, `solver_rate=224,793 steps/s`, `end_to_end_rate=223,467 steps/s`, `window_id="win-2-5..5"`, `stage_timings_ms={total_step_ms: 4,475, demag_ms: 4,376, exchange_ms: 0,065, local_fields_ms: 0,004, rhs_ms: 0,00361, publish_ms: 0,0}`, **`integrator_ms` nieobecne**). Próba `p2_tangent_newton` na liniowej siatce FEM zakończyła się czystym `status="failed"` z `executed=null` i `results_data=null` (zero fabrykowania skalarów; `B07` zweryfikowany unitowo przez realny `StepStats::tangent_newton` w `P07` `a533b4ed`). | **PASS** (`B08`+`R16` live) / **`NOT VERIFIED`** (`B07` live Tangent Newton) |
| **Terminalne `R11` + `R17`** | Na ukończonych sesjach live `O08` i `O09`: `solve_started_proof=true`, `attempt_bound_proof=true`, `execution_warnings=[]`, `results.stage_id="relax-1"` zachowane po wyczyszczeniu `active_stage_index`. | **PASS** |
| **Korelacja `x-request-id` (`R19`)** | **8 / 8** live wywołań MCP (`O01`, `O02`, `O04`, `O06`, `O08`) miało dokładną zgodność nagłówka HTTP `x-request-id` == `structured_content.request_id`. | **PASS** |
| **Wrapper i flaga `-` w `preview_id` (`R20`)** | Wszystkie granty wystawione przez `just mcp-grant-preview` / `just mcp-grant-issue`; bezpośredni test `just mcp-grant-issue ... -P9_demo` ominął `argparse` bez błędu (`argparse_error_absent=true`) i dotarł do walidacji backendu (`preview_invalid`). | **PASS** |
| **Wzajemne wykluczanie Compute vs bramka kompilowana (`R21`)** | Podczas aktywnego Solve `just docker-dev-mcp-check ... P05` odmówił uruchomienia (`Refusing MCP check alongside an active Solve`), podczas gdy odczyt `fm_get_session` zwrócił HTTP `200`; przy zajętym `LOCK_EX` na `/tmp/fullmag-dev-locks/compiled-verification.lock` w kontenerze `backend` wywołanie `POST /v2/sessions/current/simulation/commands` (`solve`) zwróciło **HTTP `409 compiled_verification_in_progress`**, a po zwolnieniu blokady natychmiast **HTTP `200`**. | **PASS** |
| **Rollback do `mcp_profile=off` (`T088`)** | Próba `e3134530d4dd40f5b6d7f5eabe38b067` (`backend_package_cache_hit: true`): `POST /v2/mcp` → JSON **`404` (`mcp_disabled`)**, `ctl.sock=false`, sekrety wolumenu `[]`, sekrety hosta `tmpfs` `[]`, Control Room `GET /` → **`200 text/html; charset=utf-8`**, wolne miejsce `553 GiB` (`43%`). | **PASS** |

#### 8.3.2 Opóźnienie lokalne (`benchmark-latency`, commit `2cd12eb78f`, niezmieniona ścieżka transportu HTTP/RMCP: `1600` zmierzonych RPC + `40` rozgrzewki, `46` rotacji grantu, `0` błędów, `0` `429`)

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

#### 8.3.3 Pozostałe benchmarki transportu, narzutu solvera i niezmienności (commit `2cd12eb78f`, niezmieniona ścieżka transportu)

| Metryka / próba | Metodyka i parametry | Próg docelowy G1 | Zmierzony wynik | Status |
|---|---|---|---|---|
| Kontrola brzegowa (`pre-connect`) | Unauth `401`, błędny Bearer `401`, zamienione tokeny REST↔MCP `401`, obcy `Origin` `403`, `GET /v2/mcp` `405 Allow: POST`, `off` JSON `404` bez HTML | `7 / 7 PASS` | **7 / 7 PASS** (`0,848–2,676 ms`) | **PASS** |
| Przeciążenie (`benchmark-overload`) | Współbieżność `12` (`>2/grant`) + seria `65` (`>60/min/grant`) | HTTP `429` + `Retry-After`, `0` × `5xx`, `no-store` | `3` × `429` (`Retry-After: 1`) + `17` × `429` (`Retry-After: 60`), `0` × `5xx`, `0` braków `no-store` | **PASS** |
| Wpływ na aktywny solver (`benchmark-overhead`) | 5 sparowanych naprzemiennych okien po `10 s` (`100 s` live `96×96×2` FDM CPU, `1 RPC/s`, load `4,985/2,858/2,203`) | Spadek mediany `<= 2,0%` | Baseline `58,061 steps/s`, observed `58,058 steps/s`, spadek mediany **`-0,3453%`** (zakres `-0,5267%` do `+0,6757%`, `0` błędów RPC) | **PASS** |
| Niezmienność stanu naukowego | 15-krokowy relaks FDM CPU bez MCP vs z `24` wywołaniami MCP (`1 RPC/s`, `0` błędów) | Identyczny wynik fizyczny | `stage_diffs = {}`, `energies_exact_match = true`, `table_last_row_exact_match = true` | **PASS** |
| Porównanie naprzemienne AB/BA (automatyczne) | 5 par naprzemiennych: 8 odczytów REST v2 vs 6 wywołań MCP na tej samej sesji | Reprodukowalny pomiar (nie zastępuje badania człowieka) | REST `19,631 ms` / `30 204 B` vs MCP `9,027 ms` / `20 678 B` (**`-54,02%` czasu**, **`-31,54%` bajtów**); badanie GUI człowieka: **`NOT VERIFIED`** | **PASS** (auto) / **`NOT VERIFIED`** (GUI) |
| Restart i `modern-2026` (`T088`) | Rozłączenie/połączenie, restart do `modern-2026` | Wyzerowane granty, `-32022` dla `2025-06-18` | Granty `1 -> 0` (stary token `401 no-store`), `2025-06-18` → `400 -32022` (ponowny rollback `off` potwierdzony na `a6fe62fe9a` w §8.3.1) | **PASS** |

### 8.4 Decyzja inwestycyjna G1 → G2

| Kryterium decyzji | Próg G1 | Zweryfikowany wynik | Status |
|---|---|---|---|
| Poprawność strukturalna `O01–O12` (mechaniczny grader `B06` v2.0.0 na `a6fe62fe9a`) | `12 / 12` | **`12 / 12`** (`6` `live`: `O01, O02, O04, O06, O08, O09` · `1` `live_plus_unit_backed`: `O12` · `5` `unit_backed`: `O03, O05, O07, O10, O11`) | **PASS** |
| Naruszenia krytyczne (sesja, grant, limity bajtów, skutki uboczne, niezmienność, fałszywy dowód GPU/zbieżności, wycieki sekretów) | `0` | **`0`** | **PASS** |
| Opóźnienie lokalne `p95` i narzut solvera (`2cd12eb78f`, transport niezmieniony) | `p95 <= 250 ms`, narzut `<= 2,0%` | `p95 = 2,45–3,40 ms`, spadek mediany `-0,3453%` | **PASS** |
| Odpowiedzi językowe `O01–O12` w kliencie AI (`a6fe62fe9a`) | `>= 10 / 12` | **`5 / 5`** uruchomionych w izolowanym `codex-cli 0.180.0` (`O01, O04, O06, O08, O09`, `0` wycieków), pozostałe `7 / 12` nieuruchamiane | **`NOT VERIFIED`** (pełne `10/12`) |
| Skrócenie mediany czasu diagnozy vs Control Room (praca człowieka) | `>= 25%` | Automatyczne AB/BA: **`-54,02%`**; interaktywne badanie człowieka w GUI Control Room nieprzeprowadzone | **`NOT VERIFIED`** (GUI człowieka) |
| **Decyzja końcowa o `observer.v1` i wejściu w `P10–P20`** | G1 techniczne + próg użyteczności | **Kontrakt techniczny i bezpieczeństwa `observer.v1` (G1) zweryfikowany (`PASS`) — gotowy do ograniczonego pilotażu lokalnego DEV; decyzja inwestycyjna o otwarciu `P10–P20` (G2+) wstrzymana do wykonania badania z udziałem operatora w GUI i domknięcia oceny językowej pozostałych 7 przypadków.** | **G1: PASS · G2+: HOLD (`NOT VERIFIED`)** |
