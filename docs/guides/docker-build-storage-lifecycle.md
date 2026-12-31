# Docker DEV — budowanie, zapis danych i retencja

Stan audytu źródeł: 18.10.2026. Opisane tu szczegóły zachowują historyczne
dowody implementacji. Aktualny kontrakt prywatnej topologii daily DEV określa
[ADR 0076](../adr/0076-single-private-volume-per-dev-group.md); jego wdrożenie
w kodzie, Compose i runtime jest **NOT VERIFIED** do czasu nowego proof.
Instrukcja startu: [architektura Docker DEV](docker-development-architecture.md).
Polityka nadrzędna: [build-storage governance](fullmag-build-storage-governance.md).

Aktualizacja celu 18.10.2026: użytkownik wymaga przeniesienia wszystkich danych
budowania do Docker named volumes / BuildKit; sesje, wyniki, projekty, ustawienia
i historia pozostają na Windows. [Skill budowania](../../.agents/skills/fullmag-docker-build/SKILL.md)
opisuje kontrakt i kontrolę zgodności. Starszy audyt live-shadow DEV przypisywał
assembly, receipty i manifesty do kilku prywatnych control/package volumes;
ADR 0076 supersedes tę topologię. Aktualny cel to jeden `BuildControl.volume`,
z pakietami w shared `groups/<unit_key>`. Frozen/static/release i legacy
zachowują własne, odrębne recepty. Implementacja obecnego daily DEV pozostaje
**NOT VERIFIED** bez rzeczywistego Compose mount/restart/HMR proof.

**Nie mamy jeszcze kompletnego automatycznego sprzątania całego storage.**
Kontrakt ADR 0076 obejmuje compiler outputs `.fullmag-build`; runtime tej retencji
pozostaje **NOT VERIFIED**. Pozostały kod usuwa zweryfikowane starsze pakiety
backendu i nieosiągalne techniczne snapshoty ledgera, ale nie usuwa automatycznie
starych generacji innych cache, obrazów, katalogów
uruchomień ani wszystkich pozostałości po awarii. Samo używanie Dockera nie
ogranicza zużycia fizycznego dysku Windows.

## 1. Dwa etapy budowania w jednej grupie

Wybieramy jeden zarejestrowany checkout. Główny checkout otrzymuje grupę
`fullmag-master`, worktree — `fullmag-worktree-<worktree-id>`. W obu etapach
poniżej ma to być ta sama grupa, ustalona przez resolver.

| Etap | Polecenie | Co faktycznie buduje | Gdzie obserwować |
| --- | --- | --- | --- |
| Przygotowanie zależności | `just docker-dev-toolchain` | Obraz toolchaina z CUDA, MFEM, hypre, libCEED i pozostałymi przypiętymi zależnościami; bez aplikacyjnego źródła Fullmaga | Wyjście polecenia / Docker Desktop Builds; BuildKit i technical receipt grupy (**NOT VERIFIED** runtime) |
| Codzienna praca | `just docker-dev ...` | Stały `backend` sprawdza źródła i używa zweryfikowanego pakietu albo kompiluje go do publikacji; stały `frontend` uruchamia Next/HMR | Docker Desktop → wybrana grupa → Logs właściwej usługi |

Toolchain jest obrazem budowanym przez **Docker Compose build / BuildKit**.
Nie jest trzecią stałą usługą aplikacji ani osobnym `backend-build`.
BuildKit może używać własnych zasobów technicznych silnika: nazwa projektu
Compose nie oznacza, że każdy krok Dockerfile jest procesem działającego
kontenera `backend`. Nie uruchamiamy `fem-gpu-toolchain` przez `compose up` jako
zastępczego backendu. Krótkie zarządzane kontrole storage/manifestów pozostają
operacjami utrzymania przypisanymi do grupy, bez wykonywania symulacji.

`just docker-dev-toolchain` przekazuje `--direct-development`: ta flaga wybiera
projekt checkoutu. Sam bootstrap bez niej należy do osobnej trasy pierwszej
konfiguracji hosta i używa `fullmag-toolchain`; nie jest odpowiednikiem recepty
DEV. Również `docker-dev up` może przed startem usług przygotować przez BuildKit
obrazy development-base i helper/runtime wrapper, jeżeli nie ma zgodnego
przypiętego obrazu. To nadal budowa środowiska kontenera; kod aplikacji
kompiluje dopiero stały `backend`.

Obraz zależności przygotowujemy na nowym hoście lub po zmianie jego wejść.
Zwykła edycja Rust/TypeScript nie wymaga ponownego budowania bibliotek CUDA/FEM.
Deklaracje wersji: `docker/fem-gpu/Dockerfile`, `rust-toolchain.toml`,
`Cargo.lock`, manifesty Python/JS i `pnpm-lock.yaml`. Obraz zapisuje manifest
`/opt/fullmag-deps/share/fullmag/dependency-versions.json`.

## 2. Gdzie trafiają dane

W tabeli `<storage>` oznacza `FULLMAG_PROJECT_STORAGE_ROOT` z lokalnego `.env`
głównego checkoutu, odczytanego przez resolver. `<worktree-id>` jest tożsamością
Git/resolvera; `<run-id>` jest tożsamością uruchomienia, nie kluczem cache.
Ścieżka wewnątrz Dockera nie jest dodatkowym dyskiem fizycznym.

