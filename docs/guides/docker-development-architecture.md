# Architektura developerska Fullmaga w Docker Compose

Decyzja użytkownika z 17.10.2026: [ADR 0061](../adr/0061-docker-development-build-and-runtime-container.md).
Kontrakt: dwa stałe kontenery aplikacji; backend buduje i uruchamia kod w tej
samej instancji. Dane techniczne procesu budowania są izolowane w nazwanych
wolumenach Docker/BuildKit przypisanych do grupy Compose. Sesje, projekty,
ustawienia i wyniki symulacji pozostają w fizycznym storage Windows. Wdrożenie
i dowody tego wariantu: **NOT VERIFIED**.

## Źródła i usługi

[`compose.dev.yaml`](../../compose.dev.yaml) definiuje projekt wybranego,
zarejestrowanego checkoutu Git. Jedna ścieżka wskazuje główny checkout lub
worktree; oba kontenery dostają jego readonly bind mount.

| Usługa | Odpowiedzialność | Dostęp sieciowy |
| --- | --- | --- |
| `frontend` | Przypięte zależności JS, Next.js dev, HMR i proxy API | Jeden wybrany port `127.0.0.1:<port>:8080` |
| `backend` | Walidacja pakietu, build do publikacji gdy potrzebny, potem API, Python DSL i native runtime | Wyłącznie `backend:8081` w prywatnej sieci projektu |

W kontenerze `frontend` port 8080 obsługuje osobny proces Node. Przekazuje
`/v2` wraz z WebSocketami do `backend:8081`, a strony, zasoby i HMR do
Next.js na `127.0.0.1:8082`. Przeglądarka zachowuje jeden origin, a API
pozostaje dostępne podczas kompilacji po zmianie źródeł UI.

Backend zawiera FDM CPU, FDM GPU, FEM CPU i FEM GPU. Wybór realizacji następuje
w modelu i plannerze, a wymuszone GPU nie ma cichego fallbacku CPU. Obecność
bibliotek i udany build nie dowodzą wykonania ani obsługi dowolnego modelu.

Dostępność wyboru GPU w formularzu wymaga aktualnego potwierdzenia urządzenia
przez backend oraz obsługi wybranej ścieżki FDM/FEM przez runtime. Brak GPU,
nieaktualny odczyt, błąd lub trwające wykrywanie blokują wybór GPU z podaniem
powodu; poprzednia próbka nie zastępuje aktualnego potwierdzenia. CPU pozostaje
dostępne, jeżeli runtime zgłasza obsługę tej ścieżki. Zapisany model lub skrypt
wymuszający GPU zachowuje ten zamiar i otrzymuje błąd dostępności zamiast
niejawnego przełączenia na CPU.

Główny checkout używa `fullmag-master`, a worktree
`fullmag-worktree-<worktree_id>`. Każda grupa ma własną sieć bridge, port,
ustawienia i historię projektów. Docker IPAM przydziela osobną podsieć;
nie używamy sieci external, host network ani stałych adresów IP.
Port wybiera operator. Kolizja kończy się błędem, bez automatycznego
przejęcia portu lub zatrzymania innej grupy.

### Kontrakt wejść developerskich

Launcher rozwiązuje tożsamość checkoutu, grupę Compose i storage danych użytkownika
oraz przekazuje readonly źródła i Git common directory. Przy każdym starcie backend
sam sprawdza aktualne pliki i zależności i przygotowuje zweryfikowany manifest oraz
prywatny cień źródeł w technicznym wolumenie Docker. Kompilator pracuje na spójnym
wejściu danego buildu; zapis kolejnej zmiany w Windows nie miesza plików trwającej
kompilacji. Provenance, logi i receipty buildu również trafiają do wolumenu
technicznego, a nie do hostowego storage sesji. Ten podział po restarcie bez procesu
launchera na hoście pozostaje **NOT VERIFIED**.

Ten sam kontener `backend` wykonuje build i następnie uruchamia aplikację.
Nie powstaje oddzielny kontener `backend-build` dla iteracji dev; nie ma też
TAR-u źródeł ani transferu dużego pakietu przez storage Windows między
kontenerem budującym a runtime. Przygotowanie przypiętego obrazu toolchaina
oraz krótkie narzędzia sprawdzające storage są osobnymi operacjami utrzymania,
a nie dodatkowymi usługami aplikacji.

ADR 0076 zastępuje dotychczasową topologię wielu prywatnych volume’ów dla daily
DEV. Wymagany jest jeden stabilny `BuildControl.volume` na grupę: dotychczasowy
root control/lock/namespace zostaje, `private/backend` montuje się jako `/build`,
`private/frontend` jako frontend state, a `private/ledger` jako `/host-ledger`.
Frontend nie montuje rootu control, backend cache ani ledgeru. Pakiet backendu,
Cargo registry/git i pnpm store pozostają w globalnych shared volumes; obrazy i
BuildKit w magazynie Dockera. Nie zmieniaj nazwy prywatnego volume przy zmianie
toolchaina, profilu, dependency hash ani próby. Fingerprint weryfikuje cache;
niezgodny cache można inwalidować pod blokadą, po zachowaniu pakietu current i
jednego zweryfikowanego rollbacku. Hostowy run root, źródła, sesje i wyniki
zachowują dotychczasową granicę. Stare cache wymagają migracji pojedynczej,
stopped/drained grupy, archiwum i kontroli referencji. Ta decyzja jest
kontraktem; implementacja, mounty, restart i compiler-output cleanup są **NOT VERIFIED**.
Zakres supersession: [ADR 0076](../adr/0076-single-private-volume-per-dev-group.md).
 Cleanup compiler outputs `.fullmag-build`, cache-hit i nieudana generacja
 podlegają sekcji 7 ADR 0076; runtime pozostaje **NOT VERIFIED** do czasu dowodu
 z docelowej grupy.

Historyczny opis incremental compiler outputs zachowujemy jako dowód starszego
wariantu; nie określa on nowej retencji `.fullmag-build` z ADR 0076.
Zmiana kodu aplikacji nie przebudowuje automatycznie CUDA, MFEM, hypre ani
libCEED. Zmiana zależności, kompilatora lub flag może unieważnić szerszy cache.
Blokada grupy chroni wszystkie zapisy do stabilnego `BuildControl.volume`;
odrębne grupy mogą kompilować równolegle. Toolchain/ABI fingerprint steruje
zgodnością i inwalidacją cache, nie tworzy nowej nazwy volume. Blokady i rejestry
techniczne buildu pozostają w granicy grupy Compose.
Przydziały CPU/RAM/GPU grupy przechodzą przez jej własny ledger
(`group-ledger-v1`, [ADR 0067](../adr/0067-docker-dev-group-isolation.md)):
`private/ledger` w tym samym stabilnym `BuildControl.volume`, montowany pod
`/host-ledger`; operacyjny stan runtime, nie cache buildu ani dane sesji. Grupy nie rezerwują zasobów między sobą; chronią je
statyczne budżety `FULLMAG_DEV_*`. Globalny `host-ledger-v1` dotyczy release,
kwalifikacji i managed runtime.

## Polecenia trybu developerskiego

Uruchamiaj je z PowerShella Windows albo Linux/WSL, z Git, Pythonem hosta i
silnikiem Docker Linux. GPU wymaga dostępu NVIDIA z kontenera. Windows używa
contextu `desktop-linux` oraz profilu `windows-folder-v1` na NTFS/ReFS.
Linux/WSL używa bieżącego endpointu Docker i osobnego profilu `linux-native-v1`
na lokalnym ext4/xfs/btrfs; WSL wymaga integracji dystrybucji w Docker Desktop.
Checkout w katalogu domowym WSL jest obsługiwany. Szczegóły:
[konfiguracja Linux/WSL](docker-setup-linux-wsl.md) oraz
[ADR 0064](../adr/0064-docker-development-linux-wsl-host.md).
Host nie potrzebuje Cargo ani CMake. `just` jest potrzebny dla recept i pełnego
`setup_docker.py --check`; launcher Pythona można wywołać bez niego.

### Nowy klon i konfiguracja

Zastąp przykładowe ścieżki własnymi. Storage musi być poza checkoutami.
Dla głównego checkoutu ustaw `$source = $main`; worktree jest opcjonalne.

```powershell
$main = "C:\path\to\fullmag-project\fullmag"
$source = "C:\path\to\fullmag-project\worktrees\my-task"
$storage = "C:\path\to\fullmag-storage"

git clone https://github.com/MateuszZelent/fullmag $main
Set-Location $main
git worktree add $source -b codex/my-task master
python -B scripts/setup_docker.py --repo-root $main --source-root $source --storage-root $storage --port 3197
python -B scripts/setup_docker.py --repo-root $main --check
```

Kreator zachowuje istniejące ustawienia i sekrety `.env`. Pyta o ścieżki i port,
zapisuje `FULLMAG_PROJECT_STORAGE_ROOT` oraz konfigurację hosta w głównym
checkoutcie i waliduje marker storage. Nie buduje, nie uruchamia ani nie
zatrzymuje kontenerów i nie usuwa danych. Nowe worktree tego samego projektu
korzystają z tej konfiguracji przez resolver, bez kopiowania `.env`.

### Start

```powershell
Set-Location $source
just --list
just docker-dev "$source" 3197
```

Start sam przygotowuje toolchain przy pierwszym użyciu lub zmianie przypiętych
zależności, a zgodne obrazy wykorzystuje ponownie. Osobne
`just docker-dev-toolchain` pozostaje opcjonalnym przygotowaniem zależności
lub narzędziem diagnostycznym. Start uruchamia dwie stałe usługi; backend wykonuje swój build
przed API. Otwórz `http://127.0.0.1:3197/workspace`. Brak `--script` oznacza Home,
a nie automatyczny wybór dawnej sesji.

Ponowne `just docker-dev` uzgadnia istniejącą grupę przez `ensure_up`.
Przy zgodnych źródłach, obrazach i konfiguracji wykorzystuje działające usługi
bez restartu; podany skrypt aktywuje istniejącą ścieżką w tej grupie. Zmiana
źródeł uruchamia kontrolowany restart, a zatrzymana grupa jest wznawiana na
podstawie zachowanych receiptów. Niezdrowy backend, nieznany owner lub
niejednoznaczne zasoby nie są przerywane ani przejmowane; wymagają rozstrzygnięcia
stanu. Szczegóły uzgadniania opisuje [przewodnik DEV](docker-volume-development.md).

Po uruchomieniu tej grupy skrypt można aktywować bez ręcznego przepisywania
attemptu i digestu konfiguracji:

