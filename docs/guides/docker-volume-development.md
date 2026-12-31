# Development Fullmaga z danymi builda w Dockerze

> Aktualizacja z 30 grudnia 2026 r. Dla Podmana i Dockera obowiązuje
> [procedura wycofania cache i zachowania control](shared-build-storage.md#retencja-i-zakończenie-pracy).
> [Raport P0–P4](../architecture/fullmag-dev-storage-progress.md) podaje zmierzone wartości i otwarte bramki.

Codzienny build używa grupy Compose wybranego checkoutu. Stały `backend`
kompiluje aplikację i uruchamia API oraz runtime; `frontend` obsługuje Next/HMR.
Obrazy zależności i helperów przygotowuje BuildKit w tym samym projekcie.
Nie powstaje trzecia usługa aplikacyjna ani hostowy katalog kompilacji.

Frontend ma limit **16 GiB RAM i 4 CPU**. Launcher Next oraz środowisko
narzędzi uruchamianych w usłudze frontend przypinają
`NODE_OPTIONS=--max-old-space-size=6144` (6 GiB starej generacji sterty V8
na proces). To górne limity, a nie rezerwacja pamięci. Budżet kontenera
pozostawia miejsce na Next, osobny proces lint/typecheck, pozostałe obszary
sterty i alokacje natywne. Launcher nie dziedziczy dowolnych flag Node z hosta.
Zmiana Compose lub helpera wymaga zarządzanego odtworzenia usług z aktualnym
obrazem; sam restart istniejącego kontenera nie zmienia jego limitów.
Odbiór wymaga `docker inspect` (Memory/NanoCpus), odczytu cgroup oraz
potwierdzenia limitu sterty i środowiska procesu Node.

## Uruchomienie

Użyj Pythona z Windows PowerShell albo Linux/WSL oraz silnika Docker Linux.
WSL wymaga włączonej integracji dystrybucji w Docker Desktop. Linux/WSL
używa lokalnego ext4/xfs/btrfs i bieżącego endpointu Docker; Windows zachowuje
NTFS/ReFS oraz context `desktop-linux`. Szczegóły:
[konfiguracja Linux/WSL](docker-setup-linux-wsl.md).
Najpierw skonfiguruj `.env` głównego checkoutu przez `scripts/setup_docker.py`.
Worktree korzysta z konfiguracji przez resolver; nie kopiuj do niego `.env`.
Przeczytaj skill `.agents/skills/fullmag-docker-build/SKILL.md`.

```powershell
$source = "<absolutny-zarejestrowany-checkout>"
Set-Location $source
just docker-dev
```

`just docker-dev` sam przygotowuje lub ponownie wykorzystuje zgodny toolchain
i obrazy helperów. Osobne `just docker-dev-toolchain` jest opcjonalne: pozwala
przygotować zależności wcześniej albo diagnozować ten etap bez startu aplikacji.
Nie kompiluje aplikacji; ta buduje się w stałym `backend`.

### Konsola interaktywna

`just fullmag master examples/model.py` uruchamia tryb GUI: zarządzana grupa
Compose buduje i uruchamia backend oraz frontend, a terminal pokazuje logi
budowania i obliczeń. Terminal pozostaje aktywny po zakończeniu obliczeń aż do
Ctrl+C. Jawny tryb GUI ma postać `just fullmag gui master examples/model.py`;
`just fullmag headless master examples/model.py` uruchamia tylko backend.

Selektorem źródeł może być `master` (główny zarejestrowany checkout), ścieżka
do zarejestrowanego checkoutu albo nazwa brancha. Dwuelementowa forma domyślna
korzysta też z domyślnego portu i `gpu_access=auto`. Aby ustawić port lub dostęp
do GPU (`auto`, `required`, `disabled`), użyj jawnego `gui` albo `headless`, np.:
`just fullmag gui master examples/model.py 3197 required`. Gdy podajesz tylko GPU,
przekaż pusty port: `just fullmag headless master examples/model.py "" disabled`.

Przykład dla warstwy z bimeronem i górnego walca:

```sh
just fullmag master examples/bimeron-cylinder-relax/relax.py
just fullmag headless master examples/bimeron-cylinder-relax/relax.py
```

Nowa konsola wymaga zatrzymanej grupy; aktywnej grupy nie przejmuje. Do ponownego
wykonania skryptu w świadomie pozostawionej działającej grupie służy dotychczasowe
`fullmag-dev-container`. Tryb headless wymaga skryptu uruchamiającego Solve;
`study.wait_for_solve(True)` zachowuje swoje oczekiwanie na osobne Compute.

Ctrl+C prosi o zatrzymanie dokładnie zaakceptowanego uruchomienia, a potem
łagodnie zatrzymuje tylko zweryfikowane kontenery tej grupy; wyniki i wolumeny
pozostają zachowane. Przy zmienionej tożsamości lub nieznanym wyniku mutacji
launcher zgłasza stan wymagający recovery zamiast wykonywać niepotwierdzone
sprzątanie.

`just docker-dev` obsługuje również grupę istniejącą dla wybranego checkoutu.
Działający backend z pasującymi wejściami jest używany ponownie. Zmiana źródeł
uruchamia kontrolowany restart bez aktywnych obliczeń; backend sprawdza istniejący
pakiet; cache-hit przechodzi do API bez kompilacji, a build po zmianie wejść może
wymagać pełnej kompilacji zgodnie z ADR 0076.
Zatrzymana grupa jest wznawiana z przypiętej konfiguracji. Domyślnie pozostaje
jej zapisany port; jawna zmiana portu wymaga odtworzenia konfiguracji.
Współdzielone zależności, pakiety current/rollback i dane użytkownika zachowują
własną retencję; prywatne compiler outputs podlegają ADR 0076. Nieznany wynik wcześniejszej
aktywacji lub obcy właściciel blokuje automatyczny restart; launcher nie kasuje
blokad i nie powtarza historycznego Solve. Kolejny skrypt jest aktywowany dopiero
w gotowej grupie przez tę samą ścieżkę co `docker-dev-script`.

Kreator zapisuje `FULLMAG_SOURCE_ROOT` i `FULLMAG_HTTP_PORT` do `.env` głównego
checkoutu. Domyślne źródła: jawny argument → zmienna procesu → bieżący worktree
→ `.env` → zapis konfiguratora → główny checkout. Port startu: jawny argument →
zmienna procesu → `.env` → zapis konfiguratora → `3197`. Zajęty port kończy start
błędem. Toolchain, obrazy pomocnicze i aplikacja stosują ten sam wybór źródeł.
Aktywacja kolejnego skryptu odczytuje rzeczywisty port działającej grupy, więc
nie wymaga ponownego podawania wcześniejszego nadpisania portu.

Migawka odczytuje checkout jednym przebiegiem. Git porównuje tylko rozmiar
i sekundy mtime (`core.checkStat=minimal`), bo indeks hosta nie może być
odświeżony przez readonly mount; treść wiąże SHA-256 każdego pliku. Digest pliku
o niezmienionym rozmiarze, `mtime` (ns) i trybie jest brany z cache poprzedniej
migawki (`/build/.fullmag-live-source/hash-cache.json`), więc ponowny start czyta
tylko zmienione pliki. Zapis pliku
w trakcie startu (edytor, formatter) nie kończy próby błędem: odczyt w capture
albo synchronizacja shadow wykrywa zmianę i wykonuje ponowne przechwycenie,
najwyżej trzy razy. Dopiero ciągłe zmiany przez wszystkie próby zatrzymują start.

Nowe, nieśledzone i nieignorowane pliki runtime (poza `docs/`, frontendem,
testami, katalogami administracyjnymi, plikami sekretów i plikami > 16 MiB)
trafiają do migawki automatycznie, więc nowy moduł kompiluje się bez `git add`.
Inne nieśledzone pliki można jawnie dodać do migawki:

```powershell
python -B scripts/docker_dev.py --repo-root $source up --source-root $source --port 3197 `
  --include-untracked apps/control-room/src/new-module.ts `
  --include-untracked examples/new-fixture.json
```

Każda opcja wskazuje dokładną ścieżkę względną do jednego regularnego pliku,
który w chwili przechwycenia zwraca `git ls-files --others --exclude-standard`.
Dozwolone są powtórzone opcje; globs, katalogi, ścieżki absolutne, traversal,
sekrety i pliki administracyjne są odrzucane. Pozostałe nieśledzone pliki spoza
reguły automatycznej nadal pozostają wykluczone. Lista z CLI jest zapisywana jako kanoniczne JSON w
środowisku backendu i wchodzi do digestu Compose; zmiana listy istniejącej grupy
przechodzi przez zarządzane odtworzenie z wymaganym bezpiecznym drainem. Brak
opcji przy uzgadnianiu istniejącej grupy zachowuje przypiętą listę; nowa grupa
bez opcji zaczyna z pustą listą. Jeżeli wybrany plik zostanie później dodany do
indeksu Git, capture akceptuje go jako już obecny w `files` i nie dubluje go w
`included_untracked`.
Programowe przekazanie `[]` jawnie czyści listę; hostowa zmienna środowiskowa
`FULLMAG_DEV_INCLUDE_UNTRACKED` nie ustala jej wartości.

Launcher Docker DEV odczytuje compute capability hosta przez `nvidia-smi`
i wybiera kanoniczną listę wykrytych celów rzeczywistych (np. `86-real` na hoście
jednorodnym lub `75-real;86-real` na hoście heterogenicznym). Używa jej do
budowania zależności CUDA, Hypre, PETSc i libCEED oraz kompilacji FEM, FDM i postprocessingu
w usłudze tej samej grupy. Cel jest zapisany w argumentach buildu obrazu zależności
i w `build.cuda_architectures` receiptu backendu.

Jeśli sonda hosta jest niedostępna lub chcesz świadomie zawęzić zestaw kart, ustaw
`FULLMAG_DEV_CUDA_ARCHITECTURES=86-real` (lub listę np. `75-real;86-real`) w procesie
lub głównym `.env`. Build odmawia kompilacji bez potwierdzonego celu albo przy celu
spoza wykrytych architektur hosta. Dotyczy to również kontenera uruchamianego bez dostępu
do GPU. Przenośna macierz CUDA pozostaje dostępna w receptach kwalifikacji i wydania.

Restart backendu po zmianie wyłącznie `docs/`, frontendu lub plików testowych
wykorzystuje istniejący pakiet: cache-hit porównuje `runtime_source_digest`
receiptu z plikami runtime świeżej migawki. Commit lub zmiana brancha nadal
wymaga przebudowy, bo commit jest wkompilowany w tożsamość binariów.

Port musi być wolny. Wybierz wolny port, jeśli inna instancja już działa.
`docker-dev-images` przygotowuje wyłącznie obrazy helperów; `docker-dev-build`
ma tę samą semantykę startu usług co `docker-dev`.

Receipt wypisuje projekt, nazwę wolumenu kontrolnego i identyfikator próby.
Konfiguracja JSON jest w `development/attempts/<attempt>/compose.json`,
a wynik w `terminal.json` w tym samym katalogu wolumenu. SHA konfiguracji to
SHA256 kanonicznego JSON (`docker_build_control.canonical`), nie pliku z newline.
Nie kopiuj tych plików do hostowego `storage/builds`.

Długa seria testów i przeliczeń w jednej grupie może zapisać maksymalnie
256 prób w katalogu `verification/attempts`. Każda próba ma osobny
`receipt.json` z polem `attempt_limit`. Limit obejmuje też próby
zakończone błędem. Po jego osiągnięciu kontroler odmawia kolejnego startu
i zachowuje wcześniejsze wyniki. Blokada grupy i rezerwa miejsca dla
weryfikacji pozostają bez zmian. Katalogi etapów `toolchain` i `iteration`
mają po 128 miejsc, a pozostałe etapy po 64.

## Wyniki obok skryptu

Po jawnej zgodzie na zapis wybranego podkatalogu ustaw w `.env` głównego
checkoutu `FULLMAG_SCRIPT_OUTPUT_DIRECTORY=examples` (albo inny istniejący
podkatalog źródeł). Backend dostaje osobny alias tylko tego katalogu.
Może technicznie zmieniać również inne jego pliki. Główny checkout nie może
zostać wybrany jako writable alias. Zmiana grantu wymaga odtworzenia usług;
`docker-dev` wybiera kontrolowaną ścieżkę odtworzenia i zachowuje wolumeny.

Na Linux/WSL launcher nadaje dostęp POSIX ACL wyłącznie do katalogów wewnątrz
jawnie wybranego podkatalogu. W rootless Podmanie obie usługi korzystają
z przestrzeni użytkowników silnika (`userns_mode: host`). Launcher sprawdza
to ustawienie i użytkownika `65532:65532` przed nadaniem uprawnień oraz
w końcowej konfiguracji Compose. Dodatkowe mapowanie, np. `keep-id`,
zmieniłoby użytkownika, któremu należy nadać dostęp. Launcher nadaje dostęp
hostowemu odpowiednikowi kontenerowego UID 65532. Nieznane lub nakładające się zakresy zatrzymują operację przed
zapisem uprawnień. Zachowuje dotychczasowe efektywne uprawnienia innych użytkowników i grup oraz właścicieli; pliki źródeł i wyników nie są przepisywane. Domyślne ACL zapewniają operatorowi dostęp do nowych wyników kontenera. Dowiązania, obca własność bez gotowego grantu, zagnieżdżone dane Git i przekroczenie limitu drzewa powodują odmowę przed startem usług. Nie jest to grant na cały checkout.

Przed przyjęciem skryptu backend sprawdza zapis i usunięcie własnego pliku kontrolnego w faktycznych katalogach wyjścia i scratch objętych aliasem. Błąd zwraca `docker_startup_output_mapping_invalid` przed publikacją placeholdera aktywacji i RunIntent; launcher rozpoznaje go jako odrzucenie, bez powtórnego POST. Ten punktowy test nie gwarantuje późniejszego zapisu po zmianie praw lub zapełnieniu dysku.

Skrypt `examples/model.py` używa domyślnie sąsiedniego `model.zarr`.
HDF5 zachowuje obecny kontener `model.results` z plikami `.h5`.
Jawna OutputStorage jest nadrzędna. Zapis sesji wskazuje `model.fms`,
a kolizja tworzy nową nazwę. Export nadal pobiera archiwum przez przeglądarkę.
Wyniki i sesje nie są danymi buildu. Pliki wynikowe bez wpisu w indeksie Git
nie zmieniają source identity; świadomie śledzone fixtures nadal są sprawdzane.

### Historyczna odmowa mapowania wyjścia bez przyjęcia wykonania

Starszy helper mógł zapisać `started`, mimo kompletnej odpowiedzi HTTP422
`docker_startup_output_mapping_required` albo `docker_startup_output_mapping_invalid`.
Nowy helper zapisuje dla tych konkretnych kodów terminal `rejected`; odczyt
terminalu nie wysyła ponownie POST. Błędy nieznane,409 i500 pozostają odrębne.

Historyczne rozstrzygnięcie korzysta wyłącznie z przypiętego requestu w control
volume i istniejącej blokady oryginalnej operacji. `docker_activation_preflight`
wymaga kompletnej końcowej odpowiedzi422 z receiptu kontrolera, zgodnych bajtów
autoryzacji/provenance, skryptu, obrazu i nieprzerwanej inkarnacji backendu.
Skan store/ledgera i bieżącej sesji jest kontrolą anomalii, a nie dowodem globalnej
bezczynności API. Przypadek przyjętego wykonania lub niepełnego logu jest odrzucany.

```text
just docker-dev-reconcile-activation <request-w-control-volume> <sha256-requestu> <source> <port> true
just docker-dev-reconcile-activation <ten-sam-request> <ten-sam-sha256> <source> <port> false
```

Pierwsza komenda wykonuje wyłącznie preview. Druga zachowuje oryginalny receipt
i started marker, utrwala prepared journal, publikuje marker `rejected`, a na
końcu terminal operacji. Oryginalny helper sam zwalnia `active`. Kontroler nie
restartuje usług, nie usuwa danych i nie ponawia aktywacji/Solve. Częściowy zapis
może przyjąć tylko oryginalne albo dokładnie przygotowane bajty; nieznany stan
obserwatora zachowuje jego blokadę i dokładną tożsamość w journal, zamiast
uruchamiać nowego startera. Replay kompletnego terminalu jest tylko odczytem.

Po naprawie konfiguracji nowa aktywacja jest osobnym żądaniem i ponownie podlega
zwykłym kontrolom sesji, źródeł, mountów oraz uprawnień do katalogu wyników.
Ta procedura nie przyznaje automatycznie prawa zapisu do `examples`.

## Iteracje i awarie

Przy uruchamianiu środowiska DEV launcher czeka do czterech godzin na
przygotowanie źródeł i start kompilacji. Po pierwszym wpisie o starcie
`install-cli-dev` w tej samej instancji backendu ma do czterech godzin na
odebranie pakietu. Kolejne odczyty tego samego wpisu nie wydłużają czasu.
Jawny limit i operacje odzyskiwania zachowują jeden wspólny budżet czasu.
Po przekroczeniu limitu launcher zachowuje usługi, wolumeny i dzierżawę.

### Przerwany nadzór podczas kompilacji na Linuxie

Gdy proces hosta został zakończony podczas kompilacji, a **obie** usługi
i pierwotny kontroler nadal działają, można obserwować tę samą próbę GUI.
Najpierw potwierdź utratę procesu hosta. Z logu kontrolera wymagane są oba
potwierdzenia `READY` oraz `LOGGED`. Stan próby musi wynosić `starting-services`.
Odrzucone są wcześniejsza publikacja pakietu, automatyczny Solve przy starcie,
zmiana instancji usług i inny projekt. Operacja obsługuje grupę z własnym
ledgerem i kontrolą poza migrowaną przestrzenią nazw.

```bash
python3 -B scripts/docker_dev.py --repo-root "$PWD" observe-pending-development \
  --source-root "$PWD" --port "$port" --attempt "$attempt" \
  --config-sha256 "$config_sha256" --receipt-sha256 "$receipt_sha256" \
  --helper-container-id "$helper_id"
```

Podaj SHA-256 kanonicznego renderu Compose oraz oryginalnych bajtów
`receipt.json` w katalogu próby i pełny identyfikator pierwotnego kontrolera.
Domyślnie polecenie sprawdza dowody pod blokadą obserwatora. Z `--apply`
zachowuje oryginalny dokument, sprawdza publikację pakietu, magazyn sesji,
delegację cgroup, ledger oraz gotowość API i frontendu. Po potwierdzeniu
zgodności obu instancji publikuje terminal jako ostatni dokument. Wyłącznie
pierwotny kontroler zwalnia `active`. Operacja nie tworzy usług i nie ponawia
uruchomienia symulacji. Jeżeli obserwacja zostanie przerwana po `BEGIN`,
blokada i identyfikator obserwatora pozostają do odrębnego rozstrzygnięcia.

### Utrata obserwacji pierwszego startu przed przyjęciem pakietu na Linuxie

Jeżeli początkowa próba `development` zakończyła się błędem
`Backend publication observation timed out`, najpierw sprawdź stan backendu.
Trwająca kompilacja i działające API wykluczają tę procedurę. Poniższe
polecenie obsługuje przypadek, w którym Make zakończył się pomyślnie, ale
backend sam zakończył pracę z kodem 2 po upływie czasu oczekiwania na
`linux-native-v1`. Pierwotny kontroler musi nadal posiadać blokadę, a magazyn
uruchomień musi być pusty. W trybie GUI frontend musi działać i przechodzić
kontrolę zdrowia. W trybie `--headless` wymagany jest pierwotny kontener
frontendu w stanie `created`, bez śladów uruchomienia lub restartu.

```bash
python3 -B scripts/docker_volume_publication_timeout.py --source-root "$PWD" \
  --attempt "$attempt" --engine-id "$engine_id" \
  --receipt-sha256 "$receipt_sha256" --compose-sha256 "$compose_sha256"
```

Wskaż identyfikator silnika i sumy SHA-256 dokładnych bajtów plików
`receipt.json` i `compose.json` z katalogu `development/attempts/<attempt>`
w wolumenie grupy. Podgląd niczego nie zapisuje. Po sprawdzeniu planu powtórz
polecenie z `--apply --expected-plan-sha256 "$plan_sha256"`. Kontroler zachowa
oryginał, zapisze dowód i wynik `failed-confirmed`. Blokadę zwalnia pierwotny
proces. Wznowienie przez `just docker-dev-resume` wymaga pola `config_sha256`
z podglądu, które dotyczy kanonicznego JSON, oraz `restart_backend=true`.
Start nadal wymaga pełnej kontroli źródeł, mountów, pakietu i usług.

Jeżeli przerwany podgląd pozostawił czytnik `namespaces/current.json` w stanie
`Created`, przy kolejnym podglądzie dodaj `--pending-namespace-read <pełny ID>`
dla każdego takiego czytnika. Kontroler weryfikuje grupę, obraz, komendę,
uprawnienia i montowanie, kończy pierwotny odczyt i sprawdza automatyczne
usunięcie kontenera przez Dockera. Opcja jest niedostępna przy `--apply`.

### Przekroczenie czasu zapisu po odtworzeniu usług z nowym stanem

Osobny przypadek dotyczy GUI po udanej operacji `fresh_state=true`.
Jeśli zapis `write_bytes` przekroczył 90 s po uruchomieniu obu usług,
poczekaj na zakończenie backendu. Użyj poniższego podglądu tylko wtedy,
gdy Make i weryfikacja pakietu zakończyły się poprawnie, a Linux odmówił
pierwszego dopuszczenia przed startem API. Potrzebne są piny tej konkretnej
próby, a także numer i SHA-256 pliku `terminal.json` poprzedniej operacji
`recreate-services`.

```bash
python3 -B scripts/docker_volume_publication_timeout.py --source-root "$PWD" \
  --attempt "$attempt" --engine-id "$engine_id" \
  --receipt-sha256 "$receipt_sha256" --compose-sha256 "$compose_sha256" \
  --recreation-attempt "$recreation" --recreation-sha256 "$recreation_sha256"
```

Podgląd sprawdza poprzednie wskaźniki i zakończone operacje, oba archiwa,
zgodność plików montowanych przez WSL, pusty magazyn nowej próby i pierwotny
proces kontrolny. Po ocenie wyniku powtórz z `--apply --expected-plan-sha256`
i sumą planu. Kontroler może jedynie potwierdzić niepowodzenie. Zachowuje
poprzednie `current.json` i `verified.json`. Dopiero po `failed-confirmed`
i zwolnieniu blokady przez właściciela ponownie użyj
`just docker-dev-recreate-volume "$attempt" "$config_sha256" "$PWD" "$port" true`.
Użyj sumy kanonicznej konfiguracji z podglądu. Ta ścieżka pozostawia stare
dane i nie ponawia Solve.

### Przerwanie przygotowania środowiska przed uruchomieniem solvera

W obu przypadkach najpierw sprawdź stan kolejki, właściciela próby,
identyfikator silnika i dokładne sumy SHA-256 plików. Użyj podglądu
bez flagi wykonania. Pierwotny proces kontrolny musi nadal posiadać blokadę
i potwierdzić zapis logu. Procedury zachowują zasoby oraz zapisują wyłącznie
potwierdzenie niepowodzenia. Nie ponawiają obliczeń.

- Przy pierwszym budowaniu obrazu backendu pomiar miejsca może przekroczyć
  60 s przed uruchomieniem BuildKit. Wskaż pliki z katalogu
  `image-backend/attempts/<attempt>`. Wymagany jest pusty log, brak pomiaru
  sprzed budowania oraz brak usług i sieci grupy.

  ```bash
  python3 -B scripts/docker_volume_precompose_timeout_reconcile.py --source-root "$PWD" \
    --attempt "$attempt" --engine-id "$engine_id" --receipt-sha256 "$receipt_sha256" \
    --image-backend-compose-sha256 "$compose_sha256"
  ```

  Po sprawdzeniu podglądu powtórz polecenie z `--apply`.

- Przy pierwszej próbie GPU bez interfejsu sterownik może zgłosić
  `nvml error: driver not loaded` przed startem backendu. Użyj opisanego
  wyżej polecenia `docker_volume_publication_timeout.py` dla fazy
  `development`, dodając `--nvml-prestart`. Obie usługi muszą pozostawać
  w stanie `created` bez śladów startu. Po sprawdzeniu planu dodaj
  `--apply --expected-plan-sha256 "$plan_sha256"`. Przed kolejnym
  zadaniem GPU sprawdź dostępność sterownika na hoście i w wykonawcy.

Profil GPU udostępnia CPU i po jednej ofercie dla każdej karty z pełnym
UUID. Każda oferta musi odpowiadać tej samej karcie w wykazie urządzeń,
raporcie gotowości i budżecie VRAM. Jeden proces obliczeniowy wybiera jedną
ofertę. Do najwyższego zapotrzebowania ofert na CPU i RAM dolicza się
osobny budżet przygotowania.

Jeżeli `resume` zakończy się przed przejęciem sesji przez proces natywny
z powodu kolejności UUID lub odrzucenia wielu kart przez starszy obraz
(`Docker host profile requires CPU, GPU and preparation offers`), API
działa wyłącznie w trybie diagnostycznym. Dla tej pustej grupy można użyć
`just docker-dev-stop-preowner-probe "$attempt" "$resume_attempt" "$config_sha256" "$PWD" "$image_id" "$port"`.
Podaj próbę `development`, próbę `resume`, skrót kanonicznej konfiguracji,
obraz backendu i port tej grupy. Po potwierdzeniu podglądu dodaj na końcu
`true "$plan_sha256"`. Przed zatrzymaniem i po nim kontroler wymaga tej samej
przyczyny awarii, braku uruchomień, rezerwacji i właściciela natywnego.
Gdy zmieniono tylko źródła kodu natywnego, ponów `docker-dev-resume`
z restartem backendu. Poprawka w `runtime_service.py` wymaga nowego obrazu.
Dla potwierdzonej pustej grupy `docker-dev-recreate-volume` z argumentem
`fresh_state=true` zachowuje poprzedni katalog sesji i archiwizuje dotychczasowy
stan wykonania. Nowe usługi przechodzą wszystkie kontrole startu.

Przy restarcie przez `docker-dev` może upłynąć limit czasu pomiaru
`nvidia-smi` jeszcze przed przejęciem sesji. Dla próby `iteration`
z wynikiem `failed-confirmed` po udanym `development` sprawdź najpierw
dostępność karty i odczytaj plan dla tej pary prób.

```bash
just docker-dev-stop-iteration-gpu-timeout "$attempt" "$iteration_attempt" "$config_sha256" "$PWD" "$image_id" "$port"
```

Procedura wymaga obu pierwotnych kontenerów, tego samego zakończonego
procesu co w zapisie restartu i dokładnego powodu awarii w diagnostyce API.
Odrzuca start ze skryptem, aktywną sesję, zadania oraz rezerwacje.
Jeżeli oryginalny frontend zakończył pracę z kodem 0 bez restartu,
kontroler wymaga odłączonego portu i interfejsu sieciowego. W planie
zapisuje chwilę zakończenia i weryfikuje ją po zatrzymaniu backendu.
W tym wariancie nie wysyła sygnału do frontendu. Zmiana stanu wymaga
nowego podglądu przed wysłaniem pierwszego sygnału.

Po sprawdzeniu planu powtórz polecenie z końcowymi argumentami
`true "$plan_sha256"`. Kontroler ponownie sprawdzi plan, zatrzyma działające
usługi i porówna stan właściciela, konfigurację, przyczynę awarii oraz
rejestr rezerwacji z podglądem. Dopiero po `stopped-confirmed` uruchom
`just docker-dev "$PWD" "$port"` z tym samym profilem urządzeń.

### Publikacja po nieudanej próbie

Gotowy kandydat pakietu po nieudanej publikacji jest odrębny od działającego
pakietu. Backend najpierw sprawdza jego kompletność i dowody Make oraz
zachowuje oryginalny manifest przed następnym capture źródeł. Dopiero świeże
wejścia pozwalają wybrać istniejącą rotację pasującego pakietu albo retirement
zbędnego stagingu. Przygotowane archiwum bez trwałego intentu niczego nie
usuwa. Logi, receipty i manifesty pozostają w ograniczonym namespace
`backend/candidate-retirements` control volume; bieżący pakiet, rollback,
cache i storage użytkownika zostają zachowane. Nie usuwaj kandydata ręcznie
i nie twórz nowych wolumenów jako obejścia blokady. Kontrakt i stan dowodu:
[ADR 0061](../adr/0061-docker-development-build-and-runtime-container.md#rozszerzenie-20102026--gotowy-nieopublikowany-staging).

`just docker-dev-restart-idle <attempt> <config-sha256> <source> <port>`
sprawdza dokładny kontener, obraz, polecenie, etykiety i mounty oraz wymaga
zdrowego API bez aktywnej sesji. Na czas kontroli zamyka jedyne wejście HTTP przez zatrzymanie własnego frontendu,
sprawdza prywatną sieć bez obcych konsumentów, restartuje backend i ponownie
uruchamia ten sam frontend. Zachowuje cache oraz storage hosta. Nie jest komendą do przerywania obliczeń. Wymaga wyłącznego okna operatorskiego,
bez równoległych klientów wysyłających polecenia do tej grupy; odczyt health
nie jest dowodem opróżnienia wszystkich kolejek aplikacji.

### Zatrzymanie po utracie obserwacji działającego runtime

Jeżeli API zamknęło przyjmowanie obliczeń z powodu `runtime_supervision`
i `live_probe_failed`, a natywny proces znów odpowiada, operator może
zatrzymać przypiętą grupę Linux DEV z pustym magazynem przyjętych zadań.
Potrzebne są SHA-256 terminalu pierwotnego startu, identyfikator i SHA-256
ostatniej udanej iteracji oraz SHA-256 bieżących plików `process-tree.json`,
blokady API i natywnego `docker-all.json`.

```text
python3 -B scripts/docker_dev.py --repo-root <checkout> restart-idle-volume \
  --attempt <development> --config-sha256 <compose-sha> --source-root <checkout> \
  --port <port> --stop-only --fenced-idle-pins <development-sha> <iteration> \
  <iteration-sha> <process-sha> <fence-sha> <native-config-sha> --preview-fenced-idle
```

Po sprawdzeniu wyniku wywołaj identyczne polecenie bez `--preview-fenced-idle`.
Pod blokadą grupy launcher ponownie sprawdza właściciela, konfigurację, stan
przyjęć i rezerwacje. SIGTERM uruchamia istniejący drain. Sukces wymaga
receiptu `drained` dla tego samego właściciela oraz zatrzymania obu usług.
Przekroczenie limitu oczekiwania pozostawia blokadę i dowody operacji.
Udany stop pozwala użyć zwykłego `just docker-dev <checkout> <port>`.

Przed potwierdzeniem `drained` usługa kończy zapis rejestru zasobów,
a następnie zajmuje współdzieloną blokadę `WRITER.lock` sesji i sprawdza
`released=true` w jej `WRITER.owner.json`. Blokada wyklucza równoczesny
zapis przez cały odczyt obu pul, publikację stanu i odpowiedź. Zamknięcie
procesu po wysłaniu odpowiedzi nie wymaga już aktualizacji pliku właściciela.
Brak, uszkodzenie lub niepotwierdzone zwolnienie właściciela blokuje
potwierdzenie. Historyczny plik `.part` sam w sobie nie uprawnia do zmiany
właściciela. Testy tej kolejności wykonuje `storage-integrity`.

Po potwierdzonym błędzie startu w trybie diagnostycznym operator może
zamknąć pustą grupę przez `worktree-close` z przypiętym SHA-256 pliku
`development/current.json` w `FULLMAG_CLOSE_DIAGNOSTIC_TERMINAL_SHA256`.
Obsługiwany jest wyłącznie terminal `failed-confirmed` z dowodem
`fullmag.podman-session-release.v1` po weryfikacji incydentu. Wymaga
wcześniejszego potwierdzenia `drained` w tej samej sesji, zgodnego właściciela,
zachowanej odmowy startu, obu zatrzymanych kontenerów i dokładnego
zapisu `shutdown_unknown` procesu diagnostycznego bez nowego właściciela.
Kontrola ponawia odczyt zwolnionego rekordu pod istniejącymi blokadami
i odrzuca stan z zadaniami lub rezerwacjami. Zgoda dotyczy odłączenia
kontenerów. Nie daje prawa do zmiany właściciela ani ponownego Solve.
Dla takiego incydentu zachowaj katalog stanu przez `--no-cleanup-ephemera`.
Nie ustawiaj zmiennej globalnie. Jeżeli poprzedni obraz zawiera starsze
moduły sprzątania, w tym trybie `--retirement-helper-image` wymaga pełnego
ID zaufanego lokalnego obrazu z obiema aktualnymi wersjami. Plan przypina
oryginalny i wybrany obraz. Kontrola SHA-256 plików pozostaje obowiązkowa.

Opcjonalny ostatni argument `true` recepty `docker-dev-restart-idle` przekazuje
istniejący tryb `--allow-prepared-session`. Pozwala zachować nigdy niewykonane,
wstrzymane zadania Study również po zakończonym zadaniu. Nadal wymagane są
sprawdzenie ich historii i brak aktywnych konsumentów oraz natywny drain;
tryb nie zwalnia Solve i nie anuluje zadań. Domyślne `false` zachowuje
restrykcyjny restart; inne wartości argumentu są odrzucane.

Wyjątkiem od braku aktywnej sesji jest dokładnie przypięty model nieudanej
aktywacji, którego przyjęte zadanie zostało jawnie anulowane przed rozpoczęciem
przygotowania. Wymagany jest trwały dowód anulowania, brak rezerwacji i bieżącego
runu, pusta kolejka oraz zgodność skryptu i rewizji sceny. Kontrola odbywa się
ponownie po zatrzymaniu frontendu. Po zatrzymaniu backendu launcher weryfikuje
autentykowany drain właściciela runtime przed ponownym startem; nieznany wynik
zatrzymania pozostawia usługi zatrzymane i wymaga odzyskiwania.
Po wcześniejszym odzyskaniu namespace kolejne zwykłe restarty weryfikują
uwierzytelniony drain późniejszego właściciela. Historyczne archiwum recovery
pozostaje niezmienne; nowszy `LAUNCH.json`, generacje pul i checkpointy są
sprawdzane względem tego właściciela i konfiguracji, zamiast porównywania ich
bajtów ze starym archiwum. Istniejące runy i ich historia pozostają zachowane.
Odczyt drain receipt wymaga poprawnego mountu runtime-control backendu. Launcher
sprawdza obraz, mount, subpath namespace i właściciela wolumenu jeszcze przed
lease `iteration` i przed zatrzymaniem którejkolwiek usługi; błąd tej kontroli
zostawia grupę działającą i nie tworzy próby. Grupa bez kwarantanny namespace
ma `BuildControl.namespace == ""` i używa subpath `runtime-control`.

#### Odtworzenie Linux DEV po utracie katalogu stanu

Użyj tej ścieżki tylko dla istniejącej grupy `fullmag-master` w profilu
`linux-native-v1`, gdy w katalogu stanu na WSL zostało wyłącznie potwierdzenie
zwolnienia writera. Wymagana jest udana operacja `stop-diagnostic-volume`
dla bieżącej inkarnacji backendu. Przypnij identyfikator tej operacji
i SHA-256 surowego pliku `stop-diagnostic/attempts/<stop>/terminal.json`
z wolumenu kontrolnego.

```text
just docker-dev-recreate-lost-state <development> <config-sha256> <source> <stop>@<terminal-sha256> <port>
```

Launcher sprawdza kontenery, brak dodatkowych konsumentów i zwolnienie
wszystkich rezerwacji w ledgerze przed usunięciem starej pary. Zachowuje
pozostały katalog stanu, archiwizuje runtime i ledger w tym samym prywatnym
wolumenie oraz uruchamia nową pustą sesję w tej samej grupie. Skrypty i Zarr na
hoście pozostają dostępne. Uruchomienie skryptu jest oddzielną operacją.

#### Zapis pustej sesji UI przed restartem

Zwykłą, aktywną sesję `ui_authoring` w stanie `awaiting_command`, bez bieżącego
runu i bez obiektów sceny, można zachować w archiwum projektu przed
`restart-idle`. Dla tego przypadku checkpoint używa osobnego schematu
`fullmag.saved-empty-authoring-restart.v1`: oba piny źródła (`source_entry` i
`source_sha256`) muszą jawnie mieć wartość `null`. Archiwum zachowuje dokładne
hashowane rewizje projektu i sceny; scena musi wskazywać `source_of_truth: ui`,
a `objects` musi być pominięte albo puste. Nie dodaje się zastępczego skryptu
Python ani metadanych skryptu, historii źródeł, historii projektu lub runów.

Ta ścieżka nadal wymaga zwykłego ścisłego probe stanu przed i po zatrzymaniu
frontendu, identycznych pinów kontenerów, źródeł, właściciela i archiwum oraz
uwierzytelnionego natywnego drainu. Nie przyjmuje checkpointów rozszerzonych o
anulowane lub historyczne preclaim ani katalogi zachowanych runów. Istniejący
schemat `fullmag.saved-authoring-restart.v1` pozostaje przeznaczony dla
archiwów z przypiętym skryptem źródłowym i nadal wymaga obu pinów źródła.

Do bezpiecznego zatrzymania tej grupy użyj `just docker-dev-stop-saved-authoring`
z przypiętym checkpointem. Recepta przechodzi przez probe i native drain,
następnie pozostawia frontend oraz backend zatrzymane. Nie odtwarza sesji ani
nie uruchamia skryptu; archiwum pozostaje zachowane do osobnego, jawnego otwarcia
projektu.

#### Początkowy start odrzucony z powodu wyczerpanej puli sieci

Błąd Dockera `all predefined address pools have been fully subnetted` może
wystąpić przed utworzeniem obu usług. Zachowany helper i receipt
`outcome-unknown-resources-retained` nie są zgodą na ponowne `up` ani ręczne
usunięcie `active`. Najpierw sprawdź właścicieli sieci; nie stosuj globalnego
`network prune` i nie usuwaj sieci grup z zachowanymi kontenerami lub recovery.
Usunięcie osieroconej sieci innego zadania wymaga odrębnej autoryzacji.

Dla wyłącznie początkowej próby, bez wcześniejszego udanego deploymentu,
recepta `docker-dev-reconcile-network-failure` potwierdza nieudany start.
Przyjmuje wybrany checkout, dokładny attempt, hashe oryginalnego `receipt.json`
i `compose.json` oraz ID silnika Docker. Domyślnie wykonuje tylko preview:

```text
just docker-dev-reconcile-network-failure <source> <attempt> <receipt-sha256> <compose-sha256> <engine-id>
```

Po sprawdzeniu dowodów końcowy argument `true` wykonuje failure-only CAS.
Wymagane są: dokładny błąd puli, brak usług (także zatrzymanych) i sieci tej
próby oraz zgodny oryginalny helper z potwierdzonym `LOGGED`, nadal trzymający
`operation.lock`. Pełny spis kontenerów wyklucza konsumentów zasobów
tej grupy we wszystkich stanach. Obejmuje jej tożsamość projektu i źródła,
prywatną sieć oraz nazwany wolumen kontrolny. Uwierzytelniony `Mountpoint`
wolumenu z daemona pozwala także odrzucić bezpośredni bind jego katalogu,
rodzica albo podkatalogu. Stan zasobów jest ponownie sprawdzany przed publikacją.

Zakres tej procedury failure-only stanowią metadane wskazanej grupy zgodnie
z ADR 0067. Jej transakcja zapisuje receipty i marker w wolumenie kontrolnym.
Obce bindy samego checkoutu pozostają poza tym zakresem. Admisja buildu,
przenoszenie źródeł i kwalifikacja retencji mają własne wymagania dotyczące
checkoutu, danych i konsumentów.
Adapter zachowuje oryginalny receipt i dowód, nie publikuje sukcesu ani
`verified`, nie uruchamia usług i nie usuwa danych. Domyślnie oryginalny helper
zwalnia swój marker `active` po odebraniu terminalnego wyniku.

Jeżeli oryginalny helper został utracony, istnieje osobny, jawnie wybierany tryb
`recover_absent_helper`. Najpierw wykonaj preview z argumentami `false true`:

```text
just docker-dev-reconcile-network-failure <source> <attempt> <receipt-sha256> <compose-sha256> <engine-id> false true
```

Po autoryzacji i sprawdzeniu preview argumenty `true true` wykonują recovery.
Tryb wymaga potwierdzonej przez daemon nieobecności helpera, również jako
zatrzymanego kontenera, zgodnego wolumenu kontrolnego oraz wolnej, istniejącej
blokady `operation.lock`. Zachowuje wszystkie pozostałe kontrole początkowej
próby, konsumentów, sieci i braku wcześniejszych publikacji. Nowy helper
kontrolny uzyskuje tę blokadę bez tworzenia ani obcinania pliku, sprawdza jej
tożsamość oraz przypięte receipty i marker. Pod jedną blokadą archiwizuje
oryginał, publikuje dowód i trzy zgodne zapisy `failed-confirmed`, a dopiero
wtedy usuwa dokładnie marker tej próby. Nie odtwarza starego helpera ani
nie przypisuje sobie jego tożsamości.

Nieznany wynik publikacji lub częściowy zapis wymaga odczytu zachowanych
dowodów; nie ponawiaj mutacji w ciemno. Potwierdzone zamknięcie błędu pozwala
ponowić zwykły launcher `docker-dev`; samo nie dowodzi dostępności puli
adresowej ani poprawnego buildu aplikacji.

Jeżeli domyślne pule Dockera są nadal wyczerpane, launcher przyjmuje jawną
opcję `--network-subnet <CIDR>` (ostatni argument recepty `docker-dev`).
Dotyczy ona wyłącznie prywatnego bridge tej grupy i jest zapisywana w jej
przypiętym dokumencie Compose. Dopuszczalna jest kanoniczna podsieć IPv4 RFC1918
z prefiksem od /16 do /29. Przed wyborem sprawdź bieżące trasy hosta; launcher
sprawdza dodatkowo kolizje z sieciami Dockera. Nie zmienia konfiguracji daemona,
nie usuwa innych sieci i nie dobiera zastępczego zakresu. Dla istniejącej grupy
jawnie podany zakres musi zgadzać się z jej utrwalonym Compose.

Dopiero potwierdzony terminal i zwolnienie helpera pozwalają na nowy start
standardową receptą. Ta procedura nie służy do odzyskiwania zatrzymanego
mastera z istniejącą sesją.

#### Odzyskanie grupy zablokowanej w `iteration`

Przed poprawką z 21.10.2026 idle restart grupy bez namespace (`""`) zatrzymywał
frontend i backend, a dopiero potem odrzucał pusty namespace komunikatem
`runtime-control namespace is invalid`. Taka grupa ma oba kontenery w stanie
`Exited (0)`, działający helper `fullmag-control-<attempt>`, plik `active`
z tym `<attempt>` i `iteration/attempts/<attempt>/receipt.json` ze stanem
`outcome-unknown-resources-retained`. Każde `up` kończy się wtedy komunikatem
`Existing DEV operation is active`. Faza `iteration` nie ma reconcilera, więc
helper czeka bez końca na `terminal.json` tej próby.

Trasa odzyskania (`NOT VERIFIED` na żywej grupie; wymaga zgody właściciela
grupy, bo zwalnia lease):

1. Tylko odczyt. Potwierdź, że `active` zawiera `<attempt>`, receipt tej próby
   ma dokładnie powyższy stan i błąd, a w katalogu próby są
   `idle-preflight.json` i `compose.json`, lecz nie ma `backend-drain.json`
   ani `terminal.json`. Kontenery `backend` i `frontend` mają te same `Id`
   co `backend_container`/`frontend_container` w `development/current.json`,
   `Running=false`, `ExitCode=0`, `OOMKilled=false`, a `FinishedAt` jest
   późniejsze niż `started_at` próby. Helper ma polecenie równe
   `BuildControl.operation_script("iteration", <attempt>)`. Inny stan, błąd
   albo działająca usługa oznacza inny przypadek: nie stosuj tej trasy.
2. Z checkoutu zawierającego poprawkę odczytaj drain receipt zatrzymanego
   backendu przez `_read_terminal_process_receipt` z
   `docker_volume_stop_unadmitted`. Wymagany jest stan `drained`; zapisz jego
   SHA-256 jako `iteration/attempts/<attempt>/backend-drain.json` w tym samym
   schemacie, którego używa idle restart. Brak lub inny stan drain blokuje
   dalsze kroki.
3. Zapisz przez `BuildControl.write` plik
   `iteration/attempts/<attempt>/terminal.json`: kopię receipt ze stanem
   `failed-confirmed`, `reason: "runtime-control-namespace-rejected-after-graceful-stop"`,
   SHA-256 drain receipt i czasem `finished_at`. Nie zmieniaj `receipt.json`,
   `development/current.json` ani `verified.json`. Helper sam usuwa `active`
   i kończy działanie; potwierdź brak `active` i kod wyjścia helpera 0.
4. Zwykłe `just docker-dev "<checkout>" <port>` widzi zatrzymaną grupę i wybiera
   `resume` z `restart_backend=true` (przy dryfie wejść builda lub helperów
   obrazu: zarządzane recreate bez drainu). Build odbywa się w tym samym
   kontenerze `backend` zgodnie z ADR 0076, bez zmiany storage i bez ponawiania Solve.

Nie usuwaj helpera, wolumenu control ani pliku `active` ręcznie i nie twórz
nowego namespace jako obejścia. Automatyczny reconciler tej fazy pozostaje
otwarty (audyt 21.10.2026, T3 oraz R0.7/R0.8).

Frontend obserwuje katalogi `app`, `src`, `public`, `scripts` i aktualizuje UI
przez HMR. Zmiana helperów obrazu wymaga przygotowania nowego obrazu i jawnego
odtworzenia usług; sam restart zachowuje przypięty obraz.

`docker-dev-resume` wznawia obserwację konkretnego potwierdzonego nieudanego
startu; opcja `restart_backend=true` może uruchomić zachowany zatrzymany backend, również po wcześniej udanym starcie.
Po wcześniej udanym starcie `docker-dev-resume` może również odzyskać frontend
zakończony przez OOM. Wymaga zdrowego, niezmienionego backendu, dokładnych
ID/konfiguracji oraz ponownego sprawdzenia inkarnacji przed operacją i po niej.
Dla zgodnej konfiguracji uruchamia ten sam kontener bez zmiany seeda i zależności;
osobny receipt `frontend-recovery` potwierdza odzyskanie procesu UI.

Przy obserwacji zakończonego przebiegu po odtworzeniu sesji użyj wyłącznie
zwykłego wznowienia z wcześniejszymi identyfikatorami, bez skryptu.
Z katalogu właściwego worktree wykonaj poniższą receptę.

```sh
just docker-dev-resume "$attempt" "$config_sha256" "$PWD" "$port"
```

Ten wariant wymaga prywatnego tmpfs właściciela frontendu i dowodu
zakończenia procesu UI z powodu braku pamięci. Pod blokadą grupa sprawdza,
czy API nadal udostępnia sesję, wynik końcowy i rewizję sceny z dokumentu
`installed-<api>.json` przypisanego do oryginalnego dowodu odtworzenia.
Kontrola jest powtarzana po starcie UI. Zmiana sesji przed próbą blokuje
start, a rozbieżność po starcie uniemożliwia uznanie operacji za udaną.
Podman może wymagać wywołania testu zdrowia usługi przez launcher.
Przed kontynuacją sprawdź stan `frontend-recovery`, czas startu backendu,
tę samą sesję oraz bieżący wynik. Nie wykonuj ponownie Solve.

Starszy frontend bez prywatnego tmpfs właściciela nie jest uruchamiany ponownie.
Launcher wymaga już przygotowanego obrazu zgodnego z bieżącą receptą oraz
zweryfikowanego łańcucha receiptów toolchain → development → backend. Opisana
tu operacja tworząca osobny wolumen frontendu dotyczy wyłącznie recovery
historycznego layoutu. Nie jest wzorcem dla nowej grupy; odpowiedni recovery
w `private/frontend` i migration pozostają **NOT VERIFIED**. Zachowaj stary
wolumen i konfigurację do przeglądu. Nowy receipt `development`
z `recovery_scope=legacy-oom-frontend-recreation` przypina osobno obrazy obu usług.
Backend zachowuje swój obraz, kontener, procesy, pakiet, sesję i rewizję sceny;
launcher porównuje te dane przed odtworzeniem frontendu i po nim.

Żaden wariant odzyskania frontendu nie restartuje backendu ani nie ponawia Solve.
Zgodność zachowanego pakietu backendu z bieżącymi źródłami pozostaje
`NOT VERIFIED`. Odzyskanie UI nie zastępuje buildu backendu ani kontroli
przeglądarki. Nieznany wynik operacji zachowuje lease do jawnej rekonsyliacji.

`docker-dev-recreate-volume` wymaga zatrzymanego backendu i dokładnych pinów
próby/konfiguracji. Zachowuje wolumeny; opcja `fresh_state=true` tworzy nowy root
sesji, pozostawiając poprzedni. Nie powtarza automatycznie aktywacji Solve.
Przed pierwszym admission awaria samego buildu może zachować ten sam root sesji. Wymaga to dokładnego bootstrap certyfikatu, jednej potwierdzonej awarii przypiętej do bieżącego `Docker StartedAt` oraz braku handoff, publikacji pakietu i storage probe. Dowód wskazuje bezpośredni terminal tej próby development albo związany terminal resume; bieżąca inkarnacja kontenera musi być zgodna. Launcher ponawia cały dowód pod blokadą przed odtworzeniem usług. Nie ustawia `restart_verified`, nie zmienia ownera i nie powtarza Solve; nowe API nadal wymaga zwykłego admission. Brak lub zmiana dowodu blokuje tę ścieżkę.

Przerwanie początkowego startu przed handoff pakietu można zamknąć przez
`scripts/docker_volume_development_interrupted.py`. Checkpoint
`starting-services` wymaga zgodnych ID oraz `StartedAt` obu zatrzymanych usług;
zachowany wariant `starting` zachowuje wcześniejszy kontrakt. Builder
`--build-interrupted-request --attempt <development-attempt>` zbiera piny z
wybranej grupy i zapisuje immutable request w jej control volume dopiero po
pełnej obserwacji. Wymagany jest brak starego helpera oraz dowodów handoff/API.
Wywołanie z `--request <control-relative-path> --request-sha256 <sha256>`
domyślnie wykonuje preview; jawne `--apply` zatwierdza wyłącznie
`failed-confirmed` pod blokadą i CAS. Receipty zachowują nieznany status wyjścia
producenta, a dalszy start lub odtworzenie usług przechodzi własne bramki.

W Podmanie po restarcie hosta kod 0 przy zerowym `FinishedAt` może oznaczać
utratę informacji o zakończeniu. Dla `starting-services` kontroler wymaga wtedy
tego samego magazynu i uprawnień, zmienionej sesji, obu startów sprzed bieżącego
rozruchu, zgodnej rezerwacji i braku pierwotnego kontenera pomocniczego.
Sprawdza też log rozpoczęcia kompilacji, pustą sesję oraz brak publikacji i API.
Zapisuje nieznane kody wyjścia. Po zmianie dowodu między podglądem i zatwierdzeniem
operacja zostaje zablokowana. Nie usuwaj ręcznie blokady ani rezerwacji.

Jeżeli kompilacja zakończyła się poprawnie, ale proces uruchamiający został
przerwany, backend może zakończyć się kodem 2 podczas oczekiwania na dopuszczenie
katalogu sesji Linux. Dla tej sytuacji kontroler sprawdza, czy nadal działa
oryginalny proces trzymający blokadę i czy frontend jest zdrowy. Porównuje
identyfikatory kontenerów, czas ich uruchomienia, konfigurację Compose, pakiet
i log błędu. W katalogu sesji mogą pozostać początkowe pliki właściciela,
certyfikatu i znacznika oraz puste katalogi przygotowane przez launcher.
Ślad uruchomienia API, sesja, wynik, zmiana właściciela lub działający
launcher w tym samym checkoutcie zatrzymują procedurę. Inne grupy mogą
dalej pracować, jeśli nie używają chronionych zasobów tej próby.

1. W wybranym checkoutcie uruchom `python3 -B scripts/docker_volume_development_interrupted.py --source-root "$PWD" --build-gate-active-helper-request --attempt <id> --expected-port <port> --expected-network-subnet <CIDR>`.
   Zachowaj ścieżkę żądania w wolumenie grupy i jego SHA-256.
2. Wywołaj ten sam skrypt z `--source-root "$PWD" --request <ścieżka> --request-sha256 <sha256>`.
   Sprawdź wynik podglądu `validated-only` oraz tożsamość próby.
3. Powtórz krok 2 z `--apply`. Po ponownej weryfikacji kontroler zapisze
   `failed-confirmed`. Oryginalny proces sam zwolni blokadę. Jeśli wynik
   operacji pozostaje nieznany, zachowaj żądanie i sprawdź stan tej samej próby.
4. Po potwierdzeniu zwolnienia blokady uruchom `just docker-dev "$PWD" <port>`
   z tymi samymi opcjami grupy. Sprawdź wynik wznowienia i dostępność API.
   Domknięcie poprzedniej próby nie uruchamia usług ani obliczeń.

Jeżeli późniejsze resume zatrzyma się przed PID1 na błędzie OCI `not a directory`
przy montowaniu `/run/fullmag/linux-native-host.json`, builder
`scripts/docker_volume_resume_mount_refusal.py --source-root <checkout>
--attempt <resume-attempt> --port <port>` obsługuje wyłącznie ten przypadek po
potwierdzonym przerwaniu początkowego startu przed handoff. Wymaga niezmienionych
zatrzymanych usług, działającego oryginalnego helpera i jego blokady, poprawnego
certyfikatu na hoście oraz pustego stanu poza certyfikatem, ownerem i sentinelem.
Zapisany request i SHA przekazuje się do `docker_volume_reconcile.py` najpierw z
`--preview`, następnie bez tej flagi. Publikacja zachowuje rzeczywisty błąd OCI
i ostatnie `verified`; tylko oryginalny helper zwalnia `active`. Nie naprawia
mountu ani nie uruchamia usług. Następny krok to osobno walidowane
`recreate-volume --fresh-state`, zachowujące poprzedni root stanu.

Bezpośredni CLI `recreate-volume` obsługuje również powtarzane
`--include-untracked`. Jawne opcje przypinają kompletną listę plików nowej
konfiguracji; brak opcji zachowuje listę poprzedniej próby. Obowiązują te same
kontrole dokładnych ścieżek, regularności i spójnego capture co przy `up`.

Po przekroczeniu 30 s przez próbkę tego samego właściciela nadzorca przygotowania
FEM zachowuje dzierżawę i ponawia pełny preflight. Gdy zamiar startu jest już
zapisany, dopuszcza oczekiwanie tylko dla tej samej aktywnej dzierżawy, jednego
zgodnego zamiaru, bez anulowania i przy potwierdzonym pozwoleniu `pending`
bez właściciela uruchomionego procesu. Odczyt takiego stanu nie uprawnia do
startu. Bramka przyznania zasobów nadal wymaga aktualnej próbki. Rezerwacja
i kontrola jednokrotnego startu należą do ledgera.

Starsza generacja może zachować przyjęte zadania `relax` i `eigenmodes` oraz
oczekującą dzierżawę drugiego zadania po takim błędzie. Dla tej generacji wykonaj
`stop-diagnostic-volume --held-fem-study --pending-activation <activation> --preview`
z oryginalnymi `--attempt`, `--config-sha256`, `--source-root` i `--port`.
Sprawdź identyfikatory kontenerów, przyjętego runu i dzierżawy w planie.
Jeżeli wcześniejszy podgląd pozostawił jednorazowy kontener w stanie `Created`
podczas odczytu `group-ledger.json`, podaj jego pełny ID przez `--held-read-helper`.
Plan identyfikuje dokładną komendę odczytu i pierwotny mount grupy. Wykonanie
usuwa ten nieuruchomiony kontener i ponownie sprawdza dowody przed zatrzymaniem
backendu. Wszystkie wolumeny pozostają przypisane grupie.
Do wykonania przekaż te same argumenty z `--apply --expected-plan-sha256 <plan_sha256>`
w miejscu `--preview`. Po potwierdzeniu stopu użyj `recreate-volume --fresh-state
--retire-only --held-fem-study-plan-sha256 <plan_sha256>` z tymi samymi pinami
grupy. Oryginalny RunIntent, zablokowany katalog, dzierżawa, ledger i przyczyna
awarii pozostają w archiwum. Następne wywołanie `run-script` wymaga jawnego
startu nowej generacji.

Jeśli operator anulował przed startem przygotowania ręczne zadanie FEM CPU
z jednym krokiem `relax` i starszy scheduler zakończył się komunikatem
`preparation supervisor found a released lease without a durable process exit`,
użyj `stop-diagnostic-volume --cancelled-before-spawn --iteration-attempt <iteration> --pending-activation <activation> --preview`
z pinami grupy opisanymi wyżej. Kontroler wymaga zgodności intencji anulowania,
zablokowanego zadania w stanie `cancelled`, zamkniętego pozwolenia, zwolnionej
dzierżawy bez postępu i dowodu `preparation_no_spawn` z prywatnego ledgera.
Sprawdza skróty plików, tożsamość obu usług i brak wyników w przebiegu.
Po sprawdzeniu planu zastąp `--preview` argumentami
`--apply --expected-plan-sha256 <plan_sha256>`. Tylko po potwierdzeniu
`stopped-awaiting-fresh-archive` zarchiwizuj tę generację przez
`recreate-volume --fresh-state --retire-only --held-fem-study-plan-sha256 <plan_sha256>`
z pinami grupy, bez argumentów aktywacji i iteracji. Zachowaj archiwum.
Następny start grupy otwiera pustą sesję. Stare żądanie pozostaje zamknięte.

Jeżeli początkowy odczyt `namespaces/current.json` podczas takiej archiwizacji
pozostawił kontener w stanie `Created`, przekaż jego pełny ID przez
`--pending-namespace-read` przy powtórzeniu tej samej przypiętej archiwizacji.
Launcher weryfikuje tożsamość grupy, obraz, komendę, środowisko i montowanie.
Po ponownej inspekcji pozwala pierwotnemu kontenerowi dokończyć sam odczyt.
Wynik zasila standardową walidację namespace, a receipt archiwizacji zapisuje
identyfikator czytelnika i potwierdzony kod wyjścia.

Dla dużej siatki `run-script --activation-timeout-seconds <sekundy>` wydłuża
oczekiwanie na pojedynczą odpowiedź aktywacji. Domyślna wartość wynosi 2100 s,
a górna granica 10800 s. Przekroczony czas nadal wymaga ustalenia wyniku
pierwotnego żądania. Opcja `--timeout-seconds` steruje obserwacją uruchomionego zadania.

Jeżeli prywatny request odzyskania przyjętego runu został już opublikowany,
launcher ponownie sprawdza jego niezmienne archiwum procesu i właściciela,
pierwotną aktywację, reconciliation, stop journal oraz nadal oczekujący run.
Odtworzony proof i request muszą mieć dokładnie te same bajty. Bieżące pliki
procesu mogą pochodzić z późniejszego kontenera i nie zastępują historii;
jego własny dowód zatrzymania nadal przechodzi oddzielną kontrolę przed
odtworzeniem usług. Brak lub niezgodność części opublikowanego archiwum
blokuje start, bez powtarzania Solve i bez modyfikacji danych runu.
Przerwana publikacja bez końcowego requestu może zostać dokończona wyłącznie
po walidacji bieżących rekordów procesu i właściciela oraz zgodności każdego
istniejącego fragmentu z odtworzonymi bajtami. Częściowe archiwum samo nie
uprawnia do odzyskania historii.
Oczekująca transakcja recovery zachowuje dokładną pierwotną autoryzację po
ponownej walidacji. Sama publikacja receipt `recovered` nie usuwa uprawnienia
potrzebnego przy pierwszym starcie po recovery. Jeżeli późniejszy właściciel
zakończy start błędem, `docker-dev-stop-failed` zapisuje dowód jego kontrolowanego
zatrzymania. Przy następnym `docker-dev-recreate-volume` launcher sprawdza ten
dowód oraz zakończoną transakcję recovery, pomija jej zużytą autoryzację i
przypina SHA bieżącej konfiguracji odczytanej pod `OWNER.lock`. Nowy start może
zmienić wyłącznie generację przy zachowaniu profilu operatora. Metadane tego
restartu są oddzielone od autoryzacji recovery. Nie powstaje nowy request recovery,
nie zmienia się historia i nie jest ponawiane Solve. Zachowywany jest oryginalny
storage sesji; `fresh_state=true` pozostaje odrzucane.
Nadzór startu odczytuje receipt PID 1 przez kanoniczne `runtime_service.process_receipt_path(canonical_paths())`, z technicznego wolumenu runtime-control. Potwierdzony `failed_outcome_retained` przerywa oczekiwanie na gotowość; nie czeka na pełny timeout i nie ponawia Solve.
`just docker-dev-stop-failed <source> <container-id> <image-id> <process-receipt-sha256>` może zatrzymać nadzorcę po potwierdzonej awarii. Pierwotny błąd startu native wymaga poprawnego zakończenia obu schedulerów. Błąd po wcześniejszym `READY` przypina zachowany `service_owner` wyłącznie jako tożsamość. Osobny wariant `api-start-failure` rozpoznaje dokładny prefiks `API binding did not become ready:` w trwałym receipcie procesu, a nie tekst prywatnego stderr; może zachować historycznego ownera `Failed` z terminalnym błędem dziecka. Nie dowodzi, że native runtime nigdy wcześniej nie działał.

Każdy wariant wymaga zakończonego API, braku żywych procesów i aktywnych lease’ów oraz zwolnionych rezerwacji hosta. Bezpośrednio przed zapisem journalu komenda ponownie pobiera dowody i porównuje receipt oraz surowe piny `OWNER`; drift przerywa operację. Po zatrzymaniu weryfikuje niezmienionego ownera. Sam stop nie odzyskuje GPU, nie zmienia ownera i nie powtarza skryptu; dalszy start nadal podlega natywnym bramkom recovery. Obserwacja nieznana lub aktywne zasoby blokują komendę.
Stara komenda odtwarzania przez hostowy receipt DEV odmawia wykonania.

#### Zakończony worker v4 z zachowaną obserwacją procesu

Gdy po `Start` worker zakończył się błędem, a jego nadzorca nie zdążył zapisać
potwierdzenia zakończenia, zachowaj działający kontener i jego przestrzenie
nazw. Restart przed weryfikacją może uniemożliwić potwierdzenie dowodu.
Plik `owner.v2.json` rozpoznawaj po polu `schema_version`. Wersja v4 wymaga
właściciela, tożsamości procesu, wyniku `wait` oraz potwierdzenia zakończenia
drzewa procesów. Przerwanie v3 i brak dowodu wyjścia mają inne znaczenie.

W Linux DEV użyj faz programu `scripts/docker_volume_claimed_interruption.py`
w wybranym worktree. Każda faza wymaga tych samych identyfikatorów kontenera,
obrazu, runu oraz zadania i tych samych skrótów dokumentu procesu i właściciela.
Program sprawdza diagnostyczny stan API, oryginalny kontener i pakiet, pojedynczą
zajętą rezerwację, próbę i jej historię. Uruchom `--help`, aby odczytać nazwy opcji.

1. `collect-observed-exit` wymaga też unikatowego `--collection-id` w formacie
   32 małych cyfr szesnastkowych. Zachowaj ścieżkę i SHA-256 pliku `build-pin.json`.
   W razie potrzeby zbuduj i opublikuj zgodny pakiet w tej samej usłudze
   przez `scripts/docker_dev_recovery_build.py` z `--diagnostic-api-only` oraz
   obiema wartościami `--claimed-build-pin` i `--claimed-build-pin-sha256`.
   Samo zbudowanie lub opublikowanie pakietu nie zwalnia rezerwacji.
2. `verify-observed-exit` wymaga obu powyższych wartości oraz
   `--package-receipt-sha256` z zainstalowanego pakietu. Natywny nadzorca
   weryfikuje zapis pod blokadami usługi bez publikacji wyniku zadania.
   Kontroler porównuje skróty danych sprzed sprawdzenia i po nim. Zachowaj
   `attempt` oraz `terminal_sha256` z wyniku `verified`.
3. `settle-observed-exit` wymaga identycznych wejść oraz tych dwóch wartości
   jako `--verification-attempt` i `--verification-sha256`. Nadzorca zapisuje
   potwierdzenie wyjścia, archiwizuje cztery dokumenty, oznacza zadanie jako
   zakończone błędem i zwalnia zasoby na podstawie oryginalnego dowodu.
   Kontroler wymaga zgodności wpisu końcowego, katalogu, rezerwacji oraz
   treści dowodu zwolnienia zasobów. Operacja nie uruchamia kolejnego Solve.
4. Dopiero wynik `settled` z `retry_scheduled=false` pozwala przejść do
   podglądu `stop-diagnostic-volume`. Sprawdź stan grupy i zapisane wyniki po
   wznowieniu bez argumentu skryptu. Ewentualne niepowodzenie numeryczne
   pierwotnego Solve nadal pozostaje niepowodzeniem.

Zmiana wejść, niepełne dowody, aktywny proces lub niezgodność rejestru
wykluczają potwierdzenie. Przy wyniku nieznanym zachowaj identyfikator
operacji i jej blokadę do sprawdzenia stanu. Nie powtarzaj zapisu na podstawie
samego braku odpowiedzi. Kontroler ponawia tylko odczyt zajętej blokady,
maksymalnie przez 30 sekund.

#### Diagnostyczny stop po udanym przygotowaniu, bez Start

Gdy przygotowanie FEM zakończyło się exit 0, lecz runtime jest Failed przed
Start i oryginalny helper aktywacji nadal trzyma swój lease, użyj wyłącznie
jawnego wariantu `prepared-unclaimed-v1` w `docker_volume_stop_failed.py`.
Recepta `docker-dev-stop-prepared-unclaimed` wymaga pełnych pinów źródeł,
kontenera, obrazu, process receipt, aktywacji oraz pliku target z jego SHA.
Domyślny preview nie zatrzymuje backendu. Apply wymaga odczytanego SHA planu;
kontynuacja wymaga SHA już utrwalonego signal-intent i nie powtarza TERM.

Ten wariant zachowuje udane przygotowanie i niezależnie dowodzi NoStart.
Wymaga pasującego Released lease i host release proof oraz braku aktywnych
rezerwacji, workerów i obcych procesów. Nie przerabia intencji automatycznego
startu na ręczne wstrzymanie. Oryginalny helper zwalnia swój marker dopiero po
technicznie terminalnym handshake; nie usuwa go operator ani nowy helper.
Stop zapisuje odrębny journal i quarantine `cancellation-required`, z ownerem
Failed oraz `healthy_drain=false`.

Quarantine dopuszcza następnie tylko dopasowane natywne maintenance
`cancel-unclaimed-volume --prepared-quarantine-sha256 <sha>` bez API/Solve.
Jeśli dokładne `--resume-maintenance-attempt <attempt>` blokuje nieaktualny
cache obrazów po zmianie wejść helperów, operator najpierw przygotowuje je przez
zarządzane `just docker-dev-images` w tym samym checkoutcie i projekcie Compose.
Następnie odczytuje pełny immutable ID backendu z aktualnego, zweryfikowanego
receiptu `image-backend` i podaje `--resume-backend-image-id sha256:<64 hex>`.
Bez tego opcjonalnego pinu resume nadal wymaga obrazu historycznego maintenance;
pin nie wybiera dowolnego obrazu ani nie uruchamia automatycznego rebuilda.
Pełna walidacja bieżących źródeł, toolchaina, receiptów i etykiet pozostaje
obowiązkowa. Inputs nowej operacji zachowują przejście obrazu, attempt i source
digest zweryfikowanego receiptu oraz odnośnik do niezmienionej historii requestu;
stary store i jego certyfikat pozostają związane z oryginalnym obrazem runtime.
Ta kontynuacja nadal nie uruchamia API ani solvera. Faktyczny runtime z nowym
pinem pozostaje **NOT VERIFIED** do odrębnej próby i kontroli jej receiptów.

Prepared maintenance i fresh archive zachowują dokładne limity backendu z
uwierzytelnionego witness (`Memory`, `NanoCpus`, `MemorySwap`), także przy innej
bieżącej konfiguracji `.env`. Preflight sprawdza live quarantine/admission,
Docker capacity, native contracts i allowlist przed cache, ledgerem i rotacją
certyfikatu; końcowy render nadal przechodzi dokładny guard. Zapisany budget
nadal wymaga prawidłowej historii, ale nie zastępuje retained limits. Wyłącznie
zaobserwowana odmowa `prepared recovery changed backend resource budget` przed
Compose/start może kontynuować z dokładnego parenta błędu ścieżki: własny before,
request i witness muszą się zgadzać, pełny chain stop/removal oraz archiwa są
kopiowane do nowej operacji z pinami pochodzenia. Dla tego boundary częściowo
obrócony certyfikat może wskazywać oryginalny obraz albo dokładny obraz failed
maintenance; pozostałe kontrole właściciela, store, inode, profilu i engine
pozostają obowiązkowe. Nie przywracaj markerów ani historycznych receiptów.

Dopiero po potwierdzonym Cancelled osobny
`recreate-volume --fresh-state --prepared-quarantine-sha256 <sha>` może
zarchiwizować stary runtime-control/ledger i uruchomić nową generację przez
zwykłe bramki managed build/admission. Zwykły start, zachowanie starego namespace
przez `recover-cancelled-volume` oraz odtworzenie przed anulowaniem są
odrzucane. Żaden etap nie ponawia starego skryptu ani nie usuwa sesji, wyników
lub oryginalnego Zarr.

Przerwanie po zakończonym archive przed publikacją końcowych potwierdzeń
domyka wyłącznie dopasowany wariant `resume-interrupted-fresh-archive`.
Wymaga on pary `--prepared-quarantine-sha256` oraz
`--prepared-archive-terminal-sha256`; pojedynczy pin jest odrzucany.
Musi zweryfikować istniejący intent i terminal archiwum, Unknown receipt
oryginalnej operacji, quarantine i zgodny anchor generacji group ledger.
Brak lub stary anchor odmawia kontynuacji; sam archive terminal nie wystarcza.
Nie ponawia fizycznej archiwizacji,
Solve ani sygnałów i nie wymaga odtworzenia usuniętych starych kontenerów.
Oryginalny helper odtworzenia zwalnia własny lease po terminalnym handshake.

Kontrakt i warunki rollback opisuje
[ADR 0061](../adr/0061-docker-development-build-and-runtime-container.md#awaria-runtime-po-udanym-przygotowaniu-przed-start-05112026).
Stan runtime: **NOT VERIFIED**, dopóki rzeczywiste stop, anulowanie, archiwizacja
i admission nie mają osobnych, dopasowanych receiptów.

### Aktywacja skryptu w już działającym Workspace

Jeżeli grupa ma już zdrowe, działające usługi `backend` i `frontend`, skrypt
można aktywować bez restartu, odtwarzania ani przebudowy kontenerów:

```powershell
just docker-dev-script "examples/fem_relax_gpu_smoke.py"

# Explicit pins remain available for operator recovery and diagnostics:
just docker-dev-script-pinned <attempt> <config-sha256> <checkout> <script>
```

Zwykła komenda ustala `attempt` i `config-sha256` automatycznie z bieżącej
grupy i zweryfikowanych receiptów; wymaga dokładnie jednej zgodnej, zdrowej
pary usług. Nie uruchamia kontenerów, nie buduje i nie wybiera historycznej
próby według daty. Jeżeli poprzedni model jest terminalny, archiwizuje jego
kanoniczny model, edytowalny skrypt i typowany stan UI, zachowując odwołania do
wyników bez kopiowania ciężkich artefaktów. Dopiero potem aktywuje nowy skrypt.
Trwająca symulacja lub niepotwierdzone zwolnienie zasobów blokuje przejście;
polecenie nie anuluje symulacji ani nie zwalnia GPU.

W jawnej komendzie `docker-dev-script-pinned` wartości muszą pochodzić z tego samego
`development/attempts/<attempt>/{terminal,compose}.json` w wolumenie control.
Jeżeli pierwotny start nie powiódł się, zachowaj jego piny: launcher wymaga
trwałego, pomyślnego `resume`/`iteration` powiązanego z tą samą próbą,
konfiguracją i aktualnymi identyfikatorami usług. Nie zmienia historii błędu.
Launcher ponownie sprawdza grupę Compose, identyfikatory obu kontenerów, obraz,
readonly bind źródeł i zdrowie backendu. Autoryzacja skryptu oraz techniczne
receipty trafiają do control volume; skrypt nie jest kopiowany do storage
Windows ani pakowany do ZIP/TAR.

Polecenie wykonuje wyłącznie stały wrapper `python -I -B -c` w istniejącym
kontenerze `backend`; kod wrappera jest częścią zarządzanej recepty i nie zawiera
żadnej wartości użytkownika. Host weryfikuje niezmienny identyfikator obrazu,
a wrapper weryfikuje hash obrazu `docker_startup_script.py`, ładuje go i wywołuje
`docker_startup_script.run_from_environment()`, które korzysta z wewnętrznego
API live. API dopuszcza pusty bieżący Workspace albo dokładny replay
tego samego `request_id` i hashów. Dla nowego żądania helper najpierw odpytuje
`GET /v2/platform/health` w tym samym backendzie i wymaga `status="ok"` oraz
`active_session=false`; przy aktywnej albo nieznanej sesji nie tworzy markera i
nie wysyła POST. Dokładny replay terminalnego receipt'u omija ten preflight,
natomiast receipt ze stanem `started` nadal oznacza nieznany wynik i blokuje
każdą próbę ponowienia.

Każde żądanie ma własny trwały receipt w control volume:
`/opt/fullmag/control/backend/script-activation-<sha256(request_id)>/activation.json`.
Oryginalny entrypoint bez aktywacji zarządzanej zachowuje swój marker
`/state/.fullmag/docker-startup/activation.json`; wrapper aktywacji ustawia
per-request ścieżkę dopiero po zweryfikowaniu klucza 64 znaków hex. Receiptów
nie kopiuje się do Windows storage i nie archiwizuje automatycznie.

Odrzucenie skryptu jest wynikiem `failed-confirmed` operacji i kończy polecenie
kodem 2; nie oznacza wykonania symulacji. Raport zachowuje osobno identyfikator
operacji oraz `development_attempt`. Długi komunikat błędu pozostaje ograniczony
do 2048 znaków, lecz zachowuje początek i końcową przyczynę tracebacku.

Wyjątek zgłoszony przez sam skrypt podczas ładowania (np. `ValueError` z walidacji
DSL) helper SceneDocument zgłasza kopertą `fullmag.script-load-rejection.v1`
(kod wyjścia 2). Trasa startupowa API zamienia wyłącznie tę kopertę na HTTP 422
`validation_error`, zanim powstanie stan live, RunIntent lub wpis katalogu. Jest to
więc terminalne odrzucenie: grupa pozostaje wolna dla kolejnego skryptu, a wynik
`run-script` zawiera pole `rejection` z kodem i komunikatem API (wraz z numerem
linii skryptu). API zwraca również HTTP 422 `validation_error`, gdy helper kończy
się poprawnie, ale odpowiedź `SceneDocument` nie przechodzi deserializacji lub
walidacji autorowania. Ten błąd występuje przed placeholderem live, stanem sesji
i `RunIntent`; wynik `run-script` zawiera terminalne `rejection`. Błędy transportu,
procesu helpera, odczytu metadanych runtime i późniejszej publikacji nie należą do
tej klasy i zachowują dotychczasową obsługę HTTP 500 lub nieznanego wyniku.

Grupa zablokowana starszym błędem procesu helpera (receipt aktywacji
`outcome-unknown-resources-retained` z `HTTP 500 ... python SceneDocument helper
failed`) nie jest przeklasyfikowywana automatycznie i nie ma trasy zwalniającej
tej awarii helpera: pozostaje zablokowana do wycofania grupy przez jej właściciela
w cyklu sprzątania worktree (**NOT VERIFIED** jako trasa odzyskania). Nie usuwaj
ręcznie `active`, markera ani lease.

Przekroczenie 30-sekundowego limitu helpera Pythona podczas ładowania skryptu
(proces helpera zabity i zebrany) API zwraca teraz również jako HTTP 422
`validation_error`. Aktywację, która przed tą zmianą zapisała nieznany wynik z
dokładnie tym HTTP 500 (`Python helper exceeded the 30 second deadline`),
zwalnia trasa:

```bash
just docker-dev-release-unknown-activation "<checkout>" <activation-attempt>
just docker-dev-recreate-volume <attempt> <config-sha256> "<checkout>" <port> true
```

Pierwsze polecenie wymaga zatrzymanego backendu (`Exited (0)`, bez OOM, ten sam
kontener, który zapisał wynik, zatrzymany po jego zapisie), drzewa procesów
`drained` z tego uruchomienia, pustego magazynu zaakceptowanych runów i
działającego oryginalnego helpera lease. Zapisuje dowód
`pre-mutation-release-proof.json` i terminal `failed-confirmed`
(`activation_state: not-admitted`); marker aktywacji pozostaje `started`.
Nie ponawia skryptu i nie zmienia danych sesji. Inny błąd, uruchomiony backend
lub zaakceptowany run pozostawiają kwarantannę. Trasa na żywej grupie:
**NOT VERIFIED**.

Przepełnienie wyjścia helpera podczas odczytu flag startupu ma osobną,
ograniczoną trasę zachowującą historię terminalnych runów:

```bash
just docker-dev-reconcile-helper-output "<checkout>" <activation-attempt>
just docker-dev-reconcile-helper-output "<checkout>" <activation-attempt> true <plan-sha256>
```

Domyślny preview niczego nie zatrzymuje. Apply wymaga niezmienionego planu,
dokładnego zapisanego HTTP 500 dla limitu 1048576 bajtów, pustej aktywnej sesji,
terminalnych katalogów zadań, zwolnionych lease i dowodu braku `RunIntent`
tego żądania we wszystkich zachowanych runach. Ta trasa nie zmienia warunków
starszego `docker-dev-release-unknown-activation`.

Historyczna aktywacja, która przed tą zmianą zapisała HTTP 500 `internal_error`
z `failed to deserialize SceneDocument response` i nieznanym polem
`compute_resources` w `SceneStudyState` (`line 1 column 12321`), nie jest
przeklasyfikowywana automatycznie. Ta trasa dopuszcza wyłącznie dokładną starą
odpowiedź: identyczne pola `error` i `message`, pełną listę oczekiwanych pól
historycznego `SceneStudyState` z rewizji `1c5c6c0a09faf499040b720bb2f6f5b962ee8ea0`
oraz dokładną pozycję błędu. Inne błędy parsera i inne nieznane pola pozostają
w kwarantannie. W bieżącym API deterministycznie niepoprawna odpowiedź
`SceneDocument` jest HTTP 422; kod
`docker_startup::activate_current_live_startup` ładuje i deserializuje dokument
przed utworzeniem placeholdera live, publikacją stanu sesji i akceptacją
`RunIntent`. Historyczny wariant używa tych samych pinów, preview/CAS, sprawdzenia
wszystkich zachowanych runów, drainu i zwolnienia wyłącznie przez pierwotnego
helpera. Nie ponawia żądania ani nie czyści historii lub `active`.

Operator zapisuje trwały intent przed SIGTERM. Nie wysyła SIGKILL; po przerwanej
obserwacji wznowienie wymaga tego samego planu i tej samej inkarnacji backendu.
Jeżeli backend nadal działa, ponownie sprawdza brak aktywnej sesji przed sygnałem.
Po zatrzymaniu wymaga `Exited (0)`, native `drained`, ponownego sprawdzenia
magazynu i niezmienionej historii. Dopiero wtedy publikuje dowód
`terminal-history-output-proof.json` i pozwala oryginalnemu helperowi zwolnić
jego techniczny lease. Oryginalny marker `started`, receipt i wszystkie wyniki
pozostają zachowane; żądania startupu nie wolno ponawiać. Następny zarządzany
`docker-dev` może wznowić zatrzymaną grupę z zachowanym storage, bez fresh-state.
Przypadek z 14 historycznymi terminalnymi runami zweryfikowano w runtime;
pozostałe stany nadal podlegają opisanym odmowom i testom fail-closed.

Startup odczytuje teraz tylko `interactive_session_requested` i `wait_for_solve`
przez wewnętrzne `export-run-config --runtime-flags-only`. Dokument sceny nadal
przenosi odwołania do plikowych stanów magnetyzacji. Pełne wektory nie trafiają
do wyjścia helpera służącego wyłącznie odczytowi tych flag; limit 1 MiB i limit
czasu pozostają bez zmian. Lekki test regresji obejmuje 18528 wektorów i
nieprawidłowy kontener metadanych; odbiór tej zmiany przez przebudowane API
wymaga osobnego dowodu managed runtime.

Każde jawne wywołanie otrzymuje nowy domyślny `request_id` w postaci
`docker-volume-<uuid>`, zapisany w receipcie przed wysłaniem żądania. Dzięki temu
ten sam plik może posłużyć do kolejnej symulacji. Jawny `request_id` pozostaje
stabilnym kluczem idempotencji i odtwarza wynik tego konkretnego żądania.
Nieznany wynik wcześniejszej operacji nadal blokuje nowe wywołanie. Nowe żądanie
przechodzi przez istniejącą walidację pustego Workspace po potwierdzonym
archiwizowaniu poprzedniego modelu. Prywatna operacja retirement nie tworzy
RunIntent i nie wywołuje Solve. Jej trwały intent w control volume wiąże dokładne
session/run oraz wejścia operacji; niezmienne archiwum projektu trafia do
session store, obok danych użytkownika. Ponowienie tej samej operacji kończy
wyłącznie archiwizowanie. Nie ponawia startupowego POST ani Solve po nieznanym
wyniku. Nie używaj ponownie ID, którego receipt ma stan `unknown`.

Potwierdzona odmowa przy aktywnej symulacji zamyka własną operację bez mutacji
modelu. Utrata odpowiedzi po wysłaniu retirement zachowuje blokadę i dokładne
piny do reconciliacji. Nowa instancja API wymaga bieżącego zakresu żądania oraz
hasza i oryginalnego zakresu niezmiennego archiwum. Nie usuwaj markerów ręcznie.
Ta ścieżka wymaga jeszcze kwalifikacji runtime: **NOT VERIFIED**.

Nieznany wynik operacji zachowuje zasoby i blokadę do jawnego rozstrzygnięcia.
Nie usuwaj ręcznie `active`, pakietu ani lease, aby wymusić kolejny build.
Jeżeli host utraci obserwację już po `READY`, a zarządzany stop potwierdzi
zatrzymanie tego samego backendu po nieudanym native runtime, odtworzenie grupy
może wykonać wyłącznie przypiętą reconciliację aktywacji. Sprawdza ona UUID
aktywnej operacji, niezmieniony receipt `outcome-unknown-resources-retained`,
source/config/image/backend, etykiety i polecenie oryginalnego helpera oraz
`READY`/`LOGGED`. Helper dostaje techniczny terminal i sam usuwa `active` oraz
zwalnia blokadę. Oryginalny receipt i marker pozostają nienaruszone, a
`activation/unresolved.json` w control volume trwale blokuje nowe aktywacje i
Solve; nie jest to dowód wyniku symulacji ani zgoda na ponowienie skryptu.
Jeżeli oryginalny helper został już usunięty przez demona, ten wariant nie
przejmuje go na podstawie timeoutu: wymaga osobnego dowodu `inspect`/`ps`, że
jego dokładna nazwa jest nieobecna, a nowy krótkotrwały helper wykonuje pod
`operation.lock` transakcję CAS na `active` i pierwotnym receipcie. Zmieniony
marker, obca zajęta nazwa, cudzy lock lub niezgodny receipt pozostawiają
quarantine i zasoby bez ręcznego czyszczenia.
Launcher przyjmuje wynik dopiero po zdarzeniu `handoff` z bieżącego uruchomienia
kontenera i zgodnym hashu receipt/provenance. Stary udany pakiet nie dowodzi
zakończenia nowego startu. Nieoczekiwany restart kontenera między publikacją
pakietu a gotowością API również przerywa obserwację.

Kopia postępu w konsoli jest diagnostyczna. Rozłączenie stdout (`BrokenPipeError`,
`EINVAL` lub `EBADF`) wyłącza tę kopię i nie przerywa kontrolera ani potwierdzenia
storage Windows. Log w wolumenie kontrolnym i trwałe receipty pozostają wymagane;
błąd ich zapisu nadal przerywa operację. Zakończenie samego procesu kontrolera
pozostaje odrębną utratą obserwacji i wymaga rozstrzygnięcia stanu.

### Browser QA istniejącej grupy

Po uruchomieniu zdrowej grupy można wykonać kontrolę Home, sesji i WebGL przez
obraz Playwright przypięty do digestu:

```powershell
just docker-dev-browser-qa "$source" 3197
```

Kontrola wymaga istniejącego control volume, dokładnie jednej zdrowej pary
`backend`/`frontend`, zgodnych receiptów źródła i portu oraz przypiętego
subpath `private/frontend`. Nie tworzy brakującego control root, nie naprawia
named volume i nie restartuje usług. Domyślny limit pracy przeglądarki wynosi
180 sekund, a osobny limit pobrania brakującego obrazu wynosi 1800 sekund;
parametry `timeout` i `pull_timeout` są ostatnimi argumentami pozycyjnymi
recepty, po `browser_image`; opcjonalne `saved_playback_item_id` jest kolejnym
argumentem. Nieudane lub
niejednoznaczne kontrole kończą się zachowaniem zasobów i wymagają ręcznego
przeglądu receiptu operacji.

Kontrolę odtwarzania zapisanego wyniku można jawnie skierować na istniejący,
zarejestrowany workspace item. Podaj jego dziesiętny identyfikator jako ostatni
argument recepty:

```powershell
just docker-dev-browser-qa "$source" 3298 "" 180 1800 "<item-id>"
```

Ta odrębna próba uruchamia przypięty harness w tym samym zarządzanym, tylko do
odczytu kontenerze Playwright. Nie instaluje przeglądarki na hoście i nie
uruchamia Solve ani Compute Fields. Receipt zapisuje identyfikator oraz SHA-256
źródłowego harnessu, a wynik potwierdza odczyt payloadów ramek, widoczny canvas,
żywy kontekst WebGL i stabilność Inspectora oraz kamery. Tryb SwiftShader jest
dowodem przeglądarki, nie dowodem sprzętowego GPU ani fizyki FEM.

Osobny scenariusz `--inspector-ack` sprawdza stabilność Inspectora podczas
rzeczywistego PATCH i ACK. Wymaga przygotowanego, oczekującego modelu
`examples/airbox_inspector_mixed.py`. Uruchom go dla zdrowej grupy:

```powershell
python -B scripts/docker_dev_browser_qa.py --repo-root "$source" --source-root "$source" --port 3197 --inspector-ack
```

Próba przypina sesję i obiekt `mixed_p1_box_prism`, zmienia jego nazwę na
unikalną wartość testową i potwierdza przywrócenie nazwy przez API. Wynik
obejmuje zachowanie węzła, fokusu i scrolla, dostępność pól, budżet żądań,
rewizje obu ACK oraz hashe harnessu i bibliotek. Przywracanie używa aktualnej
rewizji i własnej nazwy testowej. Konflikt sesji, obca zmiana nazwy albo
niepotwierdzony wynik zapisuje nieudaną próbę wymagającą odczytu obiektu przed
kolejnym uruchomieniem. Scenariusz ma własny trwały wynik i wyklucza pozostałe
tryby Browser QA w tej samej operacji.

## Budżet backendu podczas trwającego startu

`increase-resources` zwiększa RAM i CPU dokładnie wskazanego backendu przed
uruchomieniem API, bez odtwarzania kontenera i bez powtarzania skryptu. Wymaga
aktywnej próby `development`, jej uwierzytelnionego helpera i tego samego
zarejestrowanego checkoutu. Domyślnie pokazuje plan bez zmiany limitów:

```powershell
python -B scripts/docker_dev.py --repo-root <main> increase-resources `
  --source-root <source> --attempt <development-uuid> `
  --backend-container-id <full-container-id> --backend-memory-gib 128 --backend-cpus 16
# Zastosowanie tego samego zakresu: dodaj --apply.
```

Zmniejszenie limitów ani aktualizacja działającego solvera nie są obsługiwane
przez tę komendę. Przed zmianą helper krótko wstrzymuje przypięty proces
startowy; jeśli jego bramka cgroup już opublikowała request, odrzuca zmianę.
Proces zostaje wznowiony po potwierdzeniu nowych limitów. Przed wysłaniem zmiany
EOF/watchdog zwalnia pauzę; po uzbrojeniu aktualizacji nieznany wynik zachowuje
zatrzymany startup i zapisane dowody, blokując wejście do gate. Niezależny
hostowy finalizer wznawia przypięty proces również po śmierci helpera, jeśli
aktualizacja jest potwierdzona albo nie została wysłana. Jednoczesna utrata
hostowego kontrolera i helpera może pozostawić startup zatrzymany; nie jest
to dowód zakończenia procesu i wymaga obserwacji/reconciliation jego intentu.
Zapas swapu ponad RAM pozostaje taki sam. Budżet nie może przekraczać pojemności
Docker VM, a planowana różnica RAM musi pozostawić co najmniej 16 GiB
aktualnie dostępnej pamięci. Sam limit nie rezerwuje pamięci ani CPU dla runu.

W rootless Podmanie po uruchomieniu usług launcher czyta stan
`starting-services`. Porównuje zapis silnika, oryginalny kontener,
czas jego startu, polecenie kontrolera oraz bieżącą rewizję rezerwacji
miejsca. Brak któregoś dowodu blokuje operację. Przed wstrzymaniem procesu
ponownie sprawdza zapas RAM. Rezerwacja miejsca na dysku i dostępność
RAM są niezależnymi warunkami.

Kontener, obraz, sesje, dane, cache i pierwotne receipty pozostają zachowane.
Nowy receipt jest zapisywany pod `development/attempts/<uuid>/resource-increases`.
Profil `backend/resource-budget.json` wskazuje surowy hash tego receipt i jest
stosowany przy kolejnych startach wyłącznie w tym samym control namespace.
Nierozstrzygnięty wcześniejszy intent blokuje następne zwiększenie, zamiast
automatycznie ponawiać `docker update`. Limit 200 GiB wymaga VM większej niż
200 GiB z zapasem dla innych usług; komenda nie restartuje Docker/WSL ani innych grup.
Odbiór uruchomienia API, meshu i solvera jest osobnym dowodem.

## Przywrócenie zapisanego budżetu po odmowie cold startu

Wariant `cold-memory-increase-restore-stored-budget` dotyczy jednej grupy DEV,
w której nowy start utworzył wyłącznie diagnostyczne API, ponieważ konfiguracja
żąda większego RAM niż zachowana polityka group ledgeru. CPU, GPU, storage,
host, topology, revision i epoch muszą być identyczne. Historyczny runtime musi
mieć uwierzytelniony idle-drain; same wpisy `released` ani brak PID nie stanowią
wystarczającego dowodu. Gotowość rzeczywistego odtworzenia pozostaje
**NOT VERIFIED** do zakończenia operacji i kontroli nowego API.

Podgląd używa aktualnej failed-development próby, jej konfiguracji, kontenera,
obrazu oraz osobnego historycznego idle-drain:

```bash
python3 -B scripts/docker_dev.py --repo-root <source> stop-preowner-policy-volume \
  --variant cold-memory-increase-restore-stored-budget \
  --source-root <source> --attempt <failed-development-uuid> \
  --config-sha256 <compose-sha256> --backend-container-id <full-container-id> \
  --image-id <sha256:image-id> --drain-attempt <successful-idle-drain-uuid>
```

Apply wymaga tych samych pinów, `--apply` oraz
`--expected-plan-sha256 <preview-sha256>`. Kontrola ponownie uwierzytelnia
historyczny native drain, bieżący failure fence i incarnation, release proofs,
wszystkie lokalne lease, terminalne katalogi runów, wolny OWNER.lock i inventory.
Read-only mount ledgeru zachowuje rzeczywisty volume subpath z HostConfig.
Nieznany lub aktywny konsument blokuje mutację.

Operacja zatrzymuje bieżący backend diagnostyczny przez SIGTERM i ograniczoną
obserwację bez SIGKILL. Frontend pozostaje uruchomiony. Zachowuje oryginalny
native drain, ledger, rezerwacje, lease, sesje i wyniki; nie wykonuje Solve.
Nowy typed journal wiąże intent, plan i terminal operacji. Przerwanej operacji
nie zastępuje nowy Stop ani usunięcie markerów: wymaga kontynuacji dokładnego
intentu, bez ponownego sygnału i z idempotentną publikacją. Kontynuacja używa
tej samej komendy i wszystkich pierwotnych pinów oraz `--apply`,
`--expected-plan-sha256 <preview-sha256>` i
`--continue-intent-sha256 <intent-sha256>`. Obserwuje ten sam backend;
nie wysyła ponownego sygnału. Nieznany wynik nadal zachowuje blokadę i dowody.

Istniejące `recreate-volume` konsumuje uwierzytelniony journal i przywraca
budżet wynikający z zapisanej polityki oraz historycznego Compose. Dotyczy to
tej grupy; globalny `.env` pozostaje bez zmian. Uwierzytelniony pin ma pierwszeństwo przed globalnymi ustawieniami
backendu i saved-budget. Pojemność sprawdza się dla efektywnego budżetu
przed końcowym hashem Compose. Jego pochodzenie jest
zapisane w receipcie i ponownie uwierzytelniane podczas kolejnego retained startu.
Nie powstaje fikcyjny receipt zwiększenia zasobów ani nowy ledger. Wymagany
native contract, explicit untracked inputs i brak startup Solve pozostają
przypięte. Zdrowe API, bieżący native owner i fizyczne wykonanie solvera są
oddzielnymi bramkami; pozytywny preview nie dowodzi ich ukończenia.

Po zatrzymaniu wariantu `post-drain-foreign-writer` użyj
`recreate-volume --fresh-state --retire-only --drained-writer-stop-sha256 <SHA-256 journalu>`.
Jeżeli przekroczenie czasu pierwszego odczytu `namespaces/current.json` pozostawiło
pomocnik w stanie `Created`, przekaż również `--pending-namespace-read <pełny ID>`.
Launcher sprawdza jego źródło, obraz, komendę i montowanie, dokańcza pierwotny
odczyt i zapisuje kod wyjścia w receipcie archiwizacji.

### Odmowa po bezpośrednim odtworzeniu usług ze zmianą CPU i RAM

Gdy po udanym `stop-volume` i zachowującym dane `recreate-volume` sama próba
`development` kończy się odmową polityki zasobów, zastosuj
`cold-recreate-restore-stored-budget`. Użyj poniższego polecenia podglądu
z identyfikatorami bieżącej próby, historycznego zatrzymania oraz odtworzenia.

```bash
python3 -B scripts/docker_dev.py --repo-root <source> stop-preowner-policy-volume \
  --variant cold-recreate-restore-stored-budget \
  --source-root <source> --attempt <failed-development-uuid> \
  --config-sha256 <compose-sha256> --backend-container-id <full-container-id> \
  --image-id <sha256:image-id> --drain-attempt <successful-idle-drain-uuid> \
  --recreate-attempt <completed-historical-recreate-uuid>
```

W tym wariancie bieżący dokument `development`, jego terminal i receipt muszą
być identyczne. Identyfikator kontenera musi zgadzać się z dowodem cgroup tej
próby. Parametr `--resume-attempt` jest zabroniony. Obowiązuje opisana niżej
weryfikacja projekcji limitów CPU i RAM z historycznego stanu CAS, ciągłości
sesji oraz braku aktywnych zadań. Przed zastosowaniem sprawdź wynik podglądu.
Powtórz wyłącznie potwierdzony plan z `--apply --expected-plan-sha256 <sha256>`,
następnie użyj `recreate-volume` z zachowaniem stanu. Przywracany jest
poprzedni budżet tej grupy. Zwiększenie limitów nadal wymaga osobnego
uzgodnienia z polityką rejestru.

### Odmowa po wznowieniu nieudanego buildu

Wariant `cold-resume-restore-stored-budget` obejmuje odmowę polityki podczas
`resume` po nieudanym development buildzie. Parent development pozostaje
niezmienny; aktualne container ID, StartedAt, cgroup-ready i odmowa pochodzą
z osobno uwierzytelnionego, bieżącego terminala resume. Zakończony native drain
może należeć do iteracji, której późniejszy rebuild się nie powiódł. Wtedy
wymagany jest również zakończony retained recreate, który usunął dokładnie
historyczną parę kontenerów i zachował state root.

```bash
python3 -B scripts/docker_dev.py --repo-root <source> stop-preowner-policy-volume \
  --variant cold-resume-restore-stored-budget \
  --source-root <source> --attempt <parent-development-uuid> \
  --resume-attempt <failed-resume-uuid> \
  --config-sha256 <compose-sha256> --backend-container-id <full-container-id> \
  --image-id <sha256:image-id> --drain-attempt <drained-then-failed-rebuild-uuid> \
  --recreate-attempt <completed-historical-recreate-uuid>
```

Dozwolona różnica polityki obejmuje CPU i RAM wynikające z Compose oraz
rzeczywistych limitów cgroup. SHA topologii musi dać się odtworzyć z dokładnego
snapshotu CAS ledgeru i zmiany wyłącznie quota CPU. Serializacja odpowiada
`CanonicalInventory` Rust. Affinity, fizyczna topologia CPU/GPU, host, epoch,
revision i pozostałe budżety pozostają identyczne. Nieznana hierarchia cgroup,
brak CAS, zmieniony owner/lease/run lub niezgodny hash odmawia operacji.

Apply oraz kontynuacja używają wszystkich tych samych pinów i parametrów
opisanych wyżej. Journal wiąże także resume i historyczny recreate; nie daje
uprawnienia do odzyskania ownera. Kolejne odtworzenie korzysta ze zwykłego
`recreate-volume`, bez `fresh-state` i bez skryptu aktywującego Solve.
Zachowuje zapisany budżet, native contract i allowlist wejść. Późniejszy
konsument budżetu weryfikuje archiwalne receipty drain/recreate; nowy poprawnie
uruchomiony owner nie musi nadal mieć stanu historycznego `drained`.

## Zatrzymanie zbędnej kontroli rollbacków przed API

Gdy opublikowany pakiet jest gotowy, lecz stary helper nadal sprawdza rollbacki,
`stop-pre-api-start` może utworzyć checkpoint i zakończyć wyłącznie własny start
przed API, zachowując przyjęty model i istniejący kontekst pierwszego pre-ACK:

```powershell
python -B scripts/docker_dev.py --repo-root <main> stop-pre-api-start `
  --source-root <main> --attempt <development-uuid> --backend-container-id <full-id>
# Odczytowy podgląd powyżej; zastosowanie: dodaj --apply.
```

Nie służy do zatrzymywania API, solvera ani aktywnego builda. Wymaga jednego
czytanego artefaktu starego backupu, zakończonej publikacji pakietu, niezmienionego
owner/process/config i held runu bez start_release. Nie zmienia historycznych
receiptów, ownera, konfiguracji, katalogu ani limitów. Zachowuje intent i wynik
w `development/attempts/<uuid>/pre-api-stop`; pierwotny kontroler kończy własną
operację po faktycznym wyjściu backendu. Dopiero terminal `failed-confirmed` i
potwierdzony stop pozwalają właściwemu launcherowi odtworzyć usługę z nowym
helperem, bez nowego `--script`. Nieznany wynik wymaga obserwacji istniejącego
intentu; komendy nie należy ponawiać. Szczegóły i granice: ADR0066.
Jeżeli proces już zakończył się dokładnym exit143, lecz publikacja końcowego
receipt została przerwana, `--finalize` zamiast `--apply` ponownie obserwuje
ten sam zapisany intent pod nowym lease i może dokończyć wyłącznie receipt.
Nie wysyła sygnału i wymaga terminalnego `failed-confirmed` pierwotnej próby.
`--resume-unissued` służy wyłącznie do zwolnienia pauzy po przerwaniu polecenia
przed intentem: wymaga braku nazwanego publishera i samego intentu, oryginalnego
kontrolera oraz świeżych dowodów. Nie wznawia nieznanego lub wydanego stopu.

Jeżeli ręczny restart zakończył się już błędem zamykania manifestu źródeł
przed build/API, zamiast wysyłać stop użyj odrębnego checkpointu:

```powershell
python -B scripts/docker_dev.py --repo-root <main> checkpoint-pre-api-failure `
  --source-root <main> --attempt <failed-development-uuid> --backend-container-id <full-id>
```

Ta komenda zapisuje jedynie dowód istniejącego exit2 i dokładne logi capture-only,
sprawdzając niezmieniony pierwszy kontekst pre-ACK i held run. Nie powtarza
skryptu. W razie przerwanej publikacji `stop-pre-api-start --finalize` rozpoznaje
ten odrębny wariant i domyka receipt również bez sygnału. Następnie zwykła
`recreate-volume` zachowuje model, cache i dane. Przed capture wstrzymaj zapisy
źródeł do czasu potwierdzenia spójnego cienia; restart z Docker Desktop może
zbiec się z edycją hosta i nie jest dowodem ukończonego buildu ani API.

### Zachowanie profilu urządzeń przy odtwarzaniu

Odtwarzanie zachowuje zarówno żądany tryb `auto/required/disabled`, jak i
zweryfikowany wcześniej dostęp `gpu/cpu`. Dla zachowanego GPU launcher wymaga
świeżego dowodu hostowego i kontenerowego przed zatrzymaniem lub usunięciem
usług, a następnie przed nowym startem. Błąd probe lub nieznany wynik nie
powoduje przejścia na CPU. Nowa grupa nadal może rozstrzygnąć `auto` do CPU.
Nie zmienia to polityki istniejącego ledgera.

`recreate-volume` rozpoznaje także wąski przypadek następcy, który po poprawnym
buildzie zakończył się przed API na błędzie `stored host resource policy differs
from explicit ledger configuration`, ponieważ `auto` zmieniło dostęp GPU na CPU.
Osobny witness wiąże dokładny terminal, logi i namespace następcy z poprzednim
ukończonym odtworzeniem, oryginalnym dowodem afterReady oraz niezmienionymi
OWNER/config/process. Wszystkie zasoby muszą być Released; nowy skrypt startowy
jest zabroniony. Witness i obie usługi są ponownie sprawdzane pod blokadą.
Oryginalny kontekst restartu pozostaje identyczny, a nowy start wymaga GPU.

Ta ścieżka nie resetuje ownera, nie migruje ledgera i nie powtarza Solve.
Celowo nie udaje recovery po usunięciu namespace: przerwane odtworzenie
wymaga osobnego przeglądu zachowanych dowodów. Zwykłe uruchomienie tej samej
komendy nie zastępuje brakującego potwierdzenia.

## Granica zapisu i retencja

Daily DEV ma jeden stabilny prywatny `BuildControl.volume` na grupę:
dotychczasowy root control/lock/namespace oraz subpaths `private/backend`,
`private/frontend` i `private/ledger` zgodnie z [ADR 0076](../adr/0076-single-private-volume-per-dev-group.md).
Shared Cargo/pnpm/packages i image/BuildKit pozostają poza tym prywatnym volume.
Fingerprint ABI/toolchain nadal weryfikuje cache; nie zmienia nazwy volume.
Rebuild może inwalidować tylko zastąpione cache pod blokadą. Control, ledger,
checkout, sesje i wyniki nie należą do rebuild wipe. Zachowaj current + jeden
zweryfikowany rollback do udanej publikacji. Migracja dotyczy jednej
stopped/drained grupy naraz; stare zasoby pozostają do archiwizacji i kontroli
referencji. Kontrakt nie potwierdza runtime: mounty i implementacja pozostają
**NOT VERIFIED**.
Retencję `.fullmag-build` po rzeczywistej kompilacji, brak cleanupu przy cache-hit,
failed-generation limit i pełny rebuild po zmianie źródeł określa ADR 0076;
nie traktuj historycznych opisów incremental output jako aktualnego kontraktu.

| Dane | Miejsce |
| --- | --- |
| Cargo/CMake, cień źródeł, log Make, CUDA cache | `private/backend` w `BuildControl.volume` |
| Pakiet, kandydat, current/rollback | Shared packages volume, namespace `groups/<unit_key>` |
| pnpm, Next, metadata workspace, next.log | `private/frontend` w tym samym `BuildControl.volume` |
| Konfiguracje, provenance, receipty, locks, namespace | Dotychczasowy root `BuildControl.volume` |
| Ledger DEV | `private/ledger` w tym samym volume, mount `/host-ledger` |
| Warstwy zależności/helperów | Docker image store / BuildKit |
| Sesje, wyniki, ustawienia, historia, ledger | skonfigurowany storage hosta Windows albo Linux/WSL |

### Archiwizacja metadanych zakończonej aktywacji

`scripts/docker_activation_history.py` kwalifikuje jeden zamknięty rekord przez
preview i zastosowanie dokładnego `--plan-sha256`. Przenosi metadane do historii;
zachowuje sesję, Zarr, sąsiedni skrypt i eksport provenance. Nie zwiększa limitu
aktywnych rekordów, nie odtwarza Solve i nie omija pinów recovery ani blokad
współdzielonych z natywnymi writerami.

Ścieżka `storage(output_dir=...)` może być literalnym stringiem albo nazwą
jednej modułowej stałej z takim literałem. Parser nie wykonuje skryptu.
Odrzuca wyrażenia, aliasy, wielokrotne lub warunkowe przypisania, ponowne
wiązanie nazwy i wildcard imports. Nadal wymaga jednego wywołania `storage`
i kanonicznej ścieżki Zarr pod `/user-data`. Źródło musi odpowiadać oryginalnemu
hashowi aktywacji, a zachowany wynik przechodzi osobną walidację runu.

Historyczny rodzic `failed-confirmed` z zachowanym dokładnym config pinem
wymaga dodatkowo obu argumentów `--historical-runtime-witness` oraz
`--historical-runtime-witness-sha256`. Pierwszy wskazuje dokładny rekord
`resume/attempts/<id>/terminal.json` albo `iteration/attempts/<id>/terminal.json`,
drugi jego surowy SHA-256. Terminal i sąsiedni `receipt.json` muszą być zgodne,
dotyczyć tego samego rodzica, backendu, obrazu, źródeł, grupy, namespace,
wolumenu i `state_root`. Poprawne wznowienie musi następować po nieudanym
starcie, a kończyć się przed aktywacją; stop-only nie jest takim dowodem.
Oba rekordy są przypięte w planie i ponownie sprawdzane przed apply.
To kwalifikacja historycznych mountów, a nie dowód biblioteki użytej w dawnym
runie. Brak świadka, niezgodne piny lub niekompletny wynik nadal blokują
archiwizację. Dla rodzica `succeeded` świadek nie jest używany.

Źródła są readonly. Krótkie helpery utrzymania należą do tej samej grupy;
nie budują ani nie uruchamiają aplikacji i nie mają Docker socketu.
Kontrakt jednego prywatnego volume wymaga, by helper utrzymania widział tylko
zweryfikowane subpaths i mounty potrzebne operacji, bez sieci, writable rootfs
ani bindów hosta. Opisane niżej uprawnienia trzech historycznych named volumes
są dowodem starego układu; nie dowodzą jeszcze implementacji nowej topologii.
Inicjalizator control-volume ma dodatkowo `FOWNER`; przejmuje wyłącznie znane
katalogi metadanych, bez rekurencyjnej zmiany właścicieli. Kanoniczny helper
bootstrap otrzymuje `DAC_OVERRIDE` tylko dla operacji na tym samym wolumenie,
aby zachować odczyt i atomowy zapis rekordów należących do UID backendu.

Launcher mierzy wolne miejsce w VM oraz na fizycznym wolumenie Windows pod
rozwiązanym katalogiem danych Docker Desktop. Rzeczywisty BuildKit build
oraz operacja budowania i startu aplikacji wymagają 32 GiB wolnego miejsca.
Pakietowy preflight dodatkowo szacuje miejsce na kandydata i rollback.
To rezerwa operacyjna, nie quota ani gwarancja rozmiaru zimnego buildu.

Sprawdzenie i ponowne użycie istniejących obrazów toolchaina oraz wrapperów
może użyć niższego budżetu kontrolnego: 1280 MiB, wyprowadzonego z limitów
logów i dokumentów. Wymaga zgodnego digestu wejść, grupy, control volume oraz
lokalnego immutable image ID; wrapper sprawdza także przypiętego rodzica
oraz etykiety obrazu. Brak zgodnego cache powoduje świeży pomiar i wymaga
pełnych 32 GiB przed BuildKit. Niższy budżet nie dotyczy operacji development.

Na zimnym hoście obraz pomocniczy musi być dostępny przed pomiarem
wolumenu control. Dla rootless Podmana launcher sprawdza system plików
`graphRoot` przed pobraniem tego obrazu i przed rzeczywistą budową obrazów.
Porównuje tożsamość magazynu i otwartego katalogu. Z liczników silnika
oraz liczby bloków dostępnych dla użytkownika przyjmuje mniejszą wartość.
Wymaga co najmniej 32 GiB i 256 dostępnych inode. Brak spójnego pomiaru
zatrzymuje tę operację. Sprawdzenie trafienia lokalnego obrazu nie wymaga
nowego transferu. Potwierdzenie podaje `podman_graph_before_pull` po
zimnym pobraniu oraz `filesystem_before_build.podman_graph_root` przy
budowaniu obrazu. Próba odrzucona przed pobraniem nie tworzy wolumenu.

Ten pomiar nie określa zużycia samych obrazów ani miejsca w niezależnym
katalogu tymczasowym, w innym magazynie lub na nośniku nadrzędnym WSL.
Dla Docker Desktop na Windows osobny odczyt przed pobraniem obejmuje
fizyczny nośnik danych. W ścieżce Docker Desktop z Linux/WSL pomiar
wewnątrz VM jest możliwy dopiero po uzyskaniu obrazu pomocniczego.

Log Make i next.log mają limit 64 MiB; nadmiar trafia do ograniczonego drivera
Docker `local` (3 pliki po 10 MB na usługę). Pełny next.log wymaga jawnego
przeglądu przed następnym startem. Log operacji ma limit 32 MiB, dokument 8 MiB,
liczba prób jednej fazy i archiwów metadanych pakietu jest ograniczona do 64.
Wyczerpanie budżetu zatrzymuje dalszy zapis, zachowując dowody.

Polityka pakietów zachowuje current i jeden zweryfikowany rollback do udanej
publikacji nowego pakietu; ostatni dobry pakiet pozostaje do końca kompilacji i
walidacji następcy. Zastąpiony cache backend/frontend można czyścić wyłącznie
w jego subpath pod blokadą. Wpis ADR 0061 o odroczeniu retencji jest historyczny
i superseded przez [ADR 0076](../adr/0076-single-private-volume-per-dev-group.md).
Zgodność źródeł z tym kontraktem i runtime retencji pozostają **NOT VERIFIED**.
Nie ma automatycznego globalnego GC BuildKit, starych obrazów ani nieaktywnych
grup. Ich usunięcie wymaga osobnego planu właścicieli/referencji i autoryzacji.
Samo usunięcie kontenera nie odzyskuje wolumenów ani fizycznego VHDX.

W aktywnej grupie Podmana polecenie
`just docker-dev-control-checks "$PWD" storage-lifecycle` uruchamia w backendzie
testy kontraktów magazynu. Krótsze zakresy to `storage-p0` dla ochrony danych
i zamknięcia grup, `storage-p1` dla rozmiaru pakietów, `storage-p2` dla trafień
cache, `storage-p3` dla rezerwacji i retencji oraz `storage-p4` dla zapisów
i artefaktów testów. Zakres `all` uwzględnia te moduły bez powtórzeń.
Każdy zakres ma osobny wynik `verification/interpreted-<zakres>-checks.json`.
Podman rezerwuje 32 GiB na operację weryfikacji, również dla testów w trybie
offline. Utrata potwierdzenia zakończenia procesu w kontenerze zachowuje
rezerwację. Próby wielu grup i awarii wymagają osobnego
[izolowanego magazynu Podmana](../architecture/fullmag-dev-storage-progress.md).

`just docker-dev-control-checks <source>` w domyślnym zakresie uruchamia
interpretowane regresje launcherów w istniejącym backendzie. Zakres
`live-observation-contracts` kompiluje i wykonuje w tym samym backendzie testy
kanału publikacji live z binarium `fullmag-api-accepted-worker`, pod istniejącą
blokadą buildu i w prywatnym targetcie weryfikacji. Polecenie oraz hashe źródeł
są zapisane w receipcie; test używa wyłączonych danych debug i incremental.
Wynik potwierdza wykonanie testów źródeł kanału live. Publikacja nowego pakietu i sprawdzenie
aktualizacji pól/statusu w przeglądarce wymagają osobnych dowodów runtime.
Zakres `just docker-dev-control-checks <source> fem-lagrange-cpu-sweep-contracts`
wykonuje dwa testy natywne FEM CPU z funkcją `fem-native`. Sprawdza zgodność
przebiegu z osobnymi rozwiązaniami i zatrzymanie oraz ochronę niepełnej publikacji.
Wymaga zdrowego backendu, czystego commita i zgodnego pakietu. Receipty zachowują
tożsamość bibliotek i wyniki obu dokładnie wskazanych testów.

Zakres `fdm-cuda-single-layer` uruchamia w stałym backendzie dwie regresje
na GPU. Sprawdza kształt FFT, zgodność pola i energii z referencją CPU oraz
pamięć podglądu i pełne snapshoty pola. Wymaga zdrowego backendu, czystego
commita i zgodnego pakietu. Polecenie
`just docker-dev-control-checks <source> fdm-cuda-single-layer`
zapisuje tożsamość pakietu, urządzenia i wyniki w wolumenie grupy.

Polecenie `just docker-dev-control-checks <source> analyze-model-contracts`
sprawdza modele analityczne w Rust, buduje rozszerzenie PyO3 w prywatnym katalogu
testów backendu i porównuje jego wyniki z odpowiedziami działającego API v2.
Wymaga czystego commita i zgodnego pakietu przed testami i po nich.
Pominięcie testu Pythona przerywa weryfikację. Wynik dotyczy modeli
analitycznych. Wykonanie solverów FDM i FEM oraz kontrola widoków w przeglądarce
mają oddzielne testy.

Zakres `just docker-dev-control-checks <source> static-field-probes` sprawdza
odczyty w zadanym stanie bez kroku integratora. Weryfikuje tożsamość bibliotek
FDM i FEM oraz modułu `_fullmag_core.so`. Dla sześcianu 2×2×2 uruchamia
importer, generator wariantów i wykonawcę FullMagValid z FDM CPU FP64 oraz
FDM GPU FP32 w trybie ścisłym. Weryfikator portalu sprawdza dziewięć składowych
pola względem próbek solvera. Log zawiera skróty SHA-256 wygenerowanych skryptów,
urządzenie, precyzję i wartości w teslach. Osobne testy Rust kontrolują wykonanie
operatorów na GPU i porównują pola FEM na siatce z dwóch czworościanów. Zakres wymaga
czystego commita, zgodnego pakietu, CUDA i natywnego rozwiązywania problemu
Poissona na GPU. Na pojedyncze polecenie Cargo w tym zakresie launcher
przewiduje do dwóch godzin ze względu na kompilację w osobnym katalogu.
Testy Pythona i odczyt stanu GPU zachowują limit 30 minut na polecenie.
Porównanie FEM na małej siatce nie dowodzi zbieżności dla
sześcianu z otwartą granicą.

Zakres `fem-live-control-contracts` sprawdza przekazanie żądania Stop przez
obserwatora do wykonawcy FEM na granicy zaakceptowanego kroku. Obejmuje sygnał
ustawiony przed callbackiem lub przez sam callback, publikację kroku przed Stop
oraz zachowanie Continue/Pause/Stop bez sygnału. Są to testy źródłowe przekazania
sterowania; nie potwierdzają zatrzymania działającego procesu, zbieżności ani
publikacji accepted checkpointu po anulowaniu.

Zakres `fem-preparation-contracts` sprawdza przekazanie importowanego STL
z osobnego katalogu źródeł do przygotowanej siatki; po kompilacji ogranicza
czas wykonania wskazanego testu do 60 sekund. `stl-classification-contracts`
sprawdza powłoki, ownerów komponentów oraz eksport granic, a
`stl-meshing-contracts` obejmuje dodatkowo pełny zestaw testów meshera.
Receipty tych zakresów wiążą także hashe wykonywanych źródeł i testów Pythona.

Sukces buildu nie stanowi kwalifikacji FDM/FEM/BORIS. Release, CI i kwalifikacja
naukowa zachowują własne jawne zarządzane recepty zgodnie z AGENTS.md.


### Nieudany start API podczas odzyskiwania oczekującego runu

Awaria API przed przypięciem native ownera może pozostawić nowszy process-tree
niż archiwum pierwotnej awarii. Start rozpoznaje wyłącznie ściśle określony
legacy błąd loopback z zakończonym API, niezmienionym bootstrapem i ownerem.
Archiwa, request i natywna walidacja runu nadal są obowiązkowe. Ten wyjątek
nie powtarza Solve, nie resetuje ownera i nie zastępuje recovery. Inny błąd,
zmiana ownera lub brak dowodów nadal blokują start; nie usuwaj ręcznie receiptów.

## Kwarantanna pustej sesji po nagłym zatrzymaniu Docker

Gdy helper aktywacji zniknął, a owner zachował stan ready, zwykłe resume
pozostaje zablokowane. Jawne odzyskanie jest dostępne wyłącznie dla store
bez RunIntent, runów i wyników oraz grupowego ledgera bez rezerwacji:

```sh
python3 -B scripts/docker_dev.py --repo-root "$source" quarantine-empty-stopped \
  --source-root "$source" --activation "$activation" --recovery-id "$recovery"
# Po kontroli planu: identyczne piny i dodatkowe --apply.
```

Recovery ID jest nowym UUID bez myślników, zachowywanym przy kontynuacji.
Polecenie dowodzi zatrzymania dokładnej pary, nieobecności helpera i braku
innych konsumentów; pod blokadami ponownie sprawdza piny i publikuje trwały
intent przed usunięciem wyłącznie zatrzymanych kontenerów. Nie używa force.
Po częściowym usunięciu wolno kontynuować tylko ten sam intent z dowodem
nieobecności dokładnych ID. Stare control/state/ledger pozostają bez zmian,
a niezmienny receipt otwiera świeży namespace z nowym ledgerem. Stary
request_id pozostaje zakazany; nie potwierdzamy wyniku starej aktywacji,
drainu ani wykonania fizyki. Następnie obowiązuje zwykły docker-dev up
wybranego checkoutu i nowe jawne żądanie skryptu. Implementacja i kontrola
interpretowana nie zastępują dowodu runtime tej trasy: NOT VERIFIED do
zakończenia rzeczywistego preflight→apply→API→browser.

### Zmiana numeru urządzenia po restarcie WSL

Numer host_device (st_dev) może zmienić się po restarcie WSL. Zwykłe resume
nadal wymaga pełnej zgodności certyfikatu. Nie poprawiaj ręcznie certyfikatu,
ownera ani active. Jawne ponowne poświadczenie wybranej zatrzymanej grupy:

```sh
python3 -B scripts/docker_dev.py --repo-root <checkout> reattest-host-device-volume \
  --source-root <checkout> --attempt <development-uuid> \
  --config-sha256 <compose-sha256> --certificate-sha256 <old-file-sha256> \
  --expected-host-device <current-st_dev>
```

Pierwsze wywołanie jest podglądem; --apply zapisuje operację pod blokadą grupy.
Wymagane są zgodne: inode i ścieżka katalogu, silnik Docker, obraz, zakres i
token właściciela, sentinel i wcześniejszy restart readback. Kontenery muszą
być dokładnymi zatrzymanymi inkarnacjami z receiptu, bez innych konsumentów
storage. Operacja zachowuje inode bind-mountowanego certyfikatu, archiwizuje
stare/nowe bajty i piny w host-device-reattest/<old-sha>/intent.json oraz dopuszcza
ponowienie wyłącznie tych dwóch wersji po przerwanym zapisie. Zmienia tylko
host_device; nie potwierdza nowej symulacji ani nie uruchamia API/solvera.

Gdy pierwszy start zakończył się stanem `failed-confirmed`, launcher wymaga
aktualnego, udanego wznowienia powiązanego z tą próbą. Sprawdza zgodność
zapisów `current`, `verified` i wyniku wznowienia, identyfikatory obu kontenerów
z pierwszego startu oraz czasy ich uruchomienia z potwierdzonego wznowienia.
Zapisuje skrót tego potwierdzenia w dzienniku operacji. Sam zapis nieudanego
startu nie wystarcza do zmiany numeru urządzenia.

Jeśli po przerwaniu hosta active wskazuje osieroconą iterację, można dodatkowo
podać --interrupted-iteration <exact-uuid>. Ścieżka jest ograniczona do starej
głównej przestrzeni kontrolnej, nieobecnego helpera, obu zatrzymanych usług i
braku zachowanych runów. Helper odzyskiwania pod operation.lock sprawdza dokładny
hash active i receipt.json, publikuje oddzielny terminal failed-confirmed i
dopiero wtedy usuwa wyłącznie zgodny wskaźnik active. Oryginalny receipt pozostaje
niezmieniony. Nie jest to ogólne odzyskiwanie lease ani trasa dla aktywnego runu.

Po sukcesie użyj zwykłego przypiętego resume-volume --restart-backend.
Inne zmiany tożsamości, aktywny/nieznany konsument albo różne piny blokują zapis.


## Osierocony restart z zachowanymi wynikami

`reconcile-offline-volume` obsługuje zatrzymaną grupę, której osierocona iteracja
pozostała w stanie `starting` albo `restarting-idle-backend`. Dla drugiego stanu
porównuje również identyfikator i czas startu backendu z oryginalnym receiptem.
Sama nazwa stanu nie upoważnia do odzyskania: wymagane są nieobecny helper,
zatrzymana para usług, terminalny owner i procesy, zwolnione rezerwacje oraz
niezmienione dane sesji i dokładne piny konfiguracji.

Odczyt ledgeru zachowuje topologię grupy: osobny starszy wolumen albo
`private/ledger` w kanonicznym wolumenie kontrolnym. Ten sam podkatalog jest
montowany tylko do odczytu podczas kwalifikacji oraz ponownej kontroli pod
`operation.lock`. Nie wolno zastępować go rootem wolumenu ani podkatalogiem
innej roli lub przestrzeni nazw.

Współdzielone wolumeny pakietów, Cargo i pnpm nie są traktowane jako prywatne
wolumeny grupy po uwierzytelnieniu ich dokładnych nazw i etykiet. Kontrola
pakietów nadal odrzuca obcy dostęp do katalogu `groups/<unit_key>` tej grupy,
niezarejestrowane mounty rootu i aliasy przez bind mount. Uwzględnia działające
oraz zatrzymane kontenery. Hash profilu cache i dowód wolumenów wchodzą do planu;
kwalifikacja jest ponawiana pod blokadą przed zatwierdzeniem naprawy.

Najpierw wykonaj podgląd `reconcile-offline-volume` z przypiętymi
`--attempt`, `--config-sha256`, `--source-root`, `--port` i nowym
`--operation-attempt`. Wykonanie wymaga `--apply --expected-plan-sha256`
z dokładnym hashem otrzymanego planu. Operacja zapisuje oddzielny dowód
odzyskania i usuwa wyłącznie zgodny, osierocony wskaźnik `active` pod blokadą.
Zachowuje oryginalny receipt, brak jego terminala, ostatni zweryfikowany pakiet,
sesje i wyniki. Wynik starej iteracji pozostaje `interrupted-retained`; nie jest
to potwierdzenie kompilacji, testu CUDA ani symulacji. Dalsze odtworzenie grupy
konsumuje ten dowód przez `--offline-reconciliation` i nie powtarza starego Solve.

### Przerwane potwierdzenie uruchomionego restartu w Linux/WSL

Jeżeli oba serwisy zostały uruchomione po udokumentowanym drenie, a pomocnik
nadal czeka na terminal po zapisaniu `LOGGED`, użyj
`scripts/docker_volume_idle_restart_interrupted.py` z `--source-root`,
`--attempt` i `--receipt-sha256`. Podgląd porównuje oryginalny drain, obie
inkarnacje kontenerów oraz tożsamość magazynu sesji. Wykonanie wymaga
`--apply --expected-plan-sha256` z wyniku podglądu. Zapisuje nieukończoną
próbę pod blokadą obserwatora i zachowuje poprzedni zweryfikowany receipt.
Jeżeli pierwszy build zakończył się błędem, wymagane jest potwierdzone
wznowienie dla tych samych źródeł, obrazu, usług, wolumenów i konfiguracji.
Podgląd i wykonanie sprawdzają zgodność zapisów i wiążą dowód z SHA-256
zakończonego wznowienia. Pierwsza próba zachowuje status błędu.
Oryginalny pomocnik zwalnia blokadę po odczycie terminala. Operacja nie
uruchamia ponownie kontenerów ani obliczeń.

W katalogu wybranego worktree uruchom najpierw podgląd. `attempt`
to identyfikator przerwanej iteracji, a `receipt_sha256` to SHA-256
jej pliku `receipt.json`. Po sprawdzeniu identyfikatorów kontenerów
przekaż jako `plan_sha256` pełny skrót z podglądu.

```sh
just docker-dev-reconcile-interrupted-idle "$attempt" "$receipt_sha256"
just docker-dev-reconcile-interrupted-idle "$attempt" "$receipt_sha256" true "$plan_sha256"
```

Wynik `failed-confirmed` dotyczy przerwanego nadzoru. Kwalifikacja
nowej kompilacji wymaga osobnego, zakończonego wywołania `docker-dev`.

Restart przygotowanej sesji dopuszcza zakończone polecenia Build Grid i
Compute Fields, jeżeli solver pozostaje w czasie i kroku zero, a wszystkie
zadania zachowały ręczne, niezwolnione bramki startu.

### Zatrzymanie przed restartem przy fladze OOM

Jeśli obie usługi zakończyły pracę z kodem 0, ale Docker sygnalizuje
`OOMKilled=true` dla backendu, launcher zachowuje zasoby i wstrzymuje
restart. Flaga sama w sobie nie identyfikuje procesu ani chwili zdarzenia.
Przed wznowieniem sprawdź stan sesji, zabezpiecz projekty i odczytaj
SHA-256 uwierzytelnionego `runtime-control/runtime-service/process-tree.json`
w wolumenie tej grupy. Poniższe polecenia dotyczą wyłącznie zatrzymanej
pary usług z ostatniej udanej iteracji i aktywnego oryginalnego pomocnika.

```sh
just docker-dev-reconcile-interrupted-idle "$attempt" "$receipt_sha256" false "" "$process_sha256"
# Po sprawdzeniu wyniku podglądu
just docker-dev-reconcile-interrupted-idle "$attempt" "$receipt_sha256" true "$plan_sha256" "$process_sha256"
```

Kontroler sprawdza właściciela procesów, zakończenie obu procesów roboczych,
tożsamość API, końcowy stan zadania, pustą kolejkę, okno czasowe,
poprzedni pakiet i wyłączność dostępu do prywatnego wolumenu. Pod blokadą
ponownie porównuje dowody. Zapisuje `failed-confirmed` dla przerwanej
iteracji. Zachowuje jej pierwotny zapis, flagę OOM i ostatni zweryfikowany
pakiet. Blokadę zwalnia pierwotny pomocnik. Uruchomienie wymaga osobnego
`just docker-dev "$PWD" "$port"`. Testy i obliczenia bez potwierdzonego
wyniku trzeba powtórzyć.

## Authored input after accepted recovery

Accepted live runs retain the authored SceneDocument in the immutable project
definition, with the same versioned execution-input identity as the RunIntent.
The legacy default execution profile used to materialize the Study remains in
the accepted Study and execution catalog; it does not become an authored scene
change merely because the API restarts.

Older definitions may contain that automatically inserted default profile.
Recovery first validates the unchanged scene. Only if its input digest differs
and the profile equals the exact canonical legacy default may recovery project
that field back to absence, and only when the complete input digest then equals
the immutable pin. Explicit profiles, actual input changes, and malformed pins
remain protected. Stored definitions and RunIntent/CAS bytes are never rewritten.

This keeps terminal cancellation visible to the accepted projector: a completed
Stop must publish its terminal command resource and durable journal ACK instead
of leaving the UI at accepted/stopping. It does not replay Solve, release a held
run, or authorize editing historical journals.

## Kolejne recovery po zatrzymaniu odtworzonej grupy

Po potwierdzonym uruchomieniu isolated snapshot użytkownik może utworzyć nową
sesję. Kolejne recovery musi jawnie wskazać jej aktualny held-manual run;
ponowne użycie pierwotnego `start.json` przywróciłoby wcześniejszy model.
`docker-dev-recover-isolated` przyjmuje ostatni argument `successor_snapshot=true`
(CLI: `--successor-snapshot`). Domyślnie nadal odmawia wyboru innego recovery ID.

Ścieżka successor wymaga natywnego admission poprzednika oraz zgodności
`development/current.json` z przypiętym terminalnym receiptem. Zwykły udany start
wymaga identycznego `verified.json`. Po potwierdzonej awarii kolejnego startu
(`failed-confirmed`) verified musi wskazywać swój wcześniejszy, niezmienny
terminal udanego startu i Compose, w tym samym namespace oraz z tymi samymi
katalogami state i user-data. Obie pary dokumentów pozostają przypięte do CAS;
awaria nie jest przedstawiana jako udany start ani dowód braku OWNER.
Ścieżka sprawdza namespace, registry, attempt, konfigurację i dokładne
kontenery, po czym wykonuje dotychczasowe kontrole wszystkich runów, ledgeru,
blokad OWNER/WRITER i spójności SQLite. Kopiuje bieżące dane do nowej namespace;
oryginały, poprzedni registry i `start.json` pozostają zachowane. Piny admission
są ponownie sprawdzane przy publikacji. Podgląd niczego nie uruchamia, a apply
nie odtwarza Solve ani nie kończy runów. Nowy start nadal przechodzi osobną
natywną bramkę. Operacja dotyczy wyłącznie przypiętej, zatrzymanej grupy mastera.
Nowy snapshot ma odrębną generację prywatnego ledgeru, wyprowadzoną z recovery ID;
stary ledger pozostaje zachowany. Kontrole readmission poza tą jawną ścieżką
nadal wymagają udanego terminalnego receiptu.

Jeżeli nieudany start zakończył się przed zapisaniem identyfikatorów usług,
successor nie odgaduje ich z listy kontenerów. Operator musi jawnie przypiąć
typed journal bezpiecznego zatrzymania diagnostycznego API przez parę opcji
`--stopped-predecessor-proof` i `--stopped-predecessor-proof-sha256`.
Adapter przyjmuje tylko `fullmag.docker-preowner-policy-stop.v1` dla tej samej
nieudanej próby: potwierdzone zatrzymanie po odmowie polityki zasobów,
brak bieżącej sesji API i zachowane dane. Sprawdza surowy hash journala,
niezmienny plan oraz udany terminal operacji Stop, a także zachowane piny
OWNER, procesu i provenance. Journal nie stanowi dowodu native drain.

Brakujące lub null identyfikatory terminala uzupełnia wyłącznie w pamięci;
inne pola i istniejące identyfikatory muszą pozostać zgodne. Oryginalne bajty
terminala, current i wszystkich dokumentów dowodu pozostają pinami końcowego
CAS. Każdy ponowny odczyt zatrzymanej pary sprawdza identyfikator, obraz,
fingerprint, `StartedAt` oraz poprawne zakończenie kontenera. Dotychczasowe
bramki natywnego admission, ledgeru i magazynu wszystkich runów nadal obowiązują.
Opcje nie są dostępne dla zwykłego readmission ani udanego terminala.

## Zatrzymanie Linux DEV po OOM procesu API

Gdy proces API został zabity przez OOM, a native owner pozostaje READY,
`scripts/docker_volume_stop_failed.py` może zamknąć dokładnie przypiętą grupę.
Wymaga pełnych ID kontenera i obrazu, SHA256 process-tree oraz jednoznacznej
tożsamości źródeł, storage i prywatnego ledgeru. Pod istniejącymi blokadami
weryfikuje brak API/listenera, terminalność wszystkich katalogów zadań,
zwolnienie lease/rezerwacji i nieobecność pending transactions.

Dwie obserwacje muszą potwierdzić ten sam stan przyjęcia pracy. Porównanie
zachowuje schemat, politykę i historię, node policy, reservations, readiness,
katalogi, lease oraz release proofs. Pomija wyłącznie wskaźnik
`runtime_state.snapshot_sha256`, który zmienia sampler statystyk. Pełne surowe
hashe i obie obserwacje pozostają w receipcie operacji do diagnozy; ich zmiana
nie udaje zmiany stanu zadań. Zmiana readiness, rezerwacji lub dowolnego
innego pola nadal odmawia stopu.

SIGTERM jest wysyłany raz, bez wymuszonego SIGKILL. Sukces wymaga
uwierzytelnionego native drainu, zgodnych inkarnacji i zamkniętych procesów.
`--stop-frontend` zamyka następnie wyłącznie frontend tej samej grupy.
Nie zmienia stanów tasków, nie usuwa wyników ani nie ponawia Solve.
Niepotwierdzony efekt zachowuje lease i dowody do recovery.


### Nieudany prelaunch i archiwizacja przed nową sesją

Jeżeli pierwszy worker Study zakończył się błędem przed solverem, a pozostałe
etapy nadal czekają na jego wynik, zwykły idle stop ani dowód wszystkich
Succeeded nie pasują do tego stanu. Dedykowany tryb wymaga zwolnionych lease
i rezerwacji hosta, dokładnego receiptu wyjścia workera oraz nieprzydzielonych,
zablokowanych zależnościami następców:

```sh
just docker-dev-stop-prelaunch-failure <dev-attempt> <config-sha256> <source-root> <port>
```

Operacja zapisuje intent przed pojedynczym SIGTERM do przypiętej inkarnacji
API, potwierdza jego wyjście oraz graceful drain runtime, następnie sprawdza
zachowane rekordy pod blokadami. Przypina także kod launchera, kontrolera
i helpera. Niepotwierdzony efekt wymaga odczytania tej samej operacji;
nie ponawiaj sygnału ani aktywacji skryptu.

Po potwierdzonym sukcesie zachowaj identyfikator operacji stop i SHA-256
surowego terminalnego receiptu. Tylko ta para pozwala na odtworzenie ze świeżym
stanem i zachowaniem starego store w archiwum:

```sh
just docker-dev-recreate-prelaunch-failure <dev-attempt> <config-sha256> <source-root> <stop-attempt> <raw-stop-terminal-sha256> <port>
```

Dowody są sprawdzane przed lease odtworzenia oraz ponownie pod nim.
Plików kontrolera nie zmieniaj pomiędzy stopem i odtworzeniem. Tryb nie
przywraca starego runu, nie powtarza skryptu ani Compute i nie zmienia
nieudanych lub oczekujących etapów na Succeeded. Nową pracę można przyjąć
dopiero po potwierdzeniu gotowości nowego runtime.


### Wyczerpana pula adresów po poprawnym odtworzeniu

Jeśli archiwizacja zakończyła się sukcesem, a następny start nie utworzył
sieci ani usług przez `all predefined address pools have been fully subnetted`,
recovery wymaga dodatkowych pinów: `--recreation-attempt` i
`--recreation-sha256` dla surowego terminalnego receiptu zakończonego odtworzenia.
Skrypt `scripts/docker_volume_network_failure_reconcile.py` domyślnie wykonuje
wyłącznie podgląd; `--apply` publikuje wynik błędu dopiero po stabilnych
obserwacjach oraz transakcyjnej kontroli zachowanych rekordów.

Tryb wymaga dokładnego powiązania starego development, stopu i native drainu,
archiwum runtime oraz nowej nieudanej próby. Zachowuje poprzednie
`development/current.json` i `development/verified.json`; zapisuje wynik tylko
w receipcie i terminalu nieudanego startu. Nie nadaje prawa odtworzenia
starego runu ani nie uruchamia solvera. Nie łączy się z recovery nieobecnego
helpera ani wznowieniem częściowej publikacji.

Przed następnym startem sprawdź kolizje podsieci i trasy hosta oraz podaj
jawne `--network-subnet`. Nie usuwaj cudzych sieci. Hash receiptu pakietu w
pozostawionej proweniencji jest referencją; recovery sprawdza zgodność commit,
snapshot i tożsamości native ze zarchiwizowanym drainem, a nie deklaruje
ponownego odczytania usuniętego kontenera lub kwalifikacji jego binariów.


### Zachowanie zakończonego natywnie Study przy zablokowanym Running w API

Dla dokładnie przypiętej grupy `just docker-dev-stop-native-terminal <attempt> <config_sha256> <source_root> <port>` zapisuje publiczny stan, wiązanie zaakceptowanej komendy oraz niezmienne rekordy runu. Obsługuje zwolniony startup Study albo pojedynczy HTTP Compute nadal oznaczony jako Accepted, jeśli jego trwała recepta i bieżący dziennik wskazują ten sam run. Pozostała kolejka i aktywne komendy muszą być puste. Odczytowy preflight poprzedza zamknięcie dokładnego procesu API; właściwy natywny odczyt pod blokadą i potwierdzony drain pozostają obowiązkowe. Dla automatycznego HTTP Compute brak `start_release.json` jest przypiętą częścią dowodu. Probe korzysta z tej samej konfiguracji ABI CPU co entrypoint obrazu.

Po sprawdzeniu terminalnego receiptu stopu i jego SHA `just docker-dev-recreate-native-terminal <attempt> <config_sha256> <source_root> <stop_attempt> <stop_sha256> <port>` archiwizuje całą poprzednią przestrzeń runtime i ledgeru przed utworzeniem świeżego środowiska. Dowód zachowania natywnego wyniku służy tej archiwizacji; odtworzenie aktywnego widoku wymaga własnego kontraktu. Przebudowa zachowuje jawny pojedynczy subnet z przypiętego Compose i ponownie sprawdza jego dostępność. Wszystkie kroki pozostają lokalne dla wybranej grupy WSL.

### Odzyskanie samej blokady przy historycznym OWNER Ready

`just docker-dev-reconcile-offline ATTEMPT CONFIG_SHA256 SOURCE_ROOT OPERATION_ATTEMPT PORT true`
wykonuje tylko odczytowe preview wariantu `fullmag.docker-offline-control-reconciliation.v2`.
Wariant jest jawny: domyślne `false` zachowuje odmowy v1 dla OWNER Ready.
Dotyczy wyłącznie przerwanej iteracji `restarting-idle-backend`, przy obu właściwych
kontenerach zakończonych i braku pierwotnego helpera. Wymaga pełnego dowodu abrupt-stop:
tożsamości inkarnacji, wszystkich terminalnych runów, artefaktów i zwolnionego ledgeru.

Zastosowanie wymaga ponowienia tych samych argumentów z końcówką `true true PLAN_SHA256`.
Pierwsze `true` wybiera v2, drugie jawnie zatwierdza apply. Kontroler ponownie sprawdza
dowody pod `operation.lock`, zapisuje archiwalne `interrupted-retained` i zwalnia
wyłącznie dokładnie przypięty lease `active`. Zmiana pinów oznacza odmowę.
Nie zmienia OWNER, process-tree, wyników, pierwotnego receipt ani `iteration/current`;
nie dopisuje sukcesu buildu i nie tworzy jego `terminal.json`.

Receipt opublikowany przed zwolnieniem `active` pozostaje pending.
Odczyt v2 wymaga jawnego wyboru wariantu; zwykłe resume nadal odmawia użycia go
jako dowodu gotowości runtime. Procedura nie uruchamia usług, nie usuwa kontenerów
i nie uruchamia Solve. Późniejsze recovery kontenerów wymaga własnego odbioru.