| Dane | Miejsce / mount | Trwałość i izolacja |
| --- | --- | --- |
| Źródła i Git | Wybrany checkout → `/opt/fullmag/source`, Git common → `/opt/fullmag/source-git`; readonly | Jeden wybór dla obu usług. Źródła pozostają na Windows |
| Backend cache | Subpath `private/backend` stabilnego `BuildControl.volume` → `/build` | Jeden prywatny named volume per grupa; nie rotuje się przy toolchain/profile/dependency hash/attempt |
| Cień źródeł backendu | `/build/workspace`; aktualny manifest `/build/.fullmag-live-source/manifest.json` | Stabilny workspace synchronizowany przy starcie. Manifest zastępowany, nie katalog na każdy commit |
| Rust/CMake | CMake workspace i compiler outputs (`.fullmag-build`) w `private/backend`; Cargo registry/git w project-scoped shared Cargo volume | Lifecycle compiler outputs, cache-hit i failed-generation limit określa [ADR 0076](../adr/0076-single-private-volume-per-dev-group.md) |
| Wynik buildu i pakiety daily DEV | Kandydat oraz current/rollback w `groups/<unit_key>` pod `/opt/fullmag/package` | Pakiety pozostają w project-scoped shared packages volume; retain bieżący i jeden zweryfikowany rollback do udanej publikacji |
| Frontend: zależności, Next i HMR state | Subpath `private/frontend` tego samego `BuildControl.volume` → `/state/development` | Workspace/logi frontendu; frontend nie montuje root control ani backend subpath; runtime **NOT VERIFIED** |
| Control i receipts | Istniejący root `BuildControl.volume` → dotychczasowa ścieżka `/opt/fullmag/control` | Root control/lock/namespace pozostaje bez obowiązkowego katalogu `control/`; mount tylko dla backend/helper |
| Ledger grupy | Subpath `private/ledger` tego samego volume → `/host-ledger` | Zachowuje dotychczasowy kontrakt i izolację ledgeru; poza rebuild wipe |
| Frontend: bieżący owner procesu | `/run/fullmag/frontend-owner/receipt.json` w prywatnym tmpfs 1 MiB, UID/GID 65532, tryb 0700 | Ulotny autorytet procesu i wejście healthchecka; znika po zatrzymaniu kontenera. `/state/development/frontend-dev-receipt.json` zachowuje wyłącznie historię/cache, nie dowodzi żywego ownera. Wdrożenie źródłowe: [ADR 0061](../adr/0061-docker-development-build-and-runtime-container.md); restart runtime **NOT VERIFIED** |
| Frontend: live kod | `app`, `src`, `public`, `scripts` z checkoutu → readonly pod `/state/development/workspace/apps/control-room` | HMR czyta pliki Windows. Wygenerowane pliki i Linux `node_modules` nie trafiają do checkoutu |
| Uruchomienie, sesje i wyniki daily DEV | `<storage>/runs/<worktree-id>/docker-dev/<run-id>/state` → `/state` backendu; frontend dostaje jego `development` | Fizyczne pliki Windows. Restart istniejącego kontenera zachowuje mount; nowy run ma własny namespace |
| Ustawienia i ostatnie projekty | `<storage>/user-data/<compose-project>/workspace.db` → `/user-data` | Trwałe, osobne dla mastera i każdego worktree |
| Rezerwacje CPU/GPU | DEV: `group-ledger-v1` w `private/ledger` pod `/host-ledger`; release/kwalifikacja/managed runtime zachowują `host-ledger-v1` | Zmienia się położenie fizyczne DEV dopiero po wdrożeniu; schema, owner i isolation semantics pozostają. Ledger jest poza rebuild wipe |
| Assembly, provenance i receipty buildu daily DEV | Root `BuildControl.volume` oraz shared packages/BuildKit | Techniczne rekordy pozostają w Docker-managed storage; brak rzeczywistego mount/receipt proof dla ADR 0076 pozostaje **NOT VERIFIED** |
| Runtime handoff i dane operacyjne | `<storage>/runs/<worktree-id>/docker-dev/<run-id>` oraz `/state` (legacy/frozen może używać `docker-all`) | Mały namespace na uruchomienie, sesje, wyniki i operacyjne dowody per-run, w tym `startup-provenance` i `runtime-recovery-consumed`; nie jest miejscem cache/stagingu buildu |
| Legacy/release build metadata | `<storage>/builds/...`, `<storage>/runtimes/...` według właściwej recepty | Dozwolone wyłącznie dla legacy, frozen, release lub native-managed profili; nie używać jako ścieżki codziennego Docker DEV |
| Obrazy i BuildKit | Wewnętrzny magazyn Docker Desktop | CUDA/FEM, wrapper i warstwy budowania współdzielą fizyczną pojemność hosta; poza katalogiem sesji |
| Bufory tymczasowe | `/tmp` tmpfs usług, do 512 MiB każda | Ulotne; nie są miejscem trwałego cache ani pakietów |

Certyfikat przyjęcia Windows storage, który służy wyłącznie do autoryzacji
mountu danych użytkownika, jest jawną operacyjną infrastrukturą i może pozostać
w run namespace. Nie jest to certyfikat ani receipt procesu budowania i nie
otwiera wyjątku dla zapisu cache, stagingu lub provenance buildu na hoście.

Nowa polityka używa niezmiennej nazwy istniejącego `BuildControl.volume`,
wyprowadzonej wyłącznie z tożsamości grupy Compose/worktree. Toolchain, profil,
dependency hash i próba nie tworzą kolejnego prywatnego volume. Fingerprint
ABI/toolchain/dependencies nadal decyduje, czy zawartość `private/backend` jest
zgodna; po niezgodności unieważniaj wyłącznie objęty cache pod blokadą.
Rzeczywiste ścieżki i runtime zachowują status **NOT VERIFIED** do odczytu
źródeł, Compose i receiptów.