```powershell
just docker-dev-script "examples/x.py"
```

Launcher czyta tylko bieżący `development/current.json` oraz trzy zweryfikowane
wskaźniki faz z control volume, wiąże je z dokładnymi kontenerami backendu i
frontendu, sprawdza immutable image, źródło, config digest, prywatną sieć
backendu i loopbackowy port frontendu. Brak jednej pary lub więcej niż jedna
zgodna para kończy się błędem. Jawne `source_root`, `port` i `request_id` można
przekazać jako opcjonalne argumenty recepty, a istniejące ręczne piny pozostają
pod `just docker-dev-script-pinned`.

Obie recepty działają na pierwszym planie przez cały czas przebiegu: wypisują
adres `/workspace` na zweryfikowanym porcie, nowe wpisy engine log oraz zmiany
statusu, kroku i czasu solvera. Końcowy JSON pozostaje na stdout; komunikaty
terminalowe są na stderr i są opróżniane na bieżąco. `interactive=True` nie
odłącza terminala. Przy `wait_for_solve=True` terminal czeka, aż użytkownik
wybierze Compute w interfejsie.

Ctrl+C wysyła pojedynczą komendę Stop z jawnym `target.run_id` oraz przypiętym
API instance i session scope, następnie obserwuje stan końcowy z budżetem
30 sekund (pojedyncze zapytanie ma dodatkowy, ograniczony timeout).
Potwierdzone przerwanie zwraca kod 130; niepotwierdzony Stop również zwraca
130, lecz wynik ma `state=unknown` i komunikat o konieczności sprawdzenia UI.
Launcher nie powtarza mutacji po utracie odpowiedzi. Nie zatrzymuje usług ani
nie usuwa wyników. Przerwanie przed uzyskaniem odpowiedzi aktywacji może mieć
nieznany wynik; zachowane receipty wymagają wtedy uzgodnienia, bez ponawiania
Solve. Opcjonalny `run-script --timeout-seconds` ogranicza samą obserwację i
nie wysyła Stop. Niskopoziomowe `docker_dev.py activate-script` pozostaje
operacją samej aktywacji dla narzędzi recovery.

Na Windows wolne miejsce dla danych technicznych sprawdzaj na dysku danych
Docker Desktop: tam znajdują się named volumes i BuildKit. `FULLMAG_PROJECT_STORAGE_ROOT`
zawiera dane użytkownika i nie powinien być używany jako rezerwuar cache buildu.
Dokładne progi dla cache frontendu, Cargo i toolchaina muszą być sprawdzane przez
launcher; ich zgodność z tym podziałem pozostaje **NOT VERIFIED**. Brak miejsca
powinien przerwać start przed kosztownym buildem i zachować sesje, wyniki oraz
współdzielone zależności; compiler outputs podlegają ADR 0076.

Odpowiednik bez `just`:

```powershell
python -B "$main\scripts\docker_dev.py" --repo-root $main up --source-root $source --port 3197
```

### Cykl edycji i przebudowy

Frontend reaguje przez HMR na zapis plików. Tryb obserwacji wynika z mountu
źródeł `/opt/fullmag/source` i jest zapisany w receipcie jako `watch_mode`:

- `native` — bind z ext4, xfs albo btrfs (checkout w Linux/WSL). Zapis generuje
  zdarzenia inotify w kontenerze, więc Watchpack nie odpytuje drzewa;
- `polling` — każdy inny mount, w tym bind z dysku Windows przez 9p, który nie
  dostarcza zdarzeń. Watchpack domyślnie odpytuje co `5000` ms, a lokalne
  `FULLMAG_WATCHPACK_POLLING_MS` dopuszcza `250`–`10000` ms. Wykrycie edycji
  może poczekać do następnego skanu. Każdy działający frontend odpytuje przez
  ten sam serwer 9p, więc bezczynne grupy obciążają też I/O pozostałych.

Po wykryciu zmiany Next przebudowuje zmienione moduły. Docker DEV pomija wygenerowane
katalogi `.fullmag-frontend`, `.next*` i `node_modules`; `app`, `src`, `public`
i `scripts` pozostają obserwowane. Zależności pnpm i cache Next zostają w
subpath `private/frontend` stabilnego volume; HMR nie buduje backendu ani toolchaina.

Tailwind używa jawnych wzorców plików w `app/globals.css`, ograniczonych do
`app` i `src`. Nowe pasujące pliki i klasy pozostają wykrywane przez HMR.
Wzorce unikają kosztownego wyznaczania globów katalogów na montowaniu Windows;
nie zmieniają źródeł na kopię w kontenerze ani nie obejmują storage/cache.

Backend przebudowuje się po jawnym restarcie. Przed nim zapisz projekt i zakończ
aktywną symulację. W Docker Desktop otwórz backend właściwej grupy i wybierz
Restart; odpowiednik CLI to:

```powershell
docker ps --filter "label=com.docker.compose.project=<compose-project>" --filter "label=com.docker.compose.service=backend"
docker restart <backend-container-id>
docker logs -f <backend-container-id>
```

