# MicroLab w HOME Fullmaga

## Instrukcja dla użytkownika

1. Otwórz **Home → Settings → Integrations** w głównym oknie Fullmaga.
   Włącz **Enable MicroLab**. Poniżej przełącznika pojawi się logowanie.
2. Wybierz [Generate token in MicroLab](https://amucontainers.orion.zfns.eu.org/dashboard/settings/cli-tokens).
   Zaloguj się do MicroLabu i utwórz osobny token CLI dla Fullmaga.
3. Wklej token w pole **MicroLab CLI token**, opcjonalnie zaznacz **Remember encrypted token on this host**
   (dostępne wyłącznie dla lokalnego uruchomienia na adresie pętli zwrotnej) i wybierz **Sign in**.
   Po sprawdzeniu konta zobaczysz nazwę użytkownika, status zapisu na hoście oraz czas wygaśnięcia w swojej strefie czasowej.
4. **Check access** ponownie sprawdza konto. Kiedy serwer nie odpowiada,
   panel oznacza dostęp jako niepotwierdzony i pozwala ponowić próbę bez utraty bieżącego widoku lub się wylogować.
5. Przejdź do **Home → MicroLab** po lewej stronie. Zakładka jest dostępna bezpośrednio także przed zalogowaniem
   i udostępnia zarówno formularz logowania (w tym 1-klikowe wznowienie z zapisanego na hoście tokenu), jak i pełne sterowanie kolejką.
   **Refresh** ponawia odczyt aktywnych oraz zakończonych sesji i zadań. Gdy widzisz panel, lista odświeża się co 15 sekund
   oraz po powrocie do karty. Otwarcie formularza nie dubluje odświeżania.
6. **Sign out** blokuje automatyczne wznowienie. Wspólny profil Windows zachowuje tę decyzję po restarcie i w innych lokalnych buildach.
   Żeby wrócić, wybierz **Resume with saved host token** lub zaloguj się ponownie.
   **Forget saved host token** (lub `DELETE /v2/platform/microlab/session?forget_host=true`) usuwa dodatkowo zaszyfrowany token z dysku hosta.
   Pozostałe obliczenia w MicroLabie i sam token CLI po stronie MicroLabu pozostają bez zmian. Token można unieważnić w ustawieniach MicroLabu.
   Jeżeli token trafił do rozmowy, logu lub zrzutu ekranu, unieważnij go i utwórz nowy.

## Zapamiętanie konta na lokalnym hoście (UI, Linux/WSL i Windows)

Token CLI można zapisać na lokalnym hoście bezpośrednio z interfejsu (**Remember encrypted token on this host** podczas logowania w zakładce **Home → MicroLab** lub w **Settings → Integrations**) albo z terminala poleceniem `just microlab-login`. Korzystaj z tej opcji wyłącznie na prywatnym komputerze i z zaufanymi źródłami.

Backend zapisuje zaszyfrowany token wyłącznie w trybie `ServerDeploymentMode::Local` po potwierdzeniu lokalnego żądania z pętli zwrotnej (`Origin` na `localhost` / `127.0.0.1` / `[::1]` oraz `Sec-Fetch-Site: same-origin`).

### Windows i WSL z profilem Windows

Przy starcie `just docker-dev` Fullmag sprawdza lokalną grupę Docker i łączy ją z profilem użytkownika Windows. Gdy połączenie działa, token i ustawienia modułu są przechowywane razem w `%LOCALAPPDATA%\Fullmag\MicroLab\cli-token-v1.dpapi`. Windows szyfruje zawartość przez DPAPI w zakresie `CurrentUser`. Plik ze starszym formatem zawierającym sam token jest nadal odczytywany.

Po włączeniu modułu, zapamiętania tokenu i automatycznego logowania można otworzyć `/home/microlab` w nowym profilu przeglądarki lub na innym lokalnym porcie. Klient pobiera ustawienia z lokalnego API. Backend weryfikuje zapisany dostęp przy użyciu profilu Windows. Token nie trafia w odpowiedzi do przeglądarki. Używaj zaufanych buildów, bo inne lokalne instancje podłączone do tego samego profilu mogą korzystać z konta.

**Sign out** zachowuje zaszyfrowany token do jawnego wznowienia. Wyłączenie modułu wstrzymuje dostęp do czasu ponownego włączenia. Unieważnienie tokenu w MicroLabie jest osobną operacją.

**Forget saved host token** oraz `just microlab-forget` usuwają token z profilu. Sam plik może pozostać, bo zawiera również preferencje. Usunięcie dotyczy wszystkich lokalnych instancji korzystających z tego profilu. Zaktualizuj wszystkie instancje, w których logujesz się do MicroLaba. Instancja ze starszym API i starszą obsługą profilu Windows może nadal skasować zapis przy logowaniu tymczasowym.

### Lokalny backend bez połączenia z profilem Windows

W tej konfiguracji backend używa własnego sejfu w katalogu stanu workspace. Docker DEV montuje `<storage_root>/user-data/<projekt-compose>/microlab/` pod `/user-data/microlab/` w kontenerze. Katalog ma uprawnienia `0700`, a pliki `host.key` i `cli-token-v1.enc` są zapisywane z uprawnieniami `0600`. Dostępność tokenu zależy od tego, który katalog jest zamontowany w backendzie. Ustawienie widoczności modułu pozostaje w profilu przeglądarki.

Bez profilu Windows klient API spoza zaufanego lokalnego interfejsu może otworzyć wyłącznie sesję tymczasową. Taka sesja nie odczytuje ani nie zmienia lokalnego zapisu.

### Logowanie tymczasowe i zmiana konta

Jeśli na hoście jest już zapisane konto, wznów je przez **Resume with saved host token**. Aby zalogować się tymczasowo, najpierw wybierz **Forget saved host token** i potwierdź usunięcie. Możesz też zastąpić poprzednie konto, logując się nowym tokenem z włączonym zapamiętywaniem.

W lokalnym interfejsie w obu trybach wartość `false` lub brak pola `remember_on_host` przy logowaniu z tokenem CLI oznacza żądanie sesji tymczasowej. Gdy istnieje zapis, API zwraca HTTP 409 (`microlab_saved_login_conflict`) przed uwierzytelnieniem. Ten sam konflikt dotyczy próby wyłączenia zapamiętywania w ustawieniach zapisanego profilu. Zmiana rewizji przez inną instancję podczas operacji wymaga odświeżenia ustawień.

W obu trybach API może wykorzystać aktualny uchwyt z `/dev/shm/fullmag-microlab-v1.json`. Jeśli po restarcie API brakuje takiej sesji w pamięci, wznowienie z profilu wymaga ponownego uwierzytelnienia w MicroLabie.

## Uruchamianie i wznawianie Remote

1. Po włączeniu modułu wybierz **Remote** w Home lub **+ Remote** na pasku kart.
   Możesz zalogować się także w tym oknie. Przycisk **Connect to an existing server**
   prowadzi do formularza bezpośredniego połączenia.
2. Wybierz **Remote session**, projekt z dostępnym katalogiem scratch i partycję.
   **Standard CPU** oraz **Proxima CPU** używają obrazu CPU. **Proxima · 1 × H100**
   wymaga GPU. MicroLab zwraca dostępne partycje wraz z listą projektów.
   Wpisz fragment nazwy, np. `lodz` dla Łodzi. Strzałki zmieniają zaznaczenie,
   Enter zatwierdza projekt, a Escape zamyka listę.
3. Podaj nazwę, liczbę CPU, RAM i limit czasu. **MicroLab only** zachowuje wyniki
   w `workspace/scratch/fullmag_scratch`. **MicroLab + local folder…** dodatkowo kopiuje
   gotowe wyniki do wskazanego katalogu. Po ponownym otwarciu programu wskaż go
   ponownie, żeby wznowić kopiowanie. Dane w MicroLabie pozostają na miejscu.
   Nowy katalog kopii nosi nazwę `Fullmag-MicroLab-<id>`. Gdy w wybranym folderze
   istnieje tylko katalog zadania ze starszej wersji, Fullmag wznawia w nim
   pobieranie z zachowaniem zapisanych sum kontrolnych.
4. Kliknij **Queue Remote session** raz. W oknie oczekiwania widzisz,
   czy zadanie jest w kolejce, startuje, czy czeka na połączenie. Możesz zamknąć
   formularz i wrócić przez **View status**. Kiedy Slurm
   przydzieli zasoby, a MicroLab przygotuje połączenie, Fullmag otworzy kartę.
   Możesz utworzyć model lub otworzyć model, który już działa w tej sesji.
5. Zamknięcie okna pozostawia zadanie w MicroLabie. W tym samym profilu na tym samym
   komputerze i pod tym samym adresem lokalnego Fullmaga aplikacja ponownie
   sprawdzi konto, wróci do oczekiwania albo otworzy ostatni model. Wznowienie
   używa dotychczasowego zadania, bez ponownego zlecenia i bez tworzenia modelu.
   Dostęp wymaga ważnego logowania. Po restarcie API potrzebne jest także
   zapamiętane logowanie na tym komputerze i zgodność identyfikatora konta.
6. **Disconnect** lub zamknięcie samej karty usuwa ją z listy do wznowienia.
   Aby wrócić, otwórz **Remote** i wybierz istniejące zadanie. Zatrzymanie
   zasobów przed limitem czasu wymaga zakończenia zadania w MicroLabie.
   Po wylogowaniu lub wygaśnięciu dostępu sprawdź stan konta w **Home → MicroLab**.
   Zapamiętanie konta nie przenosi listy otwartych kart między przeglądarkami.

**Headless tasks** kolejkuje od 1 do 100 ścieżek do skryptów Python względem
`workspace/scratch/fullmag_scratch`. Zadania kończą się po wykonaniu skryptów.
**WebUI on MicroLab** otwiera formularz MicroLabu z szablonem Fullmaga. W tej sesji
przeglądarka korzysta z interfejsu uruchomionego w MicroLabie.

## Widoczność w aplikacji

Moduł jest domyślnie wyłączony (`opt-in`). Gdy jest wyłączony, zakładka w lewym pasku HOME oraz wszystkie opcje zdalnego kolejkowania i zrównoleglania na MicroLabie pozostają ukryte (bezpośrednie wejście pod `/home/microlab` pokazuje kartę 1-klikowego włączenia integracji).
Włączenie dodaje zakładkę **MicroLab** w HOME oraz polecenie **Start: MicroLab** do palety
ekranu startowego. Po włączeniu zakładka otwiera się bezpośrednio także przed zalogowaniem, wyświetlając kartę logowania lub wznowienia sesji.

Przy ręcznym połączeniu z działającym API użyj poświadczeń Fullmaga.
Token CLI służy wyłącznie do logowania w panelu konta MicroLab. Operacje
na modelach przez `/v2/sessions` dotyczą przydzielonego już serwera.

Wspólny profil Windows przechowuje wybór modułu. Bez tego profilu przeglądarka używa
`fullmag.modules.microlab.enabled.v1` w `localStorage` i zdarzeń `storage` między kartami pod tym samym adresem.
Formularz zapamiętuje
osobno dla każdego konta i trybu ostatnie poprawne parametry pod kluczem
`fullmag.microlab.launch.v1.<user_id>.<mode>`. Są to numer projektu, partycja,
CPU, RAM i limit czasu. Przy otwarciu ponownie sprawdza projekt i partycję
w aktualnym katalogu. Reset usuwa preferencje danego trybu. Ścieżki, treści
skryptów, nazwy zadań i poświadczenia pozostają poza tym wpisem. Gdy przeglądarka blokuje magazyn, wybór działa w bieżącym
oknie. Ustawienie dotyczy widoczności funkcji. Dostęp do danych konta nadal
wymaga logowania i sprawdzenia uprawnień przez MicroLab.

Po wyłączeniu modułu zapisane połączenia MicroLab są ukryte. Wspólny profil
pozwala wznowić dostęp po ponownym włączeniu, jeśli konto wciąż jest ważne,
użytkownik się nie wylogował i zezwolił na automatyczne logowanie.
Bezpośrednie połączenia HTTP i HTTPS pozostają dostępne. Wyłączenie modułu
nie kończy prac w MicroLabie ani nie unieważnia tokenu CLI w MicroLabie.

## Sprawdzanie wyników po zakończeniu zadania

W **Home → MicroLab → History** wybierz **Inspect** przy zadaniu.
W **Diagnostics** sprawdź stan alokacji, kod zakończenia i dziennik Fullmaga.
Kod 0 dotyczy alokacji. Proces obliczeń mógł wcześniej zgłosić błąd.
Przy anulowaniu przed startem Inspector pozostawia niewykonane kroki bez potwierdzenia.

Gdy zapis Zarr kończy się błędem, odszukaj w dzienniku numer etapu
(`stage index` liczony od zera) i nazwę operacji. `publish table` oznacza
zapis tabeli, `publish continuous index` publikację indeksu, a `publish stage
manifest` publikację metadanych etapu. Przy atomowym zapisie metadanych
komunikat zawiera też nazwę pliku oraz operację, np. `sync file` lub
`replace destination`. Zachowaj pełny komunikat z kodem systemowym.
Sam kod wejścia/wyjścia nie identyfikuje uszkodzonego podzespołu.

W **Files** kliknij **Check published files**. Fullmag pobiera pierwszą stronę
listy wyników dla tego zadania. Nie wybiera katalogu, nie pobiera zawartości
plików i nie uruchamia obliczeń. Gdy są kolejne strony, liczba jest dolną
granicą. Pusta lista oznacza brak wyników udostępnionych do synchronizacji.
Dane częściowe mogą nadal istnieć po stronie MicroLaba. Po błędzie odczytu
aplikacja sygnalizuje brak odpowiedzi i pozwala powtórzyć sprawdzenie.

**Choose local sync folder…** rozpoczyna kopiowanie i sprawdzanie sum SHA-256.
Potwierdzenie wymaga co najmniej jednego zweryfikowanego pliku. Dla zadania
zakończonego synchronizacja kończy się po przejściu wszystkich stron. Dla
aktywnego zadania lub zaplanowanego ponowienia Fullmag nadal sprawdza,
czy pojawiły się kolejne wyniki.

## Dostęp do kolejki, anulowanie i inspekcja błędów

Control Room wywołuje `POST /v2/platform/microlab/queue` przez lokalne API:

- `catalog` zwraca projekty, partycje i aktywne zadania Remote.
- `enqueue` przekazuje identyfikator żądania (`request_id`), który pozostaje taki sam przy ponowieniu niezmienionego zgłoszenia z formularza po niejednoznacznym błędzie. Po utracie odpowiedzi sprawdź listę istniejących zadań przed utworzeniem nowego zgłoszenia.
- `connect` pobiera nowy dostęp po potwierdzeniu tożsamości i gotowości tunelu. Brak zadania w katalogu podczas wznowienia lub stan końcowy usuwa wpis do wznowienia. Błąd sieci podczas oczekiwania nie powoduje kolejnego `enqueue`.
- `cancel` (`{"operation": "cancel", "task_id": <id>}`) oraz `cancel_job` (`{"operation": "cancel_job", "job_id": <id>}`) zatrzymują odpowiednio zadanie kolejki lub interaktywną sesję Fullmaga po weryfikacji właściciela (`owner_id`) oraz atrybucji Fullmaga (`application="fullmag"` / `template_name="fullmag.template"`), zwracając `{ cancelled, status, message? }` i unieważniając lokalny bufor historii.
- `details` (`{"operation": "details", "task_id": <id>}`) pobiera szczegóły wykonania zadania właściciela z `/api/v1/tasks/{task_id}`, zwracając oczyszczone z tokenów `Bearer` pola diagnostyczne: `{ task_id, status, state_reason?, exit_code?, error_summary?, error_details?, stdout_tail?, stderr_tail?, started_at_ms?, ended_at_ms? }` (końcówki `stdout_tail`, `stderr_tail` i ślady wyjątków są bezpiecznie przycinane na granicach UTF-8 do 8 KiB).

### Autonomiczna pula równoległych sesji headless (`/v2/platform/microlab/pools`)

Gdy moduł MicroLab jest włączony i zalogowany lokalnie (`ServerDeploymentMode::Local` + ważny `x-fullmag-microlab-session`), główny Fullmag może autonomicznie zrównoleglać `M` punktów obliczeniowych (np. `eigensolve` w pętli po polu zewnętrznym `B_ext` z wcześniej zrelaksowanym stanem) na `N` równoległych workerach `mode: "remote-controlled"` w MicroLabie:

- `GET /v2/platform/microlab/pools` zwraca podsumowania pul zalogowanego użytkownika (`{ pools: MicroLabPoolSummary[] }`).
- `POST /v2/platform/microlab/pools` waliduje regułę linii GPU (`requested_device="gpu"` wymaga partycji `"proxima"` — próba użycia `"proxima-cpu"` lub `"standard"` kończy się błędem fail-closed `400 microlab_gpu_partition_required` bez cichego fallbacku do CPU) oraz zawężenie ścieżek `local_path` i `output_directory` do dozwolonych katalogów danych użytkownika. Alokuje `min(max_workers, M)` workerów z idempotentnym `request_id` i uruchamia dynamiczny przydział zadań (`work-stealing`), jak tylko pierwszy worker osiągnie gotowość tunelu (`connect -> ready: true`).
- Dla każdego punktu worker tworzy czystą sesję `/v2/sessions`, przesyła pliki współdzielone (`shared_files`, np. siatkę `.msh`) oraz pliki punktu (`input_files`, np. zrelaksowany stan `.zarr.zip` / certyfikat równowagi `FMMRHL01`) przez `/v2/sessions/current/files/upload` z weryfikacją skrótów SHA-256, wykonuje skrypt przez `/v2/sessions/current/model/script/apply` i `/v2/sessions/current/simulation/commands`, pobiera wygenerowane artefakty do `<output_directory>/<shard_id>/` oraz zachowuje `requested_device` i `resolved_execution`. Przejściowe błędy tunelu (`502/503/504`) odświeżają połączenie przez `connect` i ponawiają punkt (do 2 razy), natomiast błędy deterministyczne fizyki lub pamięci kończą punkt natychmiast bez ponawiania.
- `GET /v2/platform/microlab/pools/{pool_id}` zwraca szczegółowy stan puli, slotów workerów, czasów wykonania, błędów i plików wyjściowych każdego punktu.
- `POST /v2/platform/microlab/pools/{pool_id}/control` (`{ "action": "pause" | "resume" | "cancel" }`) wstrzymuje pobieranie kolejnych punktów, wznawia pracę albo anuluje oczekujące punkty, zatrzymuje aktywne komendy workerów i zwalnia przydziały Slurm przez `cancel`. Po zakończeniu wszystkich punktów w kolejce wszystkie zaalokowane workery Slurm są zwalniane automatycznie.

Logowanie CLI korzysta z istniejącego
mechanizmu MicroLabu. Fullmag odrzuca nieaktywne konta i wymaganą, niedokończoną
konfigurację 2FA. Ta ścieżka nie daje dowodu świeżego potwierdzenia drugiego
składnika i nie zawęża uprawnień JWT po stronie MicroLabu.
Logowanie przez przeglądarkę z dodatkowym 2FA i ograniczonym tokenem wymaga
odrębnego kontraktu po stronie MicroLabu.

## Widoki aktywności w HOME

Po otwarciu MicroLaba widać **Queue**. Liczniki dotyczą własnych zadań
Fullmaga. Wpisz nazwę, numer Slurm lub nazwę projektu i zawęź listę filtrem
stanu, np. **Queued**. To samo zlecenie Remote może wystąpić w katalogu
połączeń i wśród zadań. Po połączeniu danych jest liczone jeden raz.

| Lista | Znaczenie i źródło |
| --- | --- |
| **Remote Sessions** | Aktywne kontenery z interfejsem Fullmaga (`fullmag.template`). Przydział zasobów Slurm może obsługiwać wiele sesji modeli. Podgląd pokazuje nazwę, stan, projekt, numer zadania, partycję, zasoby, limit czasu, znaczniki czasu oraz ewentualny powód zatrzymania. |
| **Remote Tasks** | Zlecenia pojedynczych obliczeń z interfejsem (**With UI**) lub bez niego (**Headless**). Oba rodzaje kończą się po obliczeniach. Podgląd pokazuje postęp, ścieżkę skryptu `.py`, zasoby, czasy wykonania oraz kod wyjścia i podsumowanie błędu. |
| **Queue** | Wspólna lista wszystkich aktywnych sesji i zadań Fullmaga tego użytkownika, w tym oczekujących na przydział. |
| **History** | Ostatnie zakończone, anulowane lub błędne sesje (`history_sessions`) oraz zadania (`history_tasks`) Fullmaga tego użytkownika z inspekcją wyjątków i logów. |

Control Room odczytuje [zasób aktywności](../../crates/fullmag-api/src/router_v2/handlers/platform/microlab.workspace.openapi.json)
przez `GET /v2/platform/microlab/workspace` z nagłówkiem `x-fullmag-microlab-session`.
Fullmag sprawdza zalogowaną tożsamość w `auth/me` i filtruje `owner_id`. Do UI
przekazuje wyłącznie pola widoku w `sessions`, `tasks`, `tasks_available`, `history_sessions`, `history_tasks` oraz `fetched_at_ms`.
Historia nieaktywnych sesji i zadań jest buforowana w pamięci na użytkownika przez 45 sekund (z łagodną degradacją do pustej historii przy błędzie lub przekroczeniu czasu odpowiedzi), dzięki czemu 15-sekundowe odświeżanie aktywnej kolejki nie obciąża nadmiarowo MicroLabu i nigdy nie blokuje widoku aktywnych prac.
Treści skryptów Slurm, pełne parametry Pythona i tokeny tuneli zostają poza odpowiedzią (ewentualny `access_url` jest zawężany do domen `*.amucontainers.orion.zfns.eu.org` z usunięciem parametrów zapytania i fragmentu).

- Dla `GET /api/v1/jobs/` obowiązuje filtr aktywnych rekordów i dokładna wartość
  `template_name=fullmag.template`. Sama nazwa kontenera nie wystarcza.
- Gdy `GET /api/v1/tasks/` zwraca prawidłową pierwszą stronę z `total=0`
  i pustą listą, Fullmag pokazuje zero aktywnych zadań. Przy niepustej kolejce
  wymaga jawnych oznaczeń aplikacji i trybu dla zadań właściciela.
  Przy niepotwierdzonych oznaczeniach lub błędzie pobierania Fullmag zwraca
  `tasks_available=false` i nadal pokazuje dostępne sesje. Lista zadań Remote
  pochodzi z osobnej operacji `catalog` i pozwala wrócić do istniejącego zadania.

## Przepływ i czas życia poświadczeń

Control Room wywołuje zasób [API Fullmaga](../../crates/fullmag-api/src/router_v2/handlers/platform/microlab.openapi.json)
pod ścieżką `/v2/platform/microlab/session`. Wszystkie operacje zachowują
istniejące uwierzytelnienie API Fullmaga. Token CLI nie zastępuje wartości
`FULLMAG_API_AUTH_TOKEN`.

| Metoda i ścieżka | Co przekazuje klient | Co robi Fullmag |
| --- | --- | --- |
| `POST /v2/platform/microlab/session` | `{ "cli_token", "remember_on_host"?: bool }` | Przy konflikcie sesji tymczasowej z zapisanym kontem zwraca `409`. W przeciwnym razie wysyła token do `POST /api/v1/auth/cli-login`, weryfikuje JWT przez `GET /api/v1/auth/me`, opcjonalnie szyfruje token w sejfie hosta (`Local` + `same-origin` pętli zwrotnej) i zwraca `user_id`, `username`, `expires_at_ms`, losowy `session_handle` oraz `host_token_saved`. |
| `POST /v2/platform/microlab/session` | `{ "device_login": true, "explicit"?: bool }` z lokalnego interfejsu pętli zwrotnej | Wznawia sesję z aktualnego uchwytu lub zaszyfrowanego tokenu zgodnie z preferencjami. Gdy wznowienie jest niedostępne, zwraca `204`. |
| `GET /v2/platform/microlab/session` | Nagłówek `x-fullmag-microlab-session` z identyfikatorem logowania | Ponownie wywołuje `auth/me`, sprawdza tożsamość oraz stan konta i zwraca `user_id`, `username`, `expires_at_ms`, `host_token_saved` bez identyfikatora logowania. |
| `DELETE /v2/platform/microlab/session` | Nagłówek `x-fullmag-microlab-session` oraz opcjonalnie `?forget_host=true` | Wylogowuje użytkownika i blokuje automatyczne wznowienie. Opcja `forget_host=true` usuwa też zapamiętany token. |
| `GET /v2/platform/microlab/device` | Lokalne żądanie `same-origin` | Zwraca `available`, `host_token_saved`, `can_resume` i opcjonalnie `preferences` ze wspólnego profilu. |
| `PUT /v2/platform/microlab/device` | `module_enabled`, `remember_on_host`, `auto_sign_in` oraz `profile_revision` z ostatniego odczytu | Zmienia preferencje wspólnego profilu. Przy konflikcie wersji lub próbie wyłączenia zapamiętywania z zapisanym tokenem zwraca `409`. |
| `DELETE /v2/platform/microlab/device` | Lokalne żądanie `same-origin` | Usuwa zapisany token i uprawnienie do wznowienia sesji. |

Backend łączy się bezpośrednio przez HTTPS z `amucontainers.orion.zfns.eu.org`,
z wyłączonymi przekierowaniami i automatycznym proxy. Ten host musi być osiągalny
z procesu API Fullmaga. Klient wysyła token jedynie do własnego API na adresie
pętli zwrotnej lub pod tym samym adresem HTTPS co aplikacja. Pole jest czyszczone
przy wysłaniu. Wyłącz z logów ciała żądań i odpowiedzi oraz nagłówki
uwierzytelniania. JWT pozostaje w pamięci lokalnego API. Token CLI, JWT i tokeny
pracowników MicroLabu nie trafiają do zapisu wznowienia ani do Web Storage.

Dla otwartych lub oczekujących kart Remote lokalny klient zapisuje w IndexedDB
wyłącznie poufny identyfikator logowania, identyfikator użytkownika, termin
wygaśnięcia i pary identyfikatorów zadania i modelu. Rekord jest szyfrowany
AES-GCM z nieeksportowalnym kluczem Web Crypto przechowywanym w tym profilu.
Skrypt uruchomiony pod tym samym adresem może użyć klucza. Korzystaj z zaufanego
profilu i wyloguj się na współdzielonym komputerze. Przy braku obsługi zapisu
wróć do działającego zadania ręcznie. Kopiowanie do lokalnego katalogu wymaga
osobnej zgody przeglądarki.

Każde logowanie
ma osobny identyfikator. Restart API unieważnia te powiązania. Wdrożenie z wieloma
procesami musi kierować żądania jednej sesji do tej samej instancji. Utrata karty
lub nieudane wylogowanie może pozostawić wpis w API do wygaśnięcia. Serwer odrzuca
wygasłe wpisy przy odczycie i usuwa je także podczas okresowego sprzątania.
Limit wynosi 512 równoczesnych wpisów na router.

## Weryfikacja integracji

- Włącz zapamiętanie i automatyczne logowanie w testowym profilu Windows. Otwórz
  `/home/microlab` w dwóch czystych profilach przeglądarki i w drugiej lokalnej
  grupie Docker. Sprawdź dostęp bez ponownego wpisywania tokenu. W testowym
  profilu sprawdź też wylogowanie i jawne wznowienie po restarcie.
- Przy wyłączonym module sprawdź HOME, paletę poleceń, Remote backend oraz
  listę połączeń. Włączenie ma odsłonić zakładkę. Bez zapamiętanego
  logowania lokalna próba wznowienia ma zwrócić `204` bez wywołania MicroLabu. Wyłącz moduł z innej karty
  podczas odczytu. Sprawdź powrót do Overview i odrzucenie spóźnionej odpowiedzi.
- W środowisku testowym użyj wydzielonego konta i osobnego, odwoływalnego tokenu.
  Porównaj nazwę konta po zalogowaniu z profilem MicroLabu.
- Sprawdź odrzucenie błędnego tokenu i komunikat o wymaganym skonfigurowaniu 2FA.
  Odpowiedź i diagnostyka nie powinny zawierać poświadczeń.
- Otwórz dwie karty. Wyloguj jedną podczas sprawdzania dostępu. Spóźniona
  odpowiedź nie powinna przywrócić logowania. Druga karta powinna nadal działać.
- Zamknij okno podczas oczekiwania oraz po otwarciu modelu. Porównaj numer
  Slurm, identyfikator modelu, ponowne połączenie WebSocket oraz widoczność
  i rozmiar bufora WebGL. Sprawdź, że ponowne wejście nie wysyła `enqueue`
  ani `POST /v2/sessions`. Powtórz po odłączeniu karty i po cofnięciu dostępu.
- Po zakończeniu testów wyloguj obie karty i odwołaj token testowy w MicroLabie.