`private/frontend` ma stałą ścieżkę i volume identity; port, próba ani
dependency hash nie tworzą nowego wolumenu. Lockfile, seed i piny nadal
warunkują zgodność zależności: pod blokadą czyść tylko zastąpiony frontend
cache. Frontend nie otrzymuje root control ani `private/backend`. Runtime tej
polityki pozostaje **NOT VERIFIED**.

Stare backend/frontend cache v1 i osobne wolumeny v2 są layoutami legacy.
Nie utożsamiaj ich z nową polityką jednego `BuildControl.volume` ani nie usuwaj
ich jako skutku migracji. Starsze/frozen/release
ścieżki mogą mieć source capsules pod `runs/<worktree-id>/<capture-id>/source`
i staging obrazów pod `builds/.../images` / `runtimes/.../docker-all-images`.
Nie są to nowe archiwa źródeł wykonywane przy każdym restarcie bezpośredniego DEV.

## 3. Procedura startu i kolejnej iteracji

1. Na nowym klonie skonfiguruj storage, źródła i port przez
   `python -B scripts/setup_docker.py`; sprawdź `--check`. Nie kopiuj `.env`
   innego hosta ani nie wybieraj storage przez przypadkowy fallback.
2. Przejdź do **wybranego checkoutu**, następnie uruchom oba etapy z niego:

   ```powershell
   Set-Location $source
   just docker-dev-toolchain
   just docker-dev "$source" 3197
   # Alternatywnie uruchom model z pliku z tego samego checkoutu:
   just docker-dev "$source" 3197 "examples/fem_relax_gpu_smoke.py"
   ```

   Nie wykonuj pierwszego polecenia w masterze, jeżeli drugim wybierasz inny
   worktree. Odpowiednik bez `just` musi przekazać `$source` jako `--repo-root`
   bootstrapu; to ten argument ustala grupę toolchaina.
3. Launcher rozwiązuje grupę, port, sieć, hostowy storage danych użytkownika,
   techniczne named volumes i przypięte obrazy; sprawdza istniejących
   konsumentów i przygotowuje/reużywa cache. W daily live-shadow assembly,
   provenance, receipty buildu i live technical records trafiają do control/
   package volumes; hostowy run root zachowuje wyłącznie pointery i dowody
   operacyjne uruchomienia. Frozen/static/release oraz legacy mogą zapisywać
   własne metadata/logi hostowe według odrębnych recept. Brak rzeczywistego
   Docker proof pozostaje **NOT VERIFIED**. Nie przejmuje obcej grupy. Backend ma
   wewnętrzne `8081`; tylko frontend wystawia wybrany port loopback.
 4. Przy każdym starcie backend pod blokadą odczytuje aktualny readonly checkout
   i weryfikuje pakiet. Zgodny pakiet przechodzi ścieżką
   `phase=start state=cache-hit` do API bez kompilacji; w przeciwnym razie build
   i cleanup `.fullmag-build` podlegają ADR 0076, a zmiana źródeł może wymagać
   pełnej kompilacji. Zgodność tej ścieżki z rzeczywistym uruchomieniem Docker
   pozostaje **NOT VERIFIED**; hostowe metadata/logi frozen/static/release nie
   zmieniają kontraktu daily live-shadow.
5. Zmieniony kod oraz rzeczywiści zależni konsumenci mogą wymagać kompilacji.
   Nie obiecujemy przebudowy wyłącznie jednego crate ani czasu kilku sekund.
   Zmiana wspólnych typów, build-info, flag czy kompilatora poszerza zakres.
   Pełny digest źródeł obejmuje też frontend: jego edycja może ominąć szybkie
    użycie pakietu i wymagać kompilacji do nowej publikacji; `.fullmag-build`
    podlega ADR 0076. Nie zakładaj incremental reuse ani ograniczenia do jednego crate.