Usługi Compose DEV ustawiają Docker `json-file` logging z rotacją `10m × 3`
na każdy kontener. Frontend zapisuje szczegóły Next w stałym
`/state/development/next.log` z subpath `private/frontend`, z limitem 64 MiB. Nadmiar trafia
do rotowanego logu Docker. Przy następnym starcie, pod blokadą procesu,
pełny log jest atomowo przenoszony do jednej poprzedniej kopii
`next.log.rollback`; niepełny log pozostaje do dalszego dopisywania.
Szczegóły i pozostałe ograniczenia retencji opisuje
[cykl danych](docker-build-storage-lifecycle.md#4-co-sprzątamy-automatycznie-a-co-pozostaje).
Limity logów nie są quota dla cache, wolumenów ani BuildKit.

Poziom logów backendu ustawia `RUST_LOG` podane przy starcie grupy, na przykład
`RUST_LOG=debug just docker-dev "$PWD"`. Launcher przyjmuje tylko `error`,
`warn`, `info`, `debug` i `trace`; domyślny poziom to `info`. Powtórzone
ostrzeżenia projekcji API wypisuje najwyżej raz na 5 minut dla każdej fazy
i podaje liczbę pominiętych w polu `suppressed`.

Każdy start weryfikuje aktualne zamontowane źródła i pakiet. Zgodny pakiet
pozwala przejść do API bez kompilacji; po zmianie wejść build może wymagać pełnej
kompilacji, której private compiler outputs podlegają ADR 0076. Użytkownik nie
odświeża osobno manifestu i nie uruchamia drugiego kontenera budującego. Frontend pozostaje uruchomiony.

Przy zgodnym obrazie i mountach restart zachowuje ID backendu. Zmiana obrazu lub
mountów może wymagać odtworzenia usługi. Sesje, wyniki i baza grupy pozostają.
Nie zastępuj tego procedurą `down --volumes`, przejęciem obcej grupy ani resetem
ownera. Niepotwierdzone zatrzymanie wymaga kanonicznego recovery; nie jest zgodą
na ponowne uruchomienie aktywnej symulacji. Zachowaj logi i receipty błędu.

### Kontynuacja po potwierdzonym anulowaniu zadania i terminalnym ownerze Failed

`recover-cancelled-volume` rozróżnia recovery ownera `Unknown` od kontynuacji
autentycznego, terminalnego `Failed`. Ten drugi wariant wymaga poprawnego
receiptu natywnego anulowania wskazanego zadania, zgodnych hashy requestu,
ownera, konfiguracji, process receipt i katalogów oraz braku nieterminalnych
zadań i aktywnych rezerwacji. Pod lease grupy ponownie sprawdza oba kontenery,
źródła, storage i ich piny, a następnie usuwa wyłącznie wskazaną parę maintenance.
Layout `group-volume-v1`, dane użytkownika i wyniki pozostają zachowane.

Kontynuacja `Failed` korzysta z istniejącego jawnego pinu
`FULLMAG_DOCKER_PREVIOUS_CONFIG_SHA256` oraz zwykłego `service-ensure`.
Rotacja konfiguracji sprawdza poprzednie bajty i profil operatora; zmienia
plik konfiguracji i zachowuje jego poprzednią wersję, bez edycji katalogów
runów lub wyników. Native sprawdza terminalnego ownera i przejmuje jego lock
przez normalny startup. Nie przepisujemy `Failed` na `Unknown`, nie tworzymy
fikcyjnego receiptu native recovery i nie odtwarzamy anulowanego zadania.
Start nie otrzymuje skryptu ani parametrów cancellation maintenance.
Receipt `cancelled_failed_owner_continuation` zapisuje tryb i piny tej operacji.
Nowy backend musi przejść zwykłą bramkę cgroup READY oraz admission API;
testy źródeł nie potwierdzają wykonania tej ścieżki w runtime.

### Odzyskiwanie po anulowaniu zaakceptowanego FDM GPU po przygotowaniu in-process

Jeżeli zaakceptowany run FDM GPU strict double otrzymał kompletny receipt geometrii,
siatki i przestrzeni, ale został anulowany przed Compute, użyj wyłącznie jawnego
wariantu `in-process-fdm`. Domyślny `failed-external` nadal obsługuje wyłącznie
przygotowanie zakończone błędem zewnętrznego procesu. Wariant in-process nie
tworzy ani nie udaje rekordu nieudanego preparera.

Podgląd wymaga dokładnych pinów development, iteracji i aktywacji. Zwiąże RunIntent
z niezmienną definicją, StudyPlan i katalogiem ProblemIR w CAS, potwierdzi zgodną
intencję FDM GPU strict double, komplet pięciu certyfikatów oraz zamkniętą bramkę
manualnego startu. Odrzuci claim/admission/worker, lease solvera lub hosta,
rezerwację, niepustą kolejkę, zewnętrzny launch/exit/lease preparera i receipt
retry. Nie uruchamia Solve ani ponownego startu.

Po błędzie zewnętrznego preparera zaakceptowane polecenie Stop może zwrócić
status runu `cancelled` i jednocześnie stan solvera `awaiting_command`.
Dla `failed-external` taki stan wymaga zgodnego identyfikatora runu i czasu
rozpoczęcia w obu widokach API, jawnych zer w `run.solver_steps` oraz
`run.solver_time` i potwierdzenia anulowania w trwałym katalogu. Pole
`total_steps` opisuje planowaną liczbę zadań. Weryfikacja nadal obejmuje
receipt błędu, zwolniony lease, brak aktywnych rezerwacji i pustą kolejkę.

Jeżeli działająca grupa pochodzi z pomyślnego `resume-volume`, podaj
`--runtime-phase resume` oraz jego UUID w zachowanym dla zgodności argumencie
`--iteration-attempt`. Domyślna faza to `iteration`. Plan i journal przypinają
wybraną fazę razem z dokładnym receiptem; nie można podstawić receiptu innej
kontynuacji lub instancji kontenera.

Dla nieudanego zewnętrznego przygotowania bezpośrednio po pierwszym
udanym starcie DEV użyj `--runtime-phase initial-development` oraz
`--preparation-kind failed-external`. Podaj ten sam pełny identyfikator
operacji development w `--attempt` i `--iteration-attempt`. Kontroler
ponownie odczyta terminal development i sprawdzi pierwotne identyfikatory
obu usług, czas startu backendu, cgroup, obraz, źródła i konfigurację.
Ta ścieżka wymaga zachowania pierwotnej instancji backendu. Najpierw
sprawdź plan bez `--apply`. Wykonanie wymaga zgodnego SHA-256 planu.
Po potwierdzonym zatrzymaniu użyj `recreate-volume --fresh-state`
z tym samym identyfikatorem development, skrótem konfiguracji, katalogiem
źródeł i portem. Zachowaj archiwum oraz dane anulowanej sesji.

Gdy grupa ma już wcześniejszy rekord recovery, domyślnie podgląd odmawia
kolejnego drain. `--previous-recovery-sha256 <sha-surowego-rekordu>` pozwala
zakwalifikować rotację wyłącznie po weryfikacji jego niezmiennego terminalu
i trwałego archiwum. Plan przypina wcześniejsze dowody; historia nadal
zabrania ponowienia poprzedniego request ID i wznowienia jego state root.
Rekord v2 wymaga aktualnego kontrolera, który sprawdza tę historię. Przykład
podglądu:

```powershell
python -B <repo>\scripts\docker_dev.py --repo-root <repo> recover-cancelled-activation `
  --attempt <development-attempt> --iteration-attempt <iteration-attempt> `
  --activation-attempt <activation-attempt> --config-sha256 <config-sha256> `
  --source-root <repo> --port <port> --preparation-kind in-process-fdm
```

Po sprawdzeniu zwróconego planu zastosuj go tylko z dokładnym SHA planu z podglądu:

```powershell
python -B <repo>\scripts\docker_dev.py --repo-root <repo> recover-cancelled-activation `
  --attempt <development-attempt> --iteration-attempt <iteration-attempt> `
  --activation-attempt <activation-attempt> --config-sha256 <config-sha256> `
  --source-root <repo> --port <port> --preparation-kind in-process-fdm `
  --apply --expected-plan-sha256 <plan-sha256>
```

Odzyskanie zatrzymuje i uwierzytelnia drain tylko przypiętego backendu, zachowując
SessionStore, historię, frontend i wszystkie wolumeny. Następny konsument może
utworzyć archiwum i świeży runtime przez istniejącą ścieżkę recovery. To jest
recreate z zachowanym archiwum, nie wznowienie tego samego runu ani podstawienie
CPU za żądany GPU. Niezgodny CAS, zmieniona instancja, otwarta bramka albo
jakikolwiek owner kończy podgląd błędem bez wykonania stopu.

Wariant `in-process-fdm` wysyła do przypiętego backendu pojedynczy `SIGTERM`
poleceniem `docker kill --signal=TERM <backend-id>` i obserwuje zatrzymanie do
120 sekund. Po upływie terminu zachowuje journal i zasoby; nie eskaluje sygnału
ani nie wysyła go ponownie przy wznowieniu.

### Anulowanie nieudanej próby przed startem workera

Jeżeli natywny owner ma stan `Failed`, oba jego procesy potomne zakończyły się,
a rezerwacja solvera pozostała `Committed` z bramką `Pending`, nie usuwaj
rezerwacji ani pliku ownera ręcznie. Operator może użyć natywnego polecenia:

```text
fullmag-runtime-service --cancel-failed-no-spawn --config <absolute-config.json> --request <absolute-request.json>
```

Polecenie jest przeznaczone do kontrolowanego odzyskania po awarii, nie do
zwykłego uruchamiania symulacji. Żądanie
`runtime_service_failed_no_spawn_cancellation.v1` przypina SHA-256 konfiguracji,
surowych bajtów ownera, kanonicznego claimu, lokalnego lease i rezerwacji oraz
pełną tożsamość ownera i rezerwacji. Należy użyć konfiguracji nieudanej generacji.
Operację wykonuje się wewnątrz backendu właściwej grupy, po potwierdzeniu braku
aktywnego workera; nie inicjalizuje ona nowej generacji runtime.

Pod blokadami startup, launch i istniejącego ownera polecenie sprawdza terminalne procesy potomne,
brak zdarzenia `Started`, brak worker exit receipt i brak innych aktywnych
rezerwacji hosta. Następnie używa kanonicznego Stop, reconciliacji i dowodu
`WorkerNoSpawn`, zachowując historię. Wynik wymaga zadania `Cancelled`, lokalnego
lease `Released` i rezerwacji `Released` z zamkniętą bramką oraz trwałym dowodem.
Dokładnie przypięte częściowe zakończenie można dokończyć tym samym żądaniem;
`Consumed`, nieznany owner i niezgodna tożsamość są odrzucane. Nie jest to
reset, ponowienie Solve ani automatyczne odtworzenie zaakceptowanego skryptu.
Implementacja i regresje źródłowe nie zastępują testu tej operacji w Dockerze.

Zarządzany wrapper dla działającego diagnostycznego backendu:

```text
just docker-dev-cancel-failed-no-spawn <source_root> <backend_id> <image_id> <process_receipt_sha256> <request.json> <request_sha256> false
```

Ostatni argument `false` wykonuje podgląd. `true` wywołuje istniejący operator
natywny dokładnie raz, wewnątrz przypiętego backendu i pod lease operacji grupy.
Wrapper wymaga prywatnego ledgeru DEV, aktualnych immutable development/Compose
receiptów oraz identycznych pinów native. Publikuje trwały wynik natywny przed
oddaniem odpowiedzi i osobny record `fullmag.docker-no-spawn-cancellation.v1`
z referencją `no-spawn-cancellation/current.json`. Niepewne zakończenie zachowuje
lease operacji do inspekcji; nie jest zgodą na ponowienie.

Wrapper przygotowuje image-owned środowisko CPU CUDA ABI tak samo jak
entrypoint i sprawdza zależności loadera przed przyjęciem operacji oraz przed
wywołaniem native. Historyczny błąd tego wrappera, w którym loader odmówił
załadowania `libcuda.so.1`, ma wąską ścieżkę technicznego zakończenia operacji:
do recepty po argumencie `apply` przekazuje się attempt i SHA niepewnego
receiptu. Wymaga ona rozpoznanej wersji wykonawcy, dokładnego błędu loadera,
niezmienionych danych runu i niewykorzystanej bramki pod istniejącymi lockami.
Zachowuje oryginalny receipt oraz żądanie; tylko pierwotny helper zwalnia swój
lease po publikacji terminala technicznego. Nie rozlicza zadania ani native
zasobów i nie obejmuje innych niepewnych zakończeń operatora.

Po potwierdzonej cancellation, dla profilu Linux z zachowanym niepustym store,
`docker-dev-stop-failed` ma osobną ścieżkę
`native-runtime-supervision-linux-retained`. Sprawdza natywny wynik, wszystkie
lease/rezerwacje, pełny bounded inventory runów, immutable CAS i runy manualne
bez release/claim. Zatrzymuje wyłącznie przypiętą prywatną parę usług; zachowuje
owner `Failed` oraz receipt `shutdown_unknown`, nie przedstawia ich jako drain.
Recreate ponownie sprawdza ten sam dowód i zachowuje state/user-data. Poprzednia
ścieżka Windows i klasyfikator API exit-101 mają niezmienione warunki.

Przy braku aktualnej próbki compute-node przed spawnem scheduler zachowuje
typ `ComputeNodeSampleNotCurrent` i szczegółową przyczynę. Po ograniczonym retry
oddaje sterowanie pętli jako `WorkerLaunchDeferred`, zwalniając tylko slot
supervisora. Claim, Start, lease i niewykorzystany permit pozostają bez zmian;
drain i cancellation mogą być obsługiwane. Nieaktualna próbka nadal blokuje
spawn; błędy konfiguracji, ownera i uszkodzonego rekordu pozostają fatalne.

### Kontrolowane odtworzenie terminalnego failed run

Jeżeli własny backend zakończył się terminalnym błędem, a jego usługi są
zatrzymane i wszystkie należące do niego rezerwacje native zostały zwolnione,
można użyć wyłącznie wolumenowej trasy z dokładnym pinem próby i konfiguracji.
`docker-dev-recreate --direct-development` jest wycofane i bieżący launcher
odrzuca tę trasę. `docker-dev-resume` służy do wznowienia potwierdzonej,
zatrzymanej próby; `docker-dev-recreate-volume` służy do odtworzenia usług przy
zmianie obrazu lub mountów. Obie komendy wymagają tego samego zarejestrowanego
checkoutu, exact config SHA i portu:

```powershell
just docker-dev-resume `
  $attempt $configSha256 $source 3197 false
just docker-dev-recreate-volume `
  $attempt $configSha256 $source 3197 false
```

Resume zachowuje istniejące usługi i wolumeny; `restart_backend=true` można
ustawić tylko dla zatrzymanego, dokładnie przypiętego backendu. Recreate-volume
zachowuje stabilny `BuildControl.volume`, shared package namespace i dane sesji;
nie tworzy nowego prywatnego volume dla toolchaina/profilu. `fresh_state=true`
tworzy nowy root sesji wyłącznie w zwykłej, jawnie wybranej recreacji. Żadna z tych komend nie uruchamia osobnego `up`, kontenera budującego,
startupowego POST ani Solve.

Ta ścieżka nie jest recovery nieznanego ownera. Nie używaj jej dla aktywnego
runu, niepotwierdzonego zatrzymania, obcej grupy ani niewolnych rezerwacji.
Nie dodawaj `--recover-idle-failure`, `--assembly-receipt` ani skryptu startowego;
nie resetuje ownera, nie usuwa cache i nie tworzy nowej grupy. W razie błędu
tożsamości, CAS, provenance lub storage pozostaje fail-closed, z zachowanym
receiptem i diagnostyką. Stara recepta hostowego receipt DEV pozostaje ścieżką
odrzuconą, a nie instrukcją kompatybilności.

### Dokończenie przerwanego fresh-state archiwum

Jeśli dokładnie przypięta operacja `recreate-services` zakończyła się stanem
`outcome-unknown-resources-retained` przed archiwizacją, ale jej pierwotny helper
nadal utrzymuje `/control/active`, użyj dedykowanej kontynuacji. Nie ponawia ona
`docker stop`, `docker rm` ani Solve. Wymaga bieżącego procesu hostowego bez
pierwotnego writera, potwierdzonego `READY`/`LOGGED` oryginalnego helpera,
pełnego ID kontenera, obrazu helpera i ID silnika Docker. Weryfikuje także
kanoniczny fence anulowania oraz historyczny snapshot pary usług; backend musi
być zatrzymany z kodem 0. Snapshot frontendu może pochodzić sprzed jego
zatrzymania i nie jest traktowany jako dowód jego kodu wyjścia.

Najpierw uruchom preview bez `apply`; wypisany SHA jest wymagany przy apply:

```powershell
just docker-dev-resume-interrupted-fresh-archive `
  $priorAttempt $configSha256 $source $recreationAttempt `
  $unknownReceiptSha256 $helperContainerId $helperImage $engineId

just docker-dev-resume-interrupted-fresh-archive `
  $priorAttempt $configSha256 $source $recreationAttempt `
  $unknownReceiptSha256 $helperContainerId $helperImage $engineId `
  $planSha256 true
```

Kontynuacja zachowuje bajty pierwotnego niepewnego receipt w niemutowalnym
sidecarze, publikuje intent przed ruchem danych i korzysta z istniejącego
archiwizatora runtime. Końcowe `receipt.json`, `current.json`, `verified.json`
i `terminal.json` muszą zawierać identyczny succeeded receipt; terminal jest
publikowany jako ostatni, aby pierwotny helper sam zwolnił marker aktywności.
Po publikacji kontynuacja wykonuje odłączony readback i przypina archiwum do
fence anulowania. Nie uruchamia usług ani nowej sesji. Jeśli obserwacja helpera,
CAS, kontenerów lub inode zmieni się względem preview, niczego nie usuwa i
kończy się błędem do ponownego inventory/review.

### Logi i gotowość

Docker Desktop pokazuje kompilację i późniejszy start API w logu tej samej
usługi `backend`. Można również znaleźć jej ID i śledzić stdout/stderr:

```powershell
docker ps --filter "label=com.docker.compose.project=<compose-project>"
docker logs -f <backend-container-id>
```

Faza budowania nie oznacza gotowości do symulacji. Po udanym Make wrapper
sprawdza artefakty i provenance, a następnie uruchamia istniejący nadzór API
oraz native runtime. Błąd buildu zachowuje log i receipt; nie uruchamia API
z częściowo opublikowanym pakietem. Home może być dostępny podczas budowania.
Stan `ready` wymaga rzeczywistego health/readiness, nie samego otwartego portu.

### Debugger frontendu DEV

Frontend DEV domyślnie włącza Node Inspector, a jego adres zapisuje w logu
kontenera. Debugger nasłuchuje wyłącznie na loopback wewnątrz frontendu; Compose
nie publikuje dodatkowego portu na Windows. Uruchomienie Next.js nie czeka na
podłączenie debuggera. HMR działa również bez podłączonego klienta.

Inspector służy do diagnostyki serwera Node.js/Next.js: stosu wywołań, zmiennych,
CPU i pamięci. Klient debuggera musi mieć dostęp do wnętrza kontenera. Kod
działający w przeglądarce można niezależnie sprawdzać przez F12. Debugowanie
solverów Rust/CUDA jest osobną ścieżką. Obrazy i procesy release nie włączają
Inspectora. Kontrakt wymaga jeszcze potwierdzenia na uruchomionym obrazie DEV.

### Pierwszy start i następne restarty

Przy pierwszym starcie backend po buildzie czeka na wydanie hostowego certyfikatu
storage i potwierdzenie prób odczytu/zapisu. Dopiero potem uruchamia API. Dla live
dev certyfikat zawiera wąską delegację zaufanego buildera przypisaną do obrazu,
toolchaina i grupy. Przy późniejszym restarcie nadal sprawdzany jest nowy rzeczywisty
receipt/provenance i hash binarki; sam zapis zmiany kodu nie wymaga nowej zgody
hosta dla niezmienionego storage. Ścieżka release zachowuje dokładne hostowe piny.
Szczegóły i zakres delegacji określa ADR 0061; wdrożenie pozostaje **NOT VERIFIED**.

Przed pierwszym montowaniem nowego katalogu `/state` natywny launcher Windows
tworzy dokładnie `runs/docker-all/session-store/runtime-services` oraz wykonuje
rzeczywistą próbę zapisu i usunięcia pliku w końcowym katalogu. Odrzuca wpisy
istniejące i punkty reparse; nie przejmuje danych, nie wykonuje rekursywnego
`chown` ani migracji starego stanu. Dzięki temu Docker nie tworzy tych katalogów
jako `root:root` `0755`, a UID usługi może utworzyć `WRITER.lock`. Są to katalogi
danych runtime sesji na Windows; cache, staging, pakiet i logi buildu nadal
pozostają w nazwanych wolumenach Docker.

## Skrypt symulacji jako parametr startu

Trzeci argument recepty `just docker-dev` wybiera plik w tym samym checkoutcie:

```powershell
just docker-dev "$source" 3197 "examples/fem_relax_gpu_smoke.py"
# Bez just:
python -B "$main\scripts\docker_dev.py" --repo-root $main up --source-root $source --port 3197 --script "examples/fem_relax_gpu_smoke.py"
```

Ścieżka względna jest rozwiązywana względem `$source`. Absolutna ścieżka Windows
również musi należeć do tego checkoutu. Launcher zapisuje ścieżkę, hash treści
i request ID, a backend publikuje model jako aktywny w Workspace.

Zwykły skrypt uruchamia Solve automatycznie. `study.wait_for_solve(True)`
przygotowuje model i siatkę oraz czeka na Compute; przykładem jest
`examples/fem_de_smoke_numeric.py`. Restart backendu nie tworzy niejawnego
nowego polecenia Solve.

Typowane odrzucenie modelu przez API (`400`/`422`) zostawia API/runtime gotowe,
a polecenie startowe kończy błędem i zapisuje wynik `rejected` z provenance.
Po poprawnej atestacji i trwałym zapisaniu markera `started`, HTTP `409`,
błąd serwera lub utrata transportu oznaczają wynik aktywacji `unknown`.
API i native runtime pozostają nadzorowane; marker blokuje ponowny POST i Solve.
Stan skryptu oraz jego diagnostyka trafiają osobno do receipt procesu i logu.
Launcher nadal zgłasza nieudaną kwalifikację skryptu: gotowe API nie dowodzi
wykonania symulacji. Nie wolno usuwać markera ani powtarzać nieznanej aktywacji.

Niezgodność źródeł, provenance, polityki, tożsamości lub kontraktu odpowiedzi
pozostaje błędem startupu. Nie jest traktowana jako zwykłe odrzucenie modelu.

`examples/permalloy_layer_cofeb_rings_relax_300nm.py` pokazuje wąski,
źródłowo wsparty przypadek dwóch rozłącznych ciał: aktywną warstwę permalloy
oraz aktywny `top_ring`, dające odpowiednio swept `prism6` i odłączone `tet4`
z własnymi materiałami. Blok `bottom_ring` i jego konfiguracja są w bieżącym
skrypcie zakomentowane, więc dokument nie może opisywać dwóch aktywnych
CoFeB rings. Python `_disconnected_mixed_p1_pair` rozpoznaje tylko parę Box +
translated annulus, a `_validate_authored_mixed_p1_scope` wybiera dla niej
wariant dwóch materiałów; nie jest to bezwarunkowe ograniczenie liczby materiałów.
Planner `validate_mixed_p1_v2_execution_scope` utrzymuje dodatkowe bramki
strict/double, explicit FEM/CPU-or-GPU, dodatnią przerwę, body-owned P1 i brak
fallbacku. Source contract może więc opisać ten bounded case, lecz dokładny
GPU run, device identity, native operator, CPU/GPU parity i kwalifikacja
fizyczna nadal pozostają **NOT VERIFIED**. Sam planner lub source test nie jest
dowodem wykonania rings.

## Dane i wersje

Dokładne lokalizacje, etapy toolchain/aplikacja, procedura kontroli miejsca
i rzeczywiste granice automatycznego sprzątania:
[Docker DEV — budowanie, zapis danych i retencja](docker-build-storage-lifecycle.md).

| Dane | Trwałe miejsce |
| --- | --- |
| Źródła | Wybrany checkout Windows, readonly bind; frontend HMR |
| Toolchain, cache backendu, staging i logi | `private/backend` stabilnego `BuildControl.volume`; zależności obrazu w BuildKit |
| Manifesty, receipty, locks i provenance | Dotychczasowy root `BuildControl.volume`; nie Windows storage |
| Frontend cache i Next state | `private/frontend` tego samego volume; bez dostępu do rootu control/backendu/ledgeru |
| Control i ledger grupy | Root volume oraz `private/ledger`; nie są cache i nie podlegają rebuild wipe |
| Pakiet dev, Cargo registry/git i pnpm store | Project-scoped `fullmag-shared-*`; pakiet w dokładnym `groups/<unit_key>` |
| Sesje, modele, wyniki i logi symulacji | Fizyczny storage Windows, mount `/state` |
| Ustawienia, ostatnie projekty i historia grupy | `storage/user-data/<compose-project>/workspace.db`, mount `/user-data` |
| Przydziały CPU/RAM/GPU grupy | DEV `group-ledger-v1` w `private/ledger` pod `/host-ledger`; release i kwalifikacja zachowują `host-ledger-v1` |

### Otwieranie wyników z archiwum w WSL

Ustaw `FULLMAG_RESULTS_ARCHIVE_ROOT` w lokalnym `.env` głównego checkoutu na
katalog archiwum na zamontowanym udziale. Indeks `archived-results.json` w
`FULLMAG_PROJECT_STORAGE_ROOT` pozostaje lokalny. Na Linux/WSL z aktywnym
`systemd --user` standardowe `just docker-dev` uruchamia czytnik archiwum dla
wybranej grupy. Backend łączy się z nim przez lokalne gniazdo w `/user-data`.
Odczyt z udziału odbywa się bezpośrednio na hoście.

W liście **Results** w Control Room pozycje z TrueNAS pochodzą z metadanych
indeksu. Otwarcie pozycji pobiera jej archiwum i sprawdza jego SHA-256 oraz
manifest ukończonego wyniku. Dopiero wtedy powstaje katalog w
`storage/user-data/<compose-project>/archive-restores`, z którego Fullmag
otwiera wynik. Ponowne otwarcie korzysta ze zweryfikowanej kopii lokalnej.
Archiwizator wyników pomija `archive-restores` w danych grupy, ponieważ kopie
z tego katalogu mają już archiwum na udziale.

Po rozłączeniu udziału indeks nadal jest dostępny. Otwarcie wyniku bez kopii
lokalnej można ponowić po odzyskaniu montowania. `just worktree-close` kończy
usługę odtwarzania danej grupy. Przywrócone wyniki podlegają zasadom retencji
danych użytkownika.

### Granica zapisu i kontrola wzrostu danych technicznych

Launcher powinien tworzyć i przypinać do grupy dokładnie jeden prywatny named
volume: istniejący stabilnie nazwany `BuildControl.volume`. Jego root zachowuje
control/lock/namespace, bez wymaganego katalogu `control/`; `/build`, frontend
state i `/host-ledger` mapują na `private/backend`, `private/frontend` i
`private/ledger`. Mount frontendu obejmuje wyłącznie jego subpath, nigdy volume
root, backend cache ani ledger. Nazwa zależy od Compose project/worktree ID, a
nie od profilu, toolchaina, dependency hash lub attempt. Global shared
Cargo/pnpm/packages oraz image/BuildKit pozostają osobnymi zasobami.

BuildKit przechowuje warstwy obrazu i cache zależności na dysku danych Docker
Desktop. Named volumes przechowują workspace źródeł, logi, receipty i provenance;
compiler outputs `.fullmag-build` podlegają ADR 0076, a pakiety current/rollback
pozostają w shared package volume. Samo zatrzymanie
lub usunięcie kontenera nie powinno usuwać tych danych; ich usunięcie wymaga
jawnej operacji lifecycle dla dokładnej grupy, po sprawdzeniu aktywnych runów,
mountów, lease i możliwości rollbacku. `docker compose down --volumes`, globalny
prune oraz ręczne kasowanie katalogów nie są procedurą codziennego restartu.

Każdy nowy build używa klucza wejścia i istniejącego cache. Zastąpiony pakiet
można usunąć dopiero po trwałym zapisaniu nowego pakietu, receiptów rotacji i
dowodu, że żaden run, sesja, rollback ani proces go nie referuje. Współdzielone
cache zależności pozostają według własnej retencji; prywatne compiler outputs
nie są zachowywane po udanej publikacji. Automatyczna retencja technicznych
wolumenów, jej pomiar rozmiaru oraz bezpieczne odtworzenie pozostają
**NOT VERIFIED** w obecnym wariancie.

Backend nie udostępnia frontendowi host ledgeru, GPU ani accepted store.
Osobne grupy nie oznaczają osobnych fizycznych GPU. Zmiana generacji nadal
wymaga zgodnej polityki, rzeczywistego probe i zwolnionych rezerwacji;
`Tentative`, `Committed`, `Quarantined` albo niepotwierdzony owner blokują
przejęcie. Nie usuwamy historii rezerwacji ani nie uznajemy jej za aktywne
zadania, jeżeli zwolnienia mają zweryfikowane trwałe dowody.

`FULLMAG_RUNTIME_PACKAGE_ROOT` wskazuje zweryfikowany pakiet dla discovery
capabilities; nie wolno utożsamiać go ze storage sesji. Błąd, timeout i
utrata obserwacji zachowują fail-closed admission oraz dowody recovery.
Szczegóły: [ADR 0049](../adr/0049-native-runtime-owner-control.md),
[storage Windows](../adr/0059-docker-desktop-windows-session-storage.md) oraz
[accepted FEM GPU](../adr/0060-accepted-fem-gpu-docker-workspace.md).

### Retencja pakietów developerskich

Korekta z 20.10.2026 odracza automatyczną retencję z decyzji 17.10.2026:
start zachowuje bieżący pakiet i wszystkie historyczne rollbacki, raportując
`phase=retention state=deferred`. Pełne hashowanie starych kopii nie blokuje API.
Obowiązkowa walidacja aktualnego pakietu pozostaje. Każda nowa publikacja może
dodać pełny backup; obecnie brak limitu liczby kopii i osobnej udostępnionej
operacji konserwacyjnej. Istniejący preflight mierzy build/cache volume;
nie gwarantuje miejsca w osobnym package volume. Przed kolejnym buildem
należy ocenić również miejsce dla pakietów i rollbacków. Szczegóły:
[ADR 0061](../adr/0061-docker-development-build-and-runtime-container.md#korekta-20102026--retencja-poza-startem-api).

Zachowana w źródłach funkcja retencji wymaga blokady cache i trwałej,
zweryfikowanej publikacji nowego pakietu, lecz nie jest wywoływana przez start.
Jej kontrakt archiwum retired zachowuje tylko receipt i
rotację, bez kolejnych kopii pełnego build logu. Zostawia najwyżej 8 archiwów
i 64 MiB łącznego rozmiaru plików; zachowuje najnowsze według zapisanego
`retired_at_ns` (dla starszych wpisów kolejność wyznacza czas pliku manifestu).
Archiwa legacy z logiem są usuwane, jeśli przekraczają ten limit; log jest
sprawdzany hashem, gdy pozostaje w zachowanym archiwum. Nieznane, niespójne lub
używane dane pozostają z diagnostyką. Niepowodzenie sprzątania nie unieważnia
poprawnie opublikowanego pakietu. Limity tej funkcji nie są obecnie egzekwowane
przez ścieżkę startu; nie usunięto istniejących archiwów ani backupów.

Retencja nie obejmuje cache Cargo/CMake/CUDA, źródeł, sesji, projektów, wyników,
bazy grupy ani historii rezerwacji. Restart używający aktualnego pakietu nie
tworzy kolejnej kopii. Po zmianach źródeł kontrola miejsca na nowego kandydata
powinna zgłosić niedostatek w konkretnym cache przed kosztownym buildem, jeśli
rozmiar poprzedniego zweryfikowanego pakietu już wykazuje brak miejsca. Jest to
oszacowanie, nie gwarancja rozmiaru przyszłego buildu.

Automatyczna ścieżka wymaga regresji retencji oraz dowodu z działającego
kontenera; do ich uzyskania pozostaje **NOT VERIFIED**.

Wersje bibliotek deklaruje repozytorium:

- CUDA, CMake, MFEM, hypre, libCEED: `docker/fem-gpu/Dockerfile` i obrazowy
  `/opt/fullmag-deps/share/fullmag/dependency-versions.json`;
- Rust: `rust-toolchain.toml`, `Cargo.toml`, repozytoryjny `Cargo.lock`;
- Python: `packages/fullmag-py/pyproject.toml`;
- frontend: `apps/control-room/package.json`, repozytoryjny `pnpm-lock.yaml`.

Nie instaluj osobnego hostowego toolchaina ani nie zmieniaj bibliotek ręcznie
w działającym kontenerze. Profil dev korzysta z Cargo `backend-dev`; release
przygotowuje osobny, gotowy artefakt/obraz z zamrożonych wejść i własną
kwalifikacją. Release nie jest domyślnym sposobem codziennej edycji.

## Kontrolowane odzyskanie zasobów po awarii workera

Zwykły restart nie zwalnia rezerwacji, jeśli worker utracił trwały dowód
zakończenia. W takiej sytuacji operator może użyć jawnie przypiętej procedury
z [ADR 0062](../adr/0062-worker-orphan-namespace-teardown.md):

```sh
just docker-dev-recover-orphan PINS_JSON CONTAINER_ID COMPOSE_PROJECT DIAGNOSTICS_ROOT
```

`PINS_JSON` to uprzednio sprawdzony plik tożsamości runu, zadania, próby,
rezerwacji, lease, ownera, obrazu i współdzielonego ledgera. Nie jest to
szablon do wypełnienia przypadkowymi identyfikatorami. `CONTAINER_ID` musi
być pełnym identyfikatorem 64-znakowym; `COMPOSE_PROJECT` wskazuje dokładną
grupę checkoutu. `DIAGNOSTICS_ROOT` musi odpowiadać katalogowi
`/state/diagnostics` tego backendu na hoście. Narzędzie odrzuca inne mounty,
niezgodne digesty oraz aktywnych klientów współdzielonego ledgera.

Procedura wykonuje próby tylko do odczytu, przygotowuje natywny intent,
zatrzymuje dokładnie wskazany backend i potwierdza zakończenie jego prywatnej
przestrzeni procesów. Osobny, krótkotrwały serwis `backend-recovery` w tej
samej grupie nie uruchamia buildu, API ani solvera; nie ma sieci, GPU ani
publikowanych portów. Wyłącznie natywne CLI zapisuje dowód i zwalnia zasoby.
Historia runu i zużyty token startu pozostają; Solve nie jest ponawiany.

Pin `device_release` przed zatrzymaniem zawiera dokładny `resource_id`,
`mapping_sha256` i opcjonalny `gpu_uuid`, bez pola `mapping_detached`.
Nie poświadcza przyszłego odłączenia. Dopiero rzeczywista obserwacja
`exited` / PID 0 / `FinishedAt` prywatnego kontenera pozwala adapterowi
zapisać `mapping_detached: true` w manifeście i atestacji zakończenia.
Istniejące niezmienne piny starszej wersji z tym polem wolno odczytać
wyłącznie podczas replayu już zakończonego namespace i zachowanej atestacji;
nie uprawniają one do rozpoczęcia nowej procedury zatrzymania.

Jeśli administracyjne prepare nie powiodło się przed potwierdzeniem prepare
lub zatrzymaniem kontenera, po diagnozie operator może jawnie wznowić tę samą
próbę. Ostatni parametr recepty włącza wyłącznie tę ścieżkę:

```sh
just docker-dev-recover-orphan PINS_JSON CONTAINER_ID COMPOSE_PROJECT DIAGNOSTICS_ROOT true
```

Request i pins muszą pozostać identyczne. Nowe dowody prób trafiają do
`pre-stop-resume/<attempt-uuid>` obok wcześniejszych rekordów. Dla Windows
każdy kontener administracyjny uzyskuje świeży grant swojego namespace przez
pełne próby storage; nie przejmuje grantu poprzedniego kontenera. Brak dowodu
wyłącznego dostępu lub Failed ownera blokuje rotację. Procedura nie wykonuje
Solve ani nie usuwa zapisanej historii. Rzeczywista kwalifikacja tej ścieżki
pozostaje **NOT VERIFIED** do zakończenia testu na Dockerze.

Nie zmieniaj UUID requestu ani pliku pins przy ponowieniu po przerwaniu.
Wynik `unknown` wymaga uzgodnienia z zachowanymi dowodami; nie wolno usuwać
blokad ani wpisywać ręcznie stanu `stopped`. Po potwierdzonym odzyskaniu
stary run pozostaje archiwalny. Kolejny zwykły start powinien użyć nowego
run namespace, zachowując ustawienia grupy, cache, sesje i wyniki; wycofanie
starych kontenerów i sieci wymaga osobnej kontroli ich tożsamości i użycia.
Narzędzie odzyskiwania nie wykonuje tej operacji automatycznie.

Regresje kontraktu i adaptera nie zastępują wykonania tej procedury na żywo.
Kwalifikacja runtime pozostaje **NOT VERIFIED**, dopóki nie ma dowodu
zakończenia, zwolnienia dokładnej rezerwacji i poprawnego nowego startu.

## Lokalne testy CPU MPI dla MicroLaba

Z zarejestrowanego worktree w Linux/WSL, po przygotowaniu obrazu przez
`just docker-dev-toolchain`, wybierz wolny port swojej grupy. Przykład używa
portu 3279. Polecenia nie wysyłają zadań do Slurma.

```bash
just docker-dev "$PWD" 3279 "" disabled cpu-mpi
# Po zmianie schematu API odśwież klienta.
just docker-dev-codegen "$PWD"
just docker-dev-control-checks "$PWD" microlab-runner-contracts
just docker-dev-control-checks "$PWD" frontend-microlab-profile
```

Obraz narzędzi zawiera biblioteki podwójnej precyzji FFTW i FFTW MPI.
Profil `cpu-mpi` wymaga plików `fftw3.h`, `fftw3-mpi.h` oraz obu bibliotek.
Brak któregokolwiek składnika zatrzymuje kwalifikację. W pozostałych profilach
bez FFTW MPI dostępne są wymiana na siatce FDM i mechanika MPI. Rozproszony
krok LLG z demagnetyzacją FFT jest wówczas niedostępny.
W razie zmiany tych zależności zbuduj obraz narzędzi w tej samej grupie DEV.

W GitHub Actions profil `fdm-cpu-mpi` zadania `bootstrap` sprawdza obie
konfiguracje na jednym hoście bez GPU. Dla układu bez nagłówka MPI biblioteki
FFTW uruchamia cztery testy wymiany. Z kompletem bibliotek wymaga wszystkich
28 przypadków FDM. Test ten nie kwalifikuje sieci klastra ani obrazu DEV.

W profilu `cpu-mpi` przed kompilacją aplikacji uruchamiamy 83 testy.
Dwanaście porównuje modele przestrzenne FEM i FDM dla RK4 i RK45
na jednej i trzech rangach. Obejmują precesję analityczną, niejednorodne
materiały, demagnetyzację i odrzucenie uszkodzonego wejścia.
Szesnaście z nich sprawdza wykonanie Solve na 1, 2, 3, 4, 5, 6, 10 i 15
rangach FEM oraz FDM na jednym hoście. Liczba lokalnych rang może przekroczyć
liczbę rdzeni przydzielonych do testu. Czasy tych prób nie mierzą skalowania.
Sześć sprawdza własność sesji MPI. Dziewiętnaście obejmuje wymianę, rozwiązanie
Poissona i kroki RK4 oraz RK45 dla FEM. Pozostałe 28 dotyczy FDM, w tym
wymiany na granicach, kroków LLG, dalekiego pola i demagnetyzacji przez FFTW MPI.
Osobna konfiguracja CMake wybiera MFEM CPU z MPI i bez CUDA. Wczesny target FDM używa tych samych
źródeł i definicji CTest co pełny build, bez biblioteki CUDA FDM.

Kontrola przed publikacją pakietu wykonuje ponownie testy na docelowych
plikach wykonywalnych oraz dwa testy elastodynamiki FDM. Wymaga raportu CTest
dla każdego z 71 testów i zgodności wejść oraz plików wykonywalnych z etapem
przygotowania. Zwykły start DEV bez tego profilu nie uruchamia tej kontroli.

Weryfikacja z 30.12.2026 przeszła w próbie DEV
`8e4a28ffcdd84ea382463f6c34a9e844` dla źródeł roboczych. W logu
`phase=native-contract state=complete` poprzedza publikację pakietu.
Poprzednia próba z 29.12.2026 obejmowała 15 testów. Raport
`232e7ac254f1434f91decd1353509c2d` dotyczył źródeł o skrócie SHA-256
`31d350336eb352e9b2ba98fc49e7561694ca5a20314c042599265dd7a809e092`.
Raport powstał w prywatnym wolumenie poprzedniej grupy DEV. Do ponownej
weryfikacji służą powyższe polecenia.

Procesy MPI działają na jednym hoście. Wynik dotyczy obsługi sesji, wymiany
pól i energii w małych przypadkach porównawczych oraz obsługi błędów.
Testy operatorów obejmują krótkie trajektorie LLG. Do oceny komunikacji między
węzłami, transportu InfiniBand i produkcyjnego Solve potrzebne są osobne próby.
[Kontrakt planowania zasobów](../specs/microlab-remote-engine-v1.md#planowanie-jednego-obliczenia-cpu-na-dwóch-lub-trzech-węzłach)
pozostawia wysłanie zadania MPI wyłączone.

## Generowanie OpenAPI i klienta TypeScript

Dla codziennego developmentu użyj PowerShella albo Linux/WSL z wybranego checkoutu:

```powershell
just docker-dev-codegen "<wybrany-checkout>"
# Równoważna recepta:
just generate-api-openapi "<wybrany-checkout>"
```

Obie usługi tej grupy muszą już działać, a backend musi odpowiadać bieżącym
źródłom. Polecenie nie buduje i nie uruchamia nowych kontenerów: eksportuje
OpenAPI istniejącą binarką `backend`, a generatory uruchamia w `frontend`.
Staging jest efemeryczny w jego wolumenie development; sukces zapisuje receipt
pod `/opt/fullmag/control/backend/codegen/openapi-v2/`. Powtórzenie tych samych
wejść używa tego samego klucza receiptu. Do checkoutu wracają wyłącznie cztery
wersjonowane pliki API. Przed publikacją ponownie sprawdzane są źródła,
kontenery, obrazy i backing wolumenów.

Zmiana źródeł wymaga najpierw zwykłego restartu backendu tej grupy.

Codegen wiąże się z wejściami buildu backendu: wymaga zgodności commita,
`source_snapshot_sha256` i natywnej tożsamości źródeł z receiptem pakietu, a
nie pełnego `source_digest` drzewa. Snapshot wyklucza ścieżki nieużywane przez
runtime (`LIVE_RUNTIME_STATUS_EXCLUSIONS` i `LIVE_NON_RUNTIME_*` w
`docker/all-in-one/backend_source.py`: m.in. `docs/**`, `apps/control-room/**`,
`scripts/test_*`, `*.md`, `*.source-map.json`), a backend po samej zmianie
takich plików weryfikuje istniejący pakiet zamiast go przebudowywać. Pełny
skrót drzewa różniłby się wtedy trwale, choć binarka i OpenAPI są aktualne.
Na hoście WSL z Docker Desktop źródło bind mountu ma postać
`/run/desktop/mnt/host/wsl/docker-desktop-bind-mounts/<dystrybucja>/<sha256>`;
codegen potwierdza je przez ten sam inode aliasu
`/mnt/wsl/docker-desktop-bind-mounts/…` i wybranego checkoutu. Zapieczętowane (bez bitów zapisu) binarki pakietu współdzielonego
między grupami mogą mieć wiele hardlinków; ich zawartość jest sprawdzana
skrótem z receiptu. Opublikowane pliki zachowują poprzedni tryb (domyślnie
`0644`), aby usługa `frontend` mogła je czytać. Timeout
klienta Docker nie dowodzi zakończenia zdalnego procesu generatora; receipt
awarii zachowuje identyfikator stagingu i potrzebę uzgodnienia stanu zamiast
usuwać potencjalnie używane dane. `generate-api-openapi-legacy` zachowuje
odrębną trasę wyłącznie dla jawnych bramek release/CI. Nowa trasa ma regresje
źródeł; jej rzeczywiste wykonanie w usługach pozostaje **NOT VERIFIED** do
zakończenia odbioru runtime.

## Warunki odbioru

Nowy wariant wymaga rzeczywistego potwierdzenia:

1. Dwa stałe kontenery w grupie checkoutu; ten sam backend buduje i uruchamia API.
2. Jeden log backendu, ponowne użycie cache i kontrolowany restart ze stałym ID.
3. Widoczny Home, API pod adresem frontendu oraz HMR po edycji Windows.
4. Start `.py`: aktywny model, auto Solve i osobno `wait_for_solve`.
5. Trwałość bazy grupy, sesji i wyników po restarcie.
6. Rzeczywiste wykonanie CPU/GPU oraz poprawne artefakty; build nie wystarcza.
7. Izolacja dwóch grup i brak obejścia wspólnych rezerwacji sprzętu.

Wcześniejszy backend ze źródeł `4b3a89501c3ec8cd2bb2fc9aaba34ad1a0de7900`
zbudował się poprawnie; ten wynik nie kwalifikuje jeszcze nowego cyklu
jednego kontenera. Wcześniejsze próby przeglądarkowe i HMR dotyczą starej
orkiestracji. Wykonanie FEM GPU i pełnego wariantu rings, w tym odkomentowanej
geometrii `bottom_ring`, pozostaje **NOT VERIFIED**.
Wymagane CI/review/merge oraz dostępność prywatnego runnera managed FEM są
osobnymi bramkami. Szczegółowe dowody i ograniczenia trafiają do checkpointu
zadania w rozwiązanym storage, nie do rosnącej historii komend w tym przewodniku.

## Kolejność wdrożenia — stałe numery zadań

1. Zapisać uzgodnioną architekturę.
2. Zdefiniować w Compose dwa serwisy, źródła, storage, sieć i port.
3. Przygotować obraz narzędziowy.
4. Podłączyć wybór checkoutu/worktree i przygotowanie źródeł backendu.
5. Uruchomić kompilację backendu i opisać retencję compiler outputs.
6. Zbudować pełny backend: FDM/FEM, CPU/GPU.
7. Uruchomić frontend Next.js z montowanych źródeł.
8. Uruchomić oba kontenery w grupie checkoutu, z osobną siecią i portem.
9. Sprawdzić widoczny Home i komunikację UI–API.
10. Potwierdzić HMR po edycji pliku w Windows.
11. Potwierdzić cache-hit pakietu oraz kompilację i retencję według ADR 0076.
12. Sprawdzić parametr skryptu, aktywację modelu, wykonanie GPU i zapis wyników w Windows.
13. Uzupełnić instrukcję, przeprowadzić wymagane CI/review i scalić na `master`.

Aktualizacje postępu używają „Zadanie X/13”. Numery oznaczają etapy;
nie są deklaracją ukończenia. Zmiana z ADR 0061 wymaga ponownego sprawdzenia
cyklu start/restart, zanim wcześniejsze dowody zostaną do niego przypisane.

### Wznowienie samego frontendu po udanym starcie

`just docker-dev-resume <start-attempt> <config-sha256> <source-root> <port>` może wznowić zatrzymany frontend także wtedy, gdy historyczny start zakończył się `succeeded`. Launcher sprawdza dokładne incarnation ID, project, image, source i mounty obu usług oraz wymaga działającego backendu i zatrzymanego frontendu. Startuje wyłącznie frontend; nie zmienia historycznego receipt, nie restartuje backendu i nie powtarza aktywacji ani Solve. Ścieżkę odtworzono po błędzie V8 heap frontendu; wynik zapisywany jest jako nowa operacja `resume`.

### Zatrzymanie diagnostyki po bezpośredniej awarii bootstrapu

`scripts/docker_dev.py stop-bootstrap-volume` obsługuje dwa rozłączne źródła
dowodów: istniejący `--resume-attempt` albo parę
`--development-terminal-sha256` i `--process-receipt-sha256` dla bezpośredniego
startu `development`. Pozostałe wymagane argumenty to `--repo-root`, `--source-root`,
`--attempt`, `--config-sha256` i `--port`. `--repo-root` jest argumentem globalnym,
umieszczanym przed nazwą polecenia. Parametry muszą pochodzić z konkretnej
zachowanej próby, nie z bieżących ustawień innej grupy.

Bezpośredni wariant wymaga stanu `failed-confirmed`, oryginalnych plików
`process-failure.json` i `readiness-failure.json`, zgodności pierwszego z żywym
receiptem procesu oraz koperty błędu rzeczywistego producenta. Zachowuje pełne
kontrole startup fence, PID, cgroup, image, source, inkarnacji API, braku sesji
i procesów historycznego ownera oraz konsumentów grupy/wolumenu pod blokadą.
Opcjonalne `--stop-frontend` jest dostępne tylko dla tego wariantu i po
potwierdzonym stopie backendu zatrzymuje dokładnie przypięty frontend tej grupy.
Nie usuwa kontenerów ani danych. Brak potwierdzenia zatrzymania pozostawia
wynik nieznany; operator nie powinien ponawiać sygnału na podstawie timeoutu.

Wariant bezpośredni zapisuje receipt `fullmag.docker-bootstrap-api-stop.v2`
z jawnym `failure_origin`; wariant resume zachowuje v1. Historyczny owner Ready,
sesje i lease pozostają zachowane, a native execution pozostaje `unknown`.
Zatrzymanie diagnostycznego API nie stanowi dowodu native drain i nie uprawnia
do archiwizacji namespace wymagającej rzeczywistego stanu Drained.

Po przerwaniu WSL stary proces może nadal mieć w pliku `OWNER.json` stan
`ready`. Jeśli wznowienie tej samej wersji zakończyło się odmową połączenia
Linuksa (errno 111), `stop-bootstrap-volume` sprawdza poprzedni udany start,
oba identyfikatory kontenerów, wersję programu i skrót źródeł. Rozpoznaje
wyłącznie błąd zapisany przez tę samą próbę wznowienia. Wymaga braku otwartej
sesji i potwierdzenia, że jedyną usługą aplikacji w kontenerze jest zablokowane
API. Numer dawnego procesu może należeć do wątku API. Kontrola sprawdza wtedy
jego grupę wątków w `/proc`, w tym przynależność do dokładnie tego API.

Po potwierdzonym zatrzymaniu obu usług można przekazać
`--bootstrap-stop-reference` do `docker_prepare_container_recovery.py`.
Dla pustego magazynu w tym wariancie pomija się listy zadań. Próba wymaga
pustego wykazu uruchomień i kontroli magazynu przez silnik w protokole v1.
Dla zachowanych zadań zakończonych nadal obowiązują pełne dowody v3.
Sam błąd połączenia nie upoważnia do wznowienia obliczeń ani usunięcia blokad.

Dla zakończonych przebiegów V3 launcher weryfikuje sumy dużych stanów i pól
strumieniowo. Obowiązują osobne limity dla wejść i wyników opisane w
[ADR 0061](../adr/0061-docker-development-build-and-runtime-container.md).
Nie zmieniaj katalogów ani skrótów, aby zmieścić się w limicie.

Jeśli obcy kontener zniknie podczas kontroli montowań, launcher wymaga
potwierdzenia nieobecności jego pełnego identyfikatora przez Docker.
Następnie pobiera aktualny spis i ponownie weryfikuje nowe lub zmienione
kontenery. Błąd uprawnień, ponowne pojawienie się znikającego kontenera
podczas sprawdzania aliasu lub niestabilna lista przerywają procedurę.
Niepełna odpowiedź zbiorcza z `docker inspect` nie stanowi dowodu izolacji.

Wąski wariant recovery z historycznym ownerem dopuszcza osobny dowód
`fullmag.docker-bootstrap-historical-namespace-absence.v1`. Dotyczy sytuacji,
gdy zachowany `OWNER.host` wskazuje wcześniejszy, usunięty kontener tej samej
grupy, a obecny backend zatrzymano przez przypięty diagnostic bootstrap stop.
Dowód wiąże obecne bajty OWNER/process z archiwalnym inspect, buildem i jawnym
łańcuchem udanych rekreacji; ponownie sprawdza nieobecność dokładnych starych
kontenerów oraz brak ponownego użycia historycznego hostname w całym silniku.
Nie odtwarza brakującej historycznej obserwacji procesu i nie deklaruje drain.
Zwykły recovery nadal wymaga zgodności hosta właściciela.

Dowód powstaje przez `prepare_historical_namespace_absence` i jest publikowany
niezmiennie w operacji BuildControl. `stop-bootstrap-frontend-volume` wymaga
wtedy jawnej pary `--historical-namespace-proof <control-relative-path>` oraz
`--historical-namespace-proof-sha256 <raw-sha256>`; preview i apply wiążą ten
sam dowód i ponawiają kontrole nieobecności. Archiwizacja nadal wymaga pełnego
terminalnego accepted store, przypiętego proof i operator authorization.
Sesje, Zarr, historyczne metadane i lease pozostają zachowane. Ten wyjątek nie
uprawnia do kasowania rekordów ownera ani do uznania Unknown za terminalny run.

Inwentarz historii aktywacji traktuje `bootstrap-namespace-proof` i
`bootstrap-container-proof` jako znane, konserwatywne źródła pinów. Ich
odwołania do aktywacji nadal blokują archiwizację; nie należą do wykluczonych
danych technicznych. Nieznany root control nadal powoduje odmowę kwalifikacji.

### Przywrócenie tej samej sesji po błędzie puli adresów

Przy odtwarzaniu kontenerów `recreate-volume --recovery-authorization`
przenosi podsieć z potwierdzonego dokumentu Compose. Kontroler sprawdza,
czy inna sieć Dockera nie zajęła tego zakresu. Pierwszą kontrolę wykonuje
przed usunięciem kontenerów. Druga następuje przy starcie usług.
Starszy dokument bez jawnej podsieci zachowuje dotychczasowe ustawienia.

Jeśli poprzednia wersja Compose usunęła pustą sieć grupy i wyczerpała pulę
przy próbie utworzenia nowej, najpierw sprawdź zapis nieudanego startu.
Do `docker_volume_network_failure_reconcile.py` podaj identyfikator żądania
`--container-recovery-id` wraz z pełnymi wartościami `--source-root`,
`--attempt`, `--receipt-sha256`, `--compose-sha256` i `--engine-id`.
Te dwa skróty dotyczą oryginalnych bajtów plików nieudanej próby.
Bez `--apply` polecenie sprawdza dowody. Opcja `--apply` potwierdza
wyłącznie niepowodzenie. Kontroler zachowuje ostatnie udane uruchomienie,
dokumenty właściciela, metadane procesów, sesje i wyniki.

Aby wznowić tę samą operację, użyj pierwotnego `recreate-volume` z
tym samym wskazaniem `--recovery-authorization` i dodaj
`--recovery-network-failure-attempt` z identyfikatorem nieudanej próby
oraz `--recovery-network-failure-sha256` z SHA-256 jej potwierdzonego
`terminal.json`. Wymagane są dowody usunięcia pustej sieci przez Compose,
braku obu starych kontenerów i bieżącej nieobecności sieci.
Zmiana silnika, katalogu danych, żądania lub dowodu przerywa operację.
Wznowienie korzysta z istniejącego zapisu usunięcia kontenerów i nie
ponawia tej czynności.

### Przygotowana, nieopublikowana awaria tworzenia sieci

`scripts/docker_volume_network_failure_reconcile.py` może wznowić kompletny
zestaw `reconciliation/{prepared,result,network-failure-proof}.json`, jeśli
poprzednia próba zatrzymała się przed CAS. Wymaga pary
`--resume-prepared-sha256 <sha256>` i `--recovery-id <32 lowercase hex>` obok
dotychczasowych pinów `--source-root`, `--attempt`, `--receipt-sha256`,
`--compose-sha256` oraz `--engine-id`. Bez `--apply` wykonuje tylko kwalifikację.

Oryginalny receipt i jego archiwum muszą pozostać identyczne. Obecność blokady
CAS, terminalu lub wskaźników current/verified powoduje odmowę. Nowa operacja
sprawdza pełne powiązanie wcześniejszego przygotowania, proof, result i helpera,
a następnie wykonuje dwie obserwacje i trzecią bezpośrednio przed CAS, zachowując
zakres group-local: logicznych konsumentów własnego projektu i wolumenu oraz
bezpośrednich bindów, bez fizycznej analizy cudzych checkoutów Windows/WSL.
Świeże dowody trafiają
do `reconciliation/recoveries/<recovery-id>/`; stare pliki pozostają zachowane.
CAS ponownie sprawdza ich hashe. Wynik wiąże nowy identyfikator z poprzednim
SHA przygotowania. Wyłącznie oryginalny helper zwalnia active po terminalu.
Dawne równoległe obserwacje fizycznych cudzych checkoutów nie są częścią
tego kontraktu group-local; nie są wymagane do tej failure-only publikacji.
Ścieżka nie obsługuje częściowo opublikowanej transakcji i nie publikuje
historycznego proof jako świeżego dowodu. Wariant nie łączy się z
`--recover-absent-helper`: przygotowana generacja nadal wymaga oryginalnego
żywego helpera. Nowe pliki i terminal są publikowane pod wspólnymi blokadami
transakcji, z ponownym sprawdzeniem hashy starej generacji przed zapisem.
Testy źródłowe nie zastępują
potwierdzenia konkretnej operacji na silniku Docker.

### Pusty bootstrap po SIGABRT API, bez native ownera

`stop-empty-api-abort-volume` obsługuje jawnie wybraną próbę development, która
zbudowała i opublikowała pakiet, ale API zakończyło start przez SIGABRT (-6)
przed powstaniem ownera i jakiegokolwiek runu. Wymaga `--attempt`,
`--config-sha256`, `--source-root` i `--port`; `--preview` zapisuje plan bez
zatrzymania, a `--apply --expected-plan-sha256 <sha256>` ponownie sprawdza
ten sam plan pod blokadą operacji i zatrzymuje dokładnie przypiętą parę.

Dowód obejmuje oba puste namespace runtime-services, pusty runs, brak API PID
i otwartego portu, wyłącznie init i supervisor w backendzie, brak aktywacji,
zwolnione rezerwacje i lease, zgodność publication/config oraz pełne tożsamości
i czasy startu usług. Obecność dodatkowego konsumenta projektu lub control
volume blokuje operację. Odczyty nie analizują fizycznie cudzych checkoutów.

Po stopie backend ma exit 1, frontend exit 0, a process-tree zachowuje
`shutdown_unknown`, przyczynę API -6 i brak ownera. Receipt potwierdza ten
rzeczywisty stan; nie deklaruje drain. Oddzielna para
`recreate-volume --fresh-state --empty-api-abort-stop <stop-attempt>
--empty-api-abort-stop-sha256 <raw-terminal-sha256>` dopuszcza wyłącznie
archiwizację tego pustego bootstrapu. Konsument przed operacją i pod jej
blokadą porównuje raw receipty, plan, kontenery oraz ponowny odczyt pustego
namespace. Nie przywraca go jako retained runtime i zachowuje stare dane.

### Przekroczenie limitu startu schedulera przed pierwszym Ready

Nowa konfiguracja prywatnej grupy DEV na Linux/WSL
(`group-ledger-v1`, `linux-native-v1`) daje schedulerowi 180 s na start.
Klient sterujący czeka do 210 s na zakończenie `service-ensure`. Przy powolnym
zapisie pierwsza próbka zasobów może się zdezaktualizować w trakcie publikacji.
Dłuższy start pozwala ponowić pomiar. Nadal obowiązuje 30 s ważności próbki.
Istniejąca konfiguracja 60 s zachowuje swój limit przy ponownym uruchomieniu.
Pozostałe profile zachowują domyślne ustawienia.

W świeżej grupie DEV scheduler może zakończyć pierwszy start błędem
`global scheduler startup deadline exceeded before ready`. Gdy zostaje działające
diagnostyczne API, operator może zachować stan tej generacji i uruchomić nową.
Polecenia korzystają z kontrolera zawierającego tę procedurę. Parametry
`--source-root`, `--attempt`, `--config-sha256` i `--port` muszą wskazywać
ten sam checkout i pierwotną próbę development na każdym etapie.

1. Uruchom `stop-scheduler-timeout-volume --preview` z parametrami próby.
   Kontroler porównuje błąd gotowości z logiem konkretnego launchera, stan
   ownera i obu zakończonych procesów schedulera oraz ogrodzenie API. Sprawdza
   zapis opublikowanego pakietu, techniczne metadane pustego store, prywatny
   ledger grupy i odczyt tych samych danych z montowań tylko do odczytu.
   Jeśli klient wcześniej utracił możliwość obserwacji startu i w zapisie
   launchera pozostało `spawned`, kontroler dodatkowo wymaga zgodności PID
   usługi zgłoszonego w błędzie z PID usługi w zapisach launchera i ownera.
   Log musi potwierdzić końcowy błąd przed Ready oraz świeżość każdej
   próbki początkowej. Samo przekroczenie czasu obserwacji nie wystarcza.
2. Przekaż zwrócony SHA do `stop-scheduler-timeout-volume --apply
   --expected-plan-sha256 <sha>`. Po ponownej weryfikacji pod blokadą grupy
   tylko zidentyfikowane kontenery backend i frontend otrzymują żądanie
   łagodnego zatrzymania. Zachowaj `stop_attempt` oraz `stop_terminal_sha256`.
   Historyczny owner zachowuje stan `failed`, a process-tree zapisuje
   `shutdown_unknown`. W archiwum pozostaje dowód przekroczenia limitu. Gdy
   klient utraci odpowiedź po zatrzymaniu obu usług, wywołaj tę samą
   komendę z `--confirm-stopped <stop_attempt> --expected-plan-sha256 <sha>`.
   Oryginalny helper może wtedy domknąć swoją operację po ponownej weryfikacji
   obu zatrzymanych kontenerów i stanu na dysku. Potwierdzenie nie wysyła
   ponownie sygnału. Po zwolnieniu blokady ta sama komenda może odczytać
   zapisany wynik i zwrócić jego SHA, jeśli obie usługi nadal odpowiadają
   zatrzymanym inkarnacjom. Częściowy stop lub inny stan zachowuje blokadę.
3. Uruchom `recreate-volume --fresh-state --retire-only
   --scheduler-timeout-stop <stop_attempt>
   --scheduler-timeout-stop-sha256 <stop_terminal_sha256>`. Kontroler ponownie
   sprawdza dowody i tożsamość obu zatrzymanych usług. Archiwizuje dotychczasowe
   runtime-control i prywatny ledger w tym samym wolumenie. Zachowuje hostowy
   katalog próby i zwalnia grupę do zwykłego startu.
4. Uruchom wybrany checkout zwykłą receptą `docker-dev` z dotychczasowym
   dostępem do GPU, katalogiem wyjścia i wymaganym kontraktem natywnym.
   Pierwszy nowy skrypt można zlecić po potwierdzeniu `Ready`.

#### Przerwana publikacja cache przy kolejnym starcie

Jeśli po potwierdzonej archiwizacji następny start zakończy się błędem
`write_bytes (timeout=90s)` podczas publikacji `backend-cache.json` lub
rejestru cache, sprawdź zapis tej próby poleceniem
`confirm-retired-cache-timeout --preview`. Wskaż ten sam `--source-root`,
nowy `--attempt`, SHA-256 jego surowego `receipt.json` przez
`--receipt-sha256` i SHA-256 wcześniejszego surowego
`runtime-control-archive-terminal.json` przez `--archive-sha256`.
Czytnik wiąże opublikowany opis cache, poprzedni rejestr, archiwalną parę
kontenerów i pustą sieć. Potwierdza, że tworzenie usług jeszcze się nie
rozpoczęło, a pierwotny pomocnik nadal trzyma blokadę grupy. Jeśli Docker
zgłasza aktywne wywołanie w pomocniku, sprawdź to wywołanie. Po zakończeniu
okresowego healthchecka można ponowić preview z tymi samymi identyfikatorami.

Wariant `--apply --expected-plan-sha256 <sha>` zapisuje dowód oraz
terminal `failed-confirmed` dla tej próby. Przed zapisem ponownie porównuje
pliki, katalogi i tożsamość pomocnika. Pierwotny pomocnik zwalnia własną
blokadę. Historyczne wskaźniki i bajty rejestru cache pozostają dostępne do
odczytu. Po utracie odpowiedzi ponowienie tego samego polecenia sprawdza
utrwalony wynik. Kolejny start wykonaj zwykłą receptą wybranego checkoutu.

### Zachowane wyniki przed archiwizacją aktywacji

Kwalifikacja pojedynczego ukończonego runu rozpoznaje dwa istniejące układy:
`reversal-attempt-1` z targetem `main` oraz `relax-attempt-1` z targetem
`relax`. Nazwa katalogu musi zgadzać się z oboma receiptami storage i wpisem
etapu w `fullmag-run.json`; target musi zgadzać się z deklaracjami wyjść,
manifestem autosave i metadanymi Zarr. Dodatkowy katalog próby, brakujący
chunk lub niezgodna tożsamość nadal blokują operację. Walidator nie zmienia
nazw wyników ani ich zawartości. To rozszerzenie nie uchyla kontroli lease,
referencji control, aktualnej aktywacji i jej chronionego poprzednika.

### Archiwizacja odrzuconej aktywacji bez Run

`docker-dev-archive-activation` obsługuje jawny wariant `rejected-no-run-v1`:

```text
just docker-dev-archive-activation "<source-root>" "<activation-id>" false "" true
just docker-dev-archive-activation "<source-root>" "<activation-id>" true "<preview-plan-sha256>" true
```

Profil wymaga potwierdzonego API400/422, identycznych receipt/terminal,
niezmienionego źródła i pełnego eksportu oryginalnych rekordów obok pliku `.py`
na ext4 WSL (`fullmag.activation-rejection-provenance-export.v1`, kontrakt
`scripts/docker_activation_history.py::preserved_rejection`). Nie wolno
odtwarzać eksportu z oszacowanych danych. Brak Run/session/reconciliation,
brak wycofania poprzednika i kompletny skan SessionStore są wymagane.
Znaleziony request, jego hash, źródło, RunIntent, admission lub lease blokują
kwalifikację. Nie pomija się poddrzew wyników ani historii.

Dla tak zakwalifikowanego odrzucenia samo `activation/current.json` może być
historycznym wskaźnikiem: jego surowe bajty muszą być identyczne z terminalem
tego samego kandydata. Plan wiąże rodzaj kwalifikacji, identyfikator próby
oraz oba hashe; pointer pozostaje przypięty w guardach/CAS. Apply ponownie
kwalifikuje kandydata pod blokadą. `verified`, inne referencje recovery,
nieznany wynik i zmiana choćby formatu bajtów nadal blokują operację.
Pozostawiony pointer korzysta z istniejącego odczytu archiwalnego pod dawną
ścieżką; nie jest usuwany ani przestawiany na inny wynik.

Preview i apply zachowują istniejące blokady, source/consumer pins oraz
niezmienny digest planu. Apply przenosi dokładnie jeden rekord do `history-v1`
z zachowaniem wszystkich bajtów i odczytu pod dawnymi ścieżkami. Nie usuwa
rekordów, nie zwiększa limitu 64 i nie ponawia aktywacji ani Solve. Dla innych
stanów nadal obowiązują ich osobne kwalifikowane recepty.