6. Kandydat należy do dokładnego `groups/<unit_key>` w shared packages volume.
   Zachowuj current i jeden zweryfikowany rollback; nie usuwaj ostatniego dobrego
   pakietu przed kompilacją. Po udanej publikacji, walidacji oraz reference/lease
   check można zakwalifikować zastąpiony pakiet do retencji. Historyczne
   `retention deferred` opisuje starą implementację, a nie bieżącą politykę;
   runtime automatycznej retencji pozostaje **NOT VERIFIED**. Receipty i
   provenance pozostają w root `BuildControl.volume`, a `startup-provenance`,
   `runtime-recovery-consumed`, host-ledger i certyfikat mountu są per-run
   operacyjnymi dowodami w Windows run root.

   W ścieżce backend-dev kontroler może przekazać Make prywatny
   `FULLMAG_INTERNAL_INSTALL_ROOT`, wskazujący wyłącznie na wcześniej utworzonego
   i oznaczonego właścicielem kandydata w shared `groups/<unit_key>` namespace.
   Make zapisuje tam
   wynik bez tworzenia drugiej kopii w `.fullmag/local`; istniejący legacy
   `.fullmag/local` pozostaje na miejscu i jest porównywany przez bounded snapshot
   metadanych przed/po materializacji źródeł oraz Make. Każda zmiana tej starej
   ścieżki kończy operację fail-closed. Przed rotacją kontroler materializuje
   dozwolone aliasy SONAME, sprawdza kompletny inwentarz, hashe, manifesty i
   marker kandydata. Zmienna jest usuwana z odziedziczonego środowiska i ustawiana
   tylko przez kontroler. Jedyny dodatkowy output Make `bin/fullmag` jest usuwany
   jako własny wrapper repo-local przed inwentarzem; po relokacji kandydata jego
   względne rooty repozytorium/runtime byłyby błędne. Domyślne, ręczne oraz
   release/static targety zachowują `.fullmag/local`. Dla direct DEV stdout Make
   od początku trafia do `/build/failed-candidate-diagnostics/<candidate>/`, a
   kontroler najpierw zapisuje terminalny receipt z hashem i rozmiarem, dopiero
   potem usuwa wyłącznie bounded, marker-owned inwentarz znanych outputów.
   Retencja obejmuje najwyżej 8 zakończonych błędów i 64 MiB logów; receipt
   pozostaje także po wycofaniu logu. Udany log jest kopiowany do kandydata i
   źródło techniczne jest usuwane dopiero po jego publikacji. Logi opcjonalne,
   częściowe receipty oraz nieznany, uszkodzony albo niekompletny do potwierdzenia
   kandydat pozostają i blokują publikację do ręcznej diagnostyki.
   Czas między przeniesieniem payloadu a usunięciem markera jest jawnie
   odzyskiwalny: następny preflight najpierw weryfikuje bieżący pakiet i jego
   rzeczywisty inwentarz z hasha receiptu, a potem usuwa wyłącznie marker-only
   kandydata z identycznym dowodem. Po przerwaniu tuż po unlink markera usuwa
   także wyłącznie pusty katalog o nazwie z własnej przestrzeni kandydatów;
   payload, dodatkowy wpis albo niezgodny hash pozostaje fail-closed. Cargo,
   CMake, runtime cache, rollback i dane użytkownika nie należą do tej ścieżki;
   sam routing nie jest dowodem odzyskania fizycznego miejsca na hoście.
7. Frontend reaguje przez HMR. Zmiany backendu stosujemy przez restart
   **backendu tej grupy**, po zapisaniu projektu i zakończeniu symulacji.
   Restart nie tworzy z założenia nowego cache ani nie powtarza Solve skryptu.
   Zmiana obrazu/mountów może wymagać kontrolowanego odtworzenia usługi.
8. Po etapie sprawdź wynik i receipt, stan cache/retencji oraz wolne miejsce.
   Nie uznawaj stanu `Running` kontenera za potwierdzenie gotowości API.

Profil aplikacji DEV to `backend-dev`; `docker-all-gpu` pozostaje nazwą
pełnego profilu builda. Dostępność GPU w runtime i wybór solvera są osobnymi
decyzjami. Release korzysta z zamrożonych wejść i osobnej kwalifikacji; nie
zastępuje daily build path. Eksport obrazu do TAR dla transportu offline
nie jest etapem codziennego startu DEV.

## 4. Co sprzątamy automatycznie, a co pozostaje

| Klasa danych | Obecny mechanizm | Granica / ryzyko wzrostu |
| --- | --- | --- |
| Binarne pakiety backendu | Shared `groups/<unit_key>` zachowuje current i jeden zweryfikowany rollback | Nie usuwaj ostatniego dobrego pakietu przed kompilacją; zastąpiony pakiet/backup kwalifikuj dopiero po udanej publikacji. Zgodność nowego limitu w runtime **NOT VERIFIED** |
| Dowody wcześniej usuniętych pakietów | Istniejące receipty i rotacje w `/opt/fullmag/package/.development/retired` pozostają | Odroczenie retencji nie uruchamia archiwizacji ani prune. Limity 8 archiwów / 64 MiB w funkcji retencji nie są obecnie egzekwowane przez ścieżkę startu |
| Logi stdout/stderr kontenerów DEV | Compose używa `json-file`, `max-size=10m`, `max-file=3` dla usług grupy | Do 30 MiB na kontener dla kopii logów Dockera; nie ogranicza plików logów w named volumes ani BuildKit |
| Log Next.js | Stały `/state/development/next.log` oraz najwyżej jeden `/state/development/next.log.rollback` w subpath `private/frontend`; po przejęciu istniejącego runtime locka pełny regularny `next.log` jest atomowo obracany i katalog jest synchronizowany przed utworzeniem świeżego pliku | Retencja bieżącej i jednej poprzedniej generacji ma limit 64 MiB na plik; stdout ponad limit pozostaje w rotowanym driverze Docker. Ścieżki nieznane, dowiązania, hardlinki i pliki nieregularne są zachowywane/fail-closed, bez ogólnego GC |
| Staging kandydata daily live-shadow | Named package volume; usuwanie tylko znanych, oznaczonych kandydatów po potwierdzonym błędzie albo publikacji | Dziennik `rotation.pending.json` pozwala odzyskać dokładną przerwaną rotację przy kolejnym starcie. Nieznane, zmienione lub niekompletne dowody pozostają zachowane; brak ogólnego sweepu |
| Cień źródeł | Uzgodnienie jednego workspace w `/build`, usunięcie usuniętych plików źródłowych | Workspace i źródła są zachowywane; compiler outputs `.fullmag-build` podlegają ADR 0076. Jeden aktualny manifest zamiast historii snapshotów |
| Snapshoty host-ledgera | Ograniczony GC pod blokadą po publikacji/operacjach ledgera | Usuwa wyłącznie bezpieczne nieosiągalne CAS `snapshot` i `snapshot-order-v2`; zachowuje bieżący digest. Limit inspekcji 256 wpisów na katalog/wywołanie |
| Rezerwacje, readiness i recovery | Zachowanie historii i dowodów | Powyższy GC nie usuwa historii rezerwacji, CAS readiness ani sesji |
| Cargo/CMake/pnpm/Next | Ponowne użycie wspólnych zależności i prywatnego frontend workspace | `.fullmag-build` podlega ADR 0076; wspólne Cargo/pnpm cache i pozostałe narzędzia nie mają ogólnego GC |
| Backend v1/v2 i historyczny frontend ext4 | Jawne przygotowanie/reuse dokładnej tożsamości | Legacy adaptery nie usuwają starych wolumenów/backing files. Nowa generacja named volume nie dowodzi zbędności poprzedniej |
| Build logs, receipty i provenance daily live-shadow | Control/package volumes grupy Compose oraz BuildKit; stdout direct Make ma bounded receipt/log w `/build/failed-candidate-diagnostics`, najwyżej 8 terminalnych błędów / 64 MiB; Docker stdout ma limit 10 MiB × 3 pliki na kontener | Shared Cargo, BuildKit i stare wolumeny nadal nie mają ogólnego limitu/GC; `.fullmag-build` podlega ADR 0076; retencja `next.log` dotyczy wyłącznie dwóch znanych ścieżek technicznych opisanych wyżej. Unknown/building records są zachowywane fail-closed. Runtime proof **NOT VERIFIED**; hostowe metadata/logi frozen/static/release należą do osobnych recept |
| Runy, logi sesji, failed/unknown i per-run evidence | Zachowanie w Windows `/state`/run root, w tym `startup-provenance`, `runtime-recovery-consumed`, host-ledger i certyfikat mountu | To operacyjne dowody sesji/runtime, nie dane buildu; brak pełnej automatycznej retencji tej ścieżki |
| Sesje, projekty, wyniki, `workspace.db` | Trwałe dane użytkownika | Wyłączone ze sprzątania technicznego |
| Obrazy / BuildKit / stare grupy | Brak automatycznego globalnego czyszczenia Fullmaga | Zatrzymany kontener nadal może referencjonować obraz/cache; inna grupa może go używać |

Wpis ADR 0061 o odroczeniu automatycznej retencji opisuje historyczny stan
implementacji i pozostaje dowodem, nie bieżącą polityką. Aktualny kontrakt
wymaga current + jeden verified rollback do udanej publikacji oraz zachowania
ostatniego dobrego pakietu przed kompilacją. Nie deklaruj działania tego
kontraktu bez dowodu z docelowego runtime; retencja i nowa topologia pozostają
**NOT VERIFIED**. Zakres decyzji: [ADR 0076](../adr/0076-single-private-volume-per-dev-group.md).

Osobny `just prune-managed-fem-runtimes apply=0 keep_per_family=2` jest
dry-runem retencji zarządzanych runtime'ów FEM. Nie czyści automatycznie
cache Compose, wszystkich katalogów `runs` ani dysku Docker Desktop.
`apply=1` wymaga sprawdzenia dokładnego planu i autoryzacji; nie jest krokiem
zwykłego restartu DEV.

### Wspólny magazyn pakietów podczas startu innej grupy

Start i odzyskanie pakietu używają współdzielonej blokady `.gc.lock` oraz
wyłącznej blokady danego klucza. Gdy w logu backendu utrzymuje się
`phase=shared-package state=waiting`, sprawdź, czy trwa konserwacja wspólnego
magazynu albo praca nad tym samym pakietem. Sam komunikat nie rozróżnia obu
przyczyn. Blokada magazynu pakietów jest niezależna od dziennika zasobów DEV
i blokad sesji symulacji.

W [kontroli pakietów](../../docker/all-in-one/backend_shared_store.py)
`Store.collect` najpierw sprawdza bez czekania, czy magazyn jest wolny.
Czyta manifesty i liczy SHA-256 pod blokadą współdzieloną. Podczas tej
długiej fazy inna grupa może rozpocząć pracę. Następnie kontroler ponownie
uzyskuje wyłączność i porównuje cały wykaz, tożsamość oraz metadane plików.
Jeśli zmienił się choć jeden wpis, zajęta jest blokada albo ponowna kontrola
przekroczyła dwie sekundy, wycofuje plan przed pierwszym przeniesieniem.
W raporcie `fullmag.package-maintenance.v1` sprawdź też
`shared_cache.state`. Przy `deferred-busy` raport całej operacji może mieć
`state=succeeded`, choć sprzątanie wspólnej części odłożono.

Przeniesienie do katalogu roboczego, synchronizacja katalogów i usunięcie
dowiązań odbywają się pod blokadą wyłączną. Chroni to ponowną publikację
prywatnego pakietu wskazującego na te same pliki. Dwie sekundy ograniczają
czas kwalifikacji do usunięcia. Pojedyncze wywołanie systemowe, synchronizacja
i usunięcie mogą trwać dłużej. Starszy obraz może nadal trzymać wyłączność
przez cały odczyt. Nie kasuj pliku blokady ani nie przerywaj cudzej operacji.

## 5. Miejsce na dysku i bezpieczne utrzymanie

Sprawdzamy osobno fizyczny wolny dysk hosta, wolne miejsce na dysku danych
Docker Desktop, zajętość named volumes/BuildKit oraz rozmiary należących do
zadania artefaktów. Duży limit wirtualnego dysku Dockera nie dostarcza wolnego
miejsca na pełnym dysku Windows. Pojemność logiczna wolumenu lub legacy VHDX,
faktycznie zaalokowane bajty i bajty możliwe do odzyskania to trzy różne pomiary.
Nie sumuj rozmiarów logicznych jako „tyle można skasować”. Usunięcie danych z
wolumenu nie dowodzi automatycznego zmniejszenia hostowego pliku dysku.

Historyczny frontend v1 miał preflight 16 GiB dla nowego pliku ext4 (8 GiB
cache + 8 GiB headroom) i 8 GiB dla istniejącego. Te wartości dotyczą wyłącznie
legacy adaptera. Dla aktywnego v2 wymagane miejsce powinno być mierzone na
dysku danych Docker Desktop; zgodność launchera z tym rozróżnieniem pozostaje
**NOT VERIFIED**. Adapter backendu v2 waliduje named volumes/receipty, ale nie
estymuje całego Cargo targetu. Backend przed kandydatem może oszacować miejsce
na podstawie poprzedniego pakietu; pierwszy build nie ma takiego odniesienia.
Storage probe sprawdza semantykę zapisu/locków/SQLite, nie zastępuje pomiaru
pojemności Docker Desktop.

Procedura sprzątania wymaga:

1. Zidentyfikowania dokładnej grupy, źródeł, profilu, cache i właściciela.
2. Inwentaryzacji procesów, wszystkich kontenerów/mountów, lease, rezerwacji,
   rollbacku i referencji wyników. Wiek/nazwa/`reclaimable` nie wystarczają.
3. Planu dry-run z konkretnymi celami i zmierzonymi bajtami; przy nieznanym
   właścicielu/referencji zachowania danych i zapisania przyczyny.
4. Wykonania wyłącznie autoryzowanego zakresu po ponownym sprawdzeniu użycia,
   pod właściwą blokadą, z zachowaniem receiptów i provenance.
5. Raportu wykonania oraz pomiaru wolnego miejsca przed/po.

Nie używamy globalnego `docker system prune`, usuwania volumes ani kasowania
`target` jako rutynowego odzyskiwania miejsca. Skill
`fullmag-build-stage-cleanup` nie był dostępny podczas tego audytu; zastosowano
reguły retencji z build-storage governance, bez usuwania danych użytkownika.

### Przekroczenie limitu czasu testu API MicroLaba

Jeśli klient stracił wynik `microlab-runner-contracts` po 1800 s, a pierwotny
helper nadal trzyma blokadę, użyj poniższej procedury w źródłowym worktree.
Obsługuje ona pierwszy test `verification` na działającej parze usług po
udanej iteracji, przy braku wcześniejszych wpisów `current` i `verified` tej
fazy. Sprawdza znane wersje skryptów testu i dyspozytora recept. Każda inna
próba wymaga osobnej diagnozy.

Podaj identyfikator próby, SHA-256 oryginalnego pliku `receipt.json` oraz
pełne identyfikatory kontenerów właściciela blokady i backendu. Najpierw
sprawdź podgląd, w tym projekt, czas uruchomienia i listę procesów.

```bash
just docker-dev-reconcile-timed-out-verification "$PWD" "$attempt" "$receipt_sha256" "$helper_id" "$backend_id"
just docker-dev-reconcile-timed-out-verification "$PWD" "$attempt" "$receipt_sha256" "$helper_id" "$backend_id" true "$plan_sha256"
```

Procedura wymaga pustej kolejki i braku aktywnej sesji. Zajmuje blokadę
testu w backendzie i sprawdza, czy wszystkie pozostałe procesy tego kontenera
istniały przed próbą. Sprawdza też tożsamość obu usług i wyłączną blokadę
pierwotnego właściciela. Przy zmianie dowodów przerywa operację. Nie usuwaj
ręcznie pliku `active`.

Oryginał i plan zostają w katalogu `interrupted` tej próby. Po przerwaniu
zapisu można powtórzyć wykonanie z tym samym skrótem planu. Jeśli właściciel
zdążył zwolnić blokadę, ponowienie tylko potwierdza istniejący wynik.
Po kolejnej weryfikacji procedura odmawia potwierdzenia starego wpisu. Stan
`failed-confirmed` dotyczy utraty wyniku przez kontroler. Wynik polecenia
nadal jest nieznany. Dopiero po potwierdzeniu zwolnienia blokady przez
pierwotnego właściciela ponów test.

```bash
just docker-dev-control-checks "$PWD" microlab-runner-contracts
```

### Przerwanie procesu obserwującego test API MicroLaba

Jeśli proces na hoście zakończył się, a `receipt.json` nadal wskazuje
`running`, najpierw sprawdź pole `host_observer`. Procedura dotyczy
`microlab-runner-contracts` w Linux lub WSL na tym samym jądrze co backend,
w pierwotnej przestrzeni PID i przy niezmienionych źródłach. Obie usługi
muszą być zdrowe, a pierwotny właściciel musi trzymać blokadę. Obowiązują też
warunki bezczynności opisane powyżej.

```bash
just docker-dev-reconcile-interrupted-observer "$PWD" "$attempt" "$receipt_sha256" "$helper_id" "$backend_id"
# Po sprawdzeniu planu i identyfikatorów tej samej próby
just docker-dev-reconcile-interrupted-observer "$PWD" "$attempt" "$receipt_sha256" "$helper_id" "$backend_id" true "$plan_sha256"
```

Brak danych obserwatora, niedostępne `pidfd_open` lub zajęty ponownie PID
blokują zamknięcie. Zachowaj wtedy oryginalne pliki i blokadę do diagnozy.
Spóźnione polecenie sprawdza aktualność próby pod blokadą backendu przed
startem testu. Zamknięcie zapisuje `failed-confirmed` i nieznany wynik
polecenia. Po zwolnieniu blokady przez właściciela powtórz test osobno.

### Osierocony marker `active` przy zamykaniu worktree

Każda operacja na wolumenie `fullmag-build-control-*` zapisuje plik
`/control/active` z identyfikatorem próby. Usuwa go helper
`fullmag-control-<próba>` po zapisaniu wyniku. Restart Dockera albo usunięcie
helpera w trakcie pracy pozostawia marker bez właściciela. Taki marker blokuje
każdą następną operację grupy, także wycofanie cache.

`just worktree-close` odczytuje marker przed usunięciem pierwszego kontenera.
Jeżeli marker istnieje, polecenie kończy się błędem i niczego nie zmienia.
Komunikat podaje próbę, fazę, stan receiptu i następny krok. Ponawianie
`worktree-close` nie pomoże. Ten sam opis zwraca helper blokady, gdy marker
zatrzyma inną operację, na przykład `worktree-finish`.

| Stan grupy | Następny krok |
| --- | --- |
| Helper próby istnieje | Operacja może nadal trwać. Poczekaj na wynik; bez klienta użyj naprawy dla tej fazy. Nie zatrzymuj helpera przez Dockera |
| Brak helpera, kontenery `backend`/`frontend` istnieją, faza `iteration` lub `activation` | Zachowaj kontenery i użyj `docker-dev-reconcile-offline` |
| Jak wyżej, faza `development`, `resume` lub `verification` | Zachowaj kontenery i użyj odpowiednio `docker-dev-reconcile-development`, `docker-dev-reconcile-resume` lub `docker-dev-reconcile-interrupted-verification` |
| Jak wyżej, faza `toolchain` lub `image-*` | Żadna naprawa nie korzysta z tych kontenerów. Przy zamykaniu worktree zatrzymaj i usuń dokładnie wymienione kontenery bez `--force`, potem użyj naprawy poniżej |
| Brak helpera i wszystkich kontenerów grupy | `docker-dev-reconcile-orphaned-lease` |

Naprawę uruchom z checkoutu, który zawiera tę receptę. Pierwszy argument
wskazuje zamykany worktree. Pierwsze polecenie jest podglądem tylko do odczytu:

```bash
just docker-dev-reconcile-orphaned-lease <worktree> <próba>
```

```bash
just docker-dev-reconcile-orphaned-lease <worktree> <próba> true <plan_sha256-z-podglądu>
```

Podgląd i wykonanie wymagają, aby:

- żaden kontener, także zatrzymany, nie używał wolumenu ani nie należał do grupy;
- kontener `fullmag-control-<próba>` nie istniał;
- próba miała dokładnie jedną fazę z listy `toolchain`, `image-dev`,
  `image-backend`, `development`, `resume`, `iteration`, `verification`;
- receipt, jeśli istnieje, należał do tej próby, grupy i wolumenu;
- dla `toolchain` i `image-*` nie trwał żaden build BuildKit, również innej
  grupy. BuildKit działa w demonie, więc brak kontenera nie dowodzi końca buildu.

Plan przypina SHA-256 markera, `receipt.json`, `terminal.json` i `build.log`.
Wykonanie zajmuje istniejący `operation.lock`, ponownie sprawdza kontenery
i piny, a następnie usuwa wyłącznie ten marker. Każda zmiana od podglądu
oznacza odmowę i wymaga nowego podglądu. Log i receipty próby pozostają bez
zmian, a jej wynik nadal jest nieznany. Plan i potwierdzenie trafiają do
`orphaned-lease/<próba>/<plan_sha256>/` w tym samym wolumenie. Po przerwaniu
powtórz to samo polecenie z tym samym planem.

Naprawa nie uruchamia usług, nie ponawia próby i nie potwierdza stanu sesji
ani solvera. Fazy `activation` i `cache-retirement` są wyłączone: pierwsza może
mieć przyjęty run, druga częściowo usunięte cache. Dla worktree bez plików
Compose podaj jako piąty argument lokalny obraz `sha256:<id>`.

To osobna recepta, a nie tryb `docker-dev-reconcile-offline`. Tamta naprawa
potwierdza zatrzymaną parę usług i dopuszcza jej odtworzenie, więc nie może
działać bez tych kontenerów. Kontrakt sprawdza
[`test_docker_orphaned_lease.py`](../../scripts/test_docker_orphaned_lease.py)
na katalogu tymczasowym i atrapie Dockera. Działanie na rzeczywistym wolumenie:
**NOT VERIFIED**.

### Marker `active` w `just worktree-gc`

`just worktree-gc` odczytuje `/control/active` przed usunięciem czegokolwiek
z grupy, która ma wolumen `fullmag-build-control-*`. Odczyt działa tak samo
w podglądzie i przy `apply=true`. Korzysta z krótkiego kontenera pomocniczego
z montowaniem tylko do odczytu. Grupy działające, zablokowane, z niezapisanymi
zmianami lub niezmergowane są chronione wcześniej, więc ich marker nie jest czytany.

Jeżeli grupa musi pozostać, `worktree-gc` nie zmienia jej kontenerów, wolumenów,
obrazów, katalogów efemerycznych, worktree ani brancha. Pozostałe grupy są
sprzątane dalej. Pole `retained` raportu podaje zasoby grupy, przyczynę
(`reason`), opis (`detail`) i następny krok (`next_step`):

| `reason` | Znaczenie | Następny krok |
| --- | --- | --- |
| `active-control-lease` | Marker istnieje. `detail` podaje próbę, fazę, stan receiptu i naprawę | Wykonaj wskazaną naprawę, potem powtórz podgląd |
| `control-lease-unreadable` | Markera nie dało się odczytać, na przykład checkout nie ma plików Compose | Usuń przyczynę z `detail` albo zamknij ten worktree z jawnym obrazem helpera |
| `control-volume-without-checkout` | Katalog worktree nie istnieje. Tożsamości Compose nie można ustalić, więc marker nie jest czytany, a próba i faza są nieznane | Odtwórz worktree pod pierwotną ścieżką i uruchom tam `just worktree-close` |

Nazwa grupy zależy od ścieżki worktree, dlatego odtworzenie wymaga tej samej
ścieżki. `next_step` podaje ją, jeżeli zachował się wpis w rejestrze `index`.
Gdy rejestr potwierdza zakończone wycofanie cache, żaden krok nie jest potrzebny.

`worktree-gc` nie usuwa więc już żadnego wolumenu control bez checkoutu, także po
poprawnym `worktree-close`. Taki wolumen może zawierać jedyne rekordy control
i ledger. Jego usunięcie wymaga osobnej decyzji. Osierocone grupy bez wolumenu
control są sprzątane jak dotychczas. Gdy Docker nie zwróci listy wolumenów,
polecenie kończy się błędem i niczego nie zmienia.

Kontrakt sprawdza
[`test_worktree_lifecycle.py`](../../scripts/test_worktree_lifecycle.py)
na atrapie Dockera. Działanie na rzeczywistych wolumenach: **NOT VERIFIED**.

## 6. Wynik weryfikacji 18.10.2026

Źródła audytu: baza `f57b9e59346edf18eda4a38d671cb8361e3a1512`; równoległe
zmiany CPU są WIP i nie stanowią dowodu gotowego backendu. Poniższe obserwacje
opisują historyczny baseline z 18.10, a nie kwalifikację obecnej ścieżki v2.

- Historyczny Docker inspect potwierdził frontend działający/healthy, readonly
  źródła, cztery bindy legacy cache ext4 i backend **exited** z parą backendowych
  named volumes v2, `/state` Windows, `/user-data` grupy oraz wspólnym
  `/host-ledger`. Te bindy ext4 nie opisują aktywnego kontraktu frontend v2.
- Na hoście było około **68,84 GiB wolnego na C:** w chwili pomiaru. W
  `build-volumes` wykryto stary backend 50 GiB, cztery legacy frontendowe pliki
  po 8 GiB i ledger 128 MiB — **rozmiary logiczne, nie miejsce do odzyskania**.
- 15 celowanych testów Python retencji, błędów publikacji i reuse workspace
  przeszło w istniejącym kontenerze, na tymczasowych fixture'ach ext4.
  Pierwsza próba w `/tmp` została odrzucona przez `noexec`; zachowano oba
  wyniki. Testy nie kompilowały Rust ani nie usuwały rzeczywistych pakietów.
- Zweryfikowano zgodność źródeł, mountów i procedury. **NOT VERIFIED:** pełny
  nowy build/start backendu v2, rzeczywisty restart cache-hit, pomiar małej
  zmiany modułu oraz retencja po wielu produkowanych pakietach.
- Znane luki: brak GC starych generacji cache/obrazów, ograniczenia archiwów
  logów/runów oraz odzyskiwania orphan staging. Potrzebują osobnej,
  kontrolowanej implementacji; ten audyt ich nie wdraża.

Dowody lokalne, względem `<storage>`:

- `cache/tmp/docker-build-storage-lifecycle-audit-20261018.json` — stan/mounty,
  etykiety dwóch wolumenów, ograniczona inwentaryzacja i wolne miejsce;
- `cache/tmp/docker-build-storage-lifecycle-checks-20261018.json` — pierwsza
  próba w `noexec`;
- `cache/tmp/docker-build-storage-lifecycle-checks-r2-20261018.json` — 15/15 PASS.

Nie usunięto rzeczywistych cache, wolumenów, wyników ani historii. Lokalny
raport nie jest deklaracją zajętości/retencji na innym komputerze.

## 7. Punkty kontrolne implementacji

- [`compose.dev.yaml`](../../compose.dev.yaml) — usługi i bazowe mounty;
- [`bootstrap_docker_toolchain.py`](../../scripts/bootstrap_docker_toolchain.py)
  `compose_project`, `build` — grupa i receipt BuildKit/Compose;
- [`docker_backend_volume_cache.py`](../../scripts/docker_backend_volume_cache.py)
  `prepare`, `validate` — tożsamość/reuse pary v2, bez prune;
- [`backend_source.py`](../../docker/all-in-one/backend_source.py)
  `capture_live_source_manifest` — aktualny manifest;
- [`backend_dev.py`](../../docker/all-in-one/backend_dev.py)
  `_start`, `_build_environment`, `_retain_package_backups` — build, publikacja,
  rollback i retencja;
- [`docker_frontend_cache.py`](../../scripts/docker_frontend_cache.py)
  `cache_key`, `prepare`, `validate_container` — frontend v2 named volume;
  historyczny ext4 adapter pozostaje poniżej jako compatibility-only;
- [`host_resource_ledger.rs`](../../crates/fullmag-session/src/host_resource_ledger.rs)
  — ograniczone sprzątanie technicznych CAS, bez kasowania rezerwacji;
- [`test_docker_backend_dev.py`](../../scripts/test_docker_backend_dev.py)
  — wykonywalne regresje publikacji i retencji.
