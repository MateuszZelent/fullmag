# Fullmag — polityka worktree, buildów i storage

**Status:** obowiązujący kontrakt organizacyjny oraz implementacja resolvera
i adapterów w izolowanym worktree; zakres dowodów opisuje
[raport weryfikacji](../superpowers/plans/2026-09-09-storage-governance-verification.md).

Ten dokument jest jednym źródłem zasad dla worktree, buildów, cache, runtime’ów,
logów i wyników tworzonych przez Fullmag, w tym przez ręcznie uruchamiane
recepty `just`. Określa wymagane zachowanie resolvera i launcherów. Sam dokument,
`AGENTS.md` ani skill nie są blokadą systemową; dopóki preflight nie jest
podpięty do danego wejścia, jego zgodność pozostaje **NOT VERIFIED**.

## Bieżący status implementacji

Stan repozytorium na 2026-09-09 jest częściowy i musi być oceniany warstwami:

- istnieją wspólny resolver `scripts/fullmag_storage.py`, testy storage,
  adapter PowerShell oraz podpięcia do wybranych launcherów Windows, helperów
  Linux, `justfile`, Make, Compose i wyjść frontendu; testy kontraktowe są
  uruchamiane przez `.github/workflows/contract-guard.yml`;
- obecność tych podpięć dowodzi ochrony źródłowej i kontraktowej tylko dla
  sprawdzonych wejść. Nie dowodzi jeszcze pełnego end-to-end dla każdej recepty,
  ręcznego uruchomienia `just`, Docker Desktop, obu profili platformy ani
  rzeczywistego runtime’u solvera. Każdą niezweryfikowaną ścieżkę oznaczaj
  **NOT VERIFIED**;
- komenda `register` zapisuje rekord ownera, a `finish` zapisuje jego stan, lecz
  bieżące `resolve`, `prepare-links` i `run` nie wymagają aktywnego rekordu
  ownera przed mutacją lub wykonaniem. Rejestr jest więc obecnie śladem
  operacyjnym, a nie runtime’owym wymuszeniem własności. Nie wolno przedstawiać
  samej obecności wpisu jako dowodu tej kontroli;
- `profile-id` opisuje ABI jako element zgodności, ale resolver nie wylicza ani
  nie weryfikuje automatycznego hash/fingerprint ABI kompilatora, nagłówków,
  bibliotek i linkera. Nazwa profilu, commit lub feature flags nie są dowodem
  zgodności ABI. Dopóki taki fingerprint nie jest generowany i sprawdzany w
  manifeście, ponowne użycie przy nieznanym ABI pozostaje **NOT VERIFIED**;
- wykonanie managed solvera, walidacja fizyki, dowód parytetu oraz kwalifikacja
  wydania pozostają osobnymi bramkami i nie wynikają z zielonego testu resolvera.

Przyszłe wdrożenie runtime powinno wymagać aktywnego ownera związanego z task/session,
hostem, procesem i worktree przed pierwszym zapisem oraz atomowo rejestrować
ABI fingerprint w profilu i manifeście. Do czasu tych zmian dokument opisuje
kontrakt i wykrywalne braki, a nie pełną gwarancję wykonawczą.

## Granica projektu

### Wyjątek: ulotne dane natywnej kompilacji Windows

Na żądanie użytkownika z 05.10.2026 opcjonalny hostowy
`FULLMAG_WINDOWS_VOLATILE_ROOT` może wskazywać lokalny RAM-disk poza trwałym
storage. Dotyczy wyłącznie odtwarzalnej kopii wejść kompilatora i jego
`TEMP`/`TMP`/`TMPDIR` w natywnym launcherze Windows. Właściciel projektu,
worktree, profil i trwały build root są sprawdzane przed użyciem katalogu.
Recepta zachowuje istniejące blokady i końcowy receipt. Trwałe snapshoty,
cache Cargo, gotowe pakiety, manifesty, logi i sesje nadal podlegają
kanonicznemu resolverowi. Brak dysku nie powoduje fallbacku nowego buildu.
Szczegóły: [Windows-first development](windows-first-development.md#ulotne-dane-kompilacji-na-ram-disku).

Fizyczną ścieżkę storage danego hosta deklaruje operator w `.env` głównego
checkoutu przez `FULLMAG_PROJECT_STORAGE_ROOT`. `.env.example` dokumentuje klucz,
ale nie narzuca lokalizacji Windows/Linux. Resolver czyta tylko zarządzane
zmienne storage, bez wykonywania kodu i interpolacji; zmienne procesu mają
pierwszeństwo (w szczególności dla ścieżek wewnątrz kontenera). Wszystkie
worktree korzystają z `.env` głównego checkoutu. Nie kopiuj pliku z sekretami.
Poniższy układ rodzeństwa jest wyłącznie fallbackiem zgodności przy braku
konfiguracji; nowe buildy agenta wymagają jawnej deklaracji w `.env`.
Niestandardowy root nadal wymaga zatwierdzonego markera projektu. Instrukcje
i skille odsyłają do resolvera, nie ustalają fizycznych ścieżek hosta.

Tożsamość projektu wyznacza się z Git, a nie z bieżącego katalogu procesu:

1. rozwiąż bieżący checkout przez `git rev-parse --show-toplevel`;
2. odczytaj `git worktree list --porcelain -z` i użyj pierwszego rekordu
   `worktree` jako głównego checkoutu; na starszym Git bez `-z` użyj
   `--porcelain` z dekodowaniem cytowanych ścieżek; działa to także dla
   checkoutu z osobnym katalogiem Git;
3. ustal `project root` jako katalog nadrzędny głównego checkoutu;
4. użyj rodzeństwa głównego checkoutu `storage` i `worktrees`.

Dla obecnego układu Windows oznacza to logicznie:

```text
D:\git\fullmag\
  fullmag\       główny checkout
  worktrees\    dodatkowe checkouty źródeł
  storage\      wszystkie nowe kontrolowane dane
```

Na Linuxie obowiązuje ten sam układ. Jeżeli główny checkout znajduje się pod
`/zfn2/mateuszz/git/fullmag/fullmag`, project rootem jest
`/zfn2/mateuszz/git/fullmag`, a storage rootem
`/zfn2/mateuszz/git/fullmag/storage`. Jest to przykład wynikający z tożsamości
checkoutu, a nie stała ścieżka zaszyta w launcherze.

Worktree położone na innej głębokości nie mogą zmienić project rootu przez użycie
`cwd.parent`. Jawny `FULLMAG_PROJECT_STORAGE_ROOT` jest dopuszczalny wyłącznie
po walidacji absolutnej ścieżki, markera storage, containment, junctionów/
symlinków, właściciela i przeznaczenia projektu. Nie może wskazywać rootu
dysku, checkoutu, worktree ani płaskiego katalogu legacy.

Wyjątek zgodności dla istniejących instalacji: operator może jawnie wskazać
`<główny checkout>/storage`, jeżeli katalog ma już poprawny marker tego projektu.
Wyjątek dotyczy wyłącznie tej dokładnej ścieżki względem głównego checkoutu;
nie pozwala na inne zagnieżdżone magazyny ani na nakładanie z dodatkowym
worktree. Nadal obowiązują kontrole symlinków/junctionów, markera i ścieżek
wyjściowych. Brak jawnej konfiguracji nie uruchamia tego wyjątku, a resolver
nie tworzy ani nie migruje samodzielnie markera starszej instalacji.

## Kanoniczny układ danych

Nowe dane Fullmag trafiają wyłącznie pod jeden `storage root` projektu:

```text
storage/
  builds/<worktree-id>/<profile-id>/
    cargo-target/           domyślne mutowalne wyjście Rust/Cargo
    cargo-targets/          dodatkowy korzeń targetów profilu
    native-fdm/             domyślne mutowalne wyjście CMake/CUDA FDM
    build-status.json       atomowy stan ostatniego managed runu/builda
  builds/<worktree-id>/frontend/
    ...                     output i cache frontendu dla worktree
  cache/                    tylko cache możliwe do bezpiecznego współdzielenia
  runtimes/<worktree-id>/  compatibility/staging root dla `.fullmag`
  runs/<worktree-id>/      logi, manifesty i wyniki uruchomienia
  tmp/<worktree-id>/<profile-id>/ krótkotrwały staging profilu
  index/                    rejestr worktree i linków
  locks/<worktree-id>.*     blokada oraz właściciel worktree
  build-volumes/            istniejące obrazy legacy; nowe obrazy na tym hoście: E:\git\storage
```

`builds/<worktree-id>/<profile-id>` zawiera wyjścia przypisane do worktree i
profilu. `frontend` jest korzeniem przypisanym do worktree, a nie do profilu;
`cache` zawiera wyłącznie dane obsługiwane przez narzędzie jako współdzielone.
`runtimes/<worktree-id>` jest także korzeniem zgodności i stagingu: link
`.fullmag` wskazuje na ten katalog, więc znajdujące się tam raporty, lokalne
narzędzia lub dane tymczasowe nie są automatycznie zweryfikowanym runtime’em.
Runtime kwalifikowany musi być rozpoznawalny po własnym artefakcie/manifestcie.
`runs` nie jest katalogiem builda, a `tmp` nie jest trwałym magazynem. Wynik naukowy wskazany przez użytkownika jawnie może
pozostać w jego lokalizacji, ale musi być zapisany w manifeście runu.

Nie tworzymy nowych katalogów `C:\fullmag-build`, `C:\fullmag-cache`,
`C:\fullmag-tmp`, płaskich `builds`/`cache` w rootach dysków ani dużych
`/tmp/fullmag-*`. Istniejących katalogów legacy nie przenosi się ani nie usuwa
automatycznie. Ponieważ storage jest rodzeństwem checkoutu, wpis `../storage`
w `.gitignore` nie jest jego ochroną; granicę zapewniają resolver, marker,
containment i uprawnienia. Instalacje systemowe, wewnętrzny magazyn Codex i
wewnętrzny magazyn Docker Desktop pozostają osobnymi zasobami zarządzanymi
przez hosta.

## Worktree i rejestr własności

Przed utworzeniem lub ponownym użyciem worktree sprawdź `git status --short`,
`git worktree list --porcelain`, wspólny katalog Git oraz rejestr w
`storage/index`. Najpierw użyj istniejącego worktree tego samego zadania, jeżeli
nie ma aktywnego właściciela. Dla audytu, planu albo małej edycji dokumentu nie
twórz nowego worktree.

Domyślnie jedno zadanie ma jedno worktree w
`<project-root>/worktrees/<task-id>`. Dodatkowe worktree wymaga konkretnej,
niezależnej potrzeby zapisanej w rejestrze. Sama nazwa katalogu nie jest dowodem
własności.

Resolver zapisuje rekord worktree w `index/<worktree-id>.json` z polami
`schema`, `worktree_id`, `repo_root`, `task_id`, `owner`, `purpose`, `state`,
`branch`, `head`, `base_commit`, `created_at` i `updated_at`; `purpose` musi
zawierać powód oraz następny krok. Rekordy linków zgodności są zapisywane jako
`index/<worktree-id>.links.json`. Każdy dodatkowy operatorowy rejestr musi
zachować co najmniej task-id, właściciela/sesję, absolutną ścieżkę, branch lub
ref, bazowy pełny commit, cel, czas utworzenia, bieżący stan i następny krok.
Współdzielony dirty checkout nie może być resetowany,
stashowany, stage’owany ani commitowany bez osobnej autoryzacji.

Utworzenie worktree nie uruchamia automatycznie `fetch`, `pull`, `rebase`,
aktualizacji submodułów ani instalacji wszystkich zależności. Pracuj na lokalnie
rozwiązanym refie. Synchronizacja z remote jest osobnym, jawnie opisanym
działaniem i zapisuje użyty ref bazowy w rejestrze.

## Profile buildów i ponowne użycie

Natywny workspace Windows rozdziela `windows-native-fdm-cpu-dev`
(Cargo `backend-dev`) i `windows-native-fdm-cpu` (Cargo `release`).
Zamknięta trasa może uruchomić workspace z zapieczętowanej kopii EXE pod
`runtimes/<worktree-id>/native-bundles/`. Do jej zweryfikowanej publikacji
obowiązuje blokada worktree; potem runtime utrzymuje osobną blokadę
`<worktree-id>.native-runtime.lock`, a kolejne buildy ponownie uzyskują zwykłą
blokadę worktree. Status runtime to `native-workspace-status.json`; nie
nadpisuje statusu równoległego buildu. Jest to kopia developerskich EXE,
nie instalator ani gwarancja izolacji aktywnego solvera od zmian zależności
Python/frontend. Watcher nie restartuje sesji.

`profile-id` opisuje zgodny zestaw platformy/architektury, toolchainu, trybu
debug/release, backendu, feature flags, ABI i zależności. Nie jest skrótem
brancha ani jednorazowego procesu.

Zwykła kolejna kompilacja tego samego worktree używa tego samego zgodnego
profilu oraz jego mutowalnych katalogów `cargo-target`/`native-fdm` pod
blokadą worktree. Resolver zapisuje blokadę jako
`storage/locks/<worktree-id>.lock` i stan właściciela jako
`storage/locks/<worktree-id>.owner.json`; jeden worktree nie wykonuje
współbieżnych zapisów przez różne profile. Drugi zapis do profilu czeka albo kończy się czytelnym błędem; nie tworzy
automatycznie kolejnego katalogu tylko dlatego, że poprzednia kompilacja jeszcze
trwa. Osobna generacja jest uzasadniona zmianą niezgodnego toolchainu/ABI,
izolowaną kwalifikacją albo publikacją runtime’u i wymaga wpisu w rejestrze.

Nie kopiuj `cargo-target`, katalogów CMake/CUDA ani `node_modules` pomiędzy
worktree. Domyślne `CARGO_TARGET_DIR` wskazuje na
`builds/<worktree-id>/<profile-id>/cargo-target`; `FULLMAG_FDM_NATIVE_BUILD_ROOT`
wskazuje na `native-fdm` w tym samym katalogu. Współdziel tylko cache, których format i blokady danego narzędzia to wspierają.
Ścieżki `CARGO_TARGET_DIR`, CMake `-B`, temp CUDA, store pnpm/npm/uv/pip,
cache testów i przeglądarek muszą pochodzić z zaakceptowanego profilu lub
`storage/cache`; brak uprawnień nie tworzy alternatywnego katalogu.

Core runner zapisuje atomowo `build-status.json` w
`builds/<worktree-id>/<profile-id>/`. Rekord zawiera
`schema`, `worktree_id`, `profile`, `repo_root`, `head`, `source_dirty`, `pid`,
`host`, `started_at`, `state`, `executable`, `build_root`, `frontend_root`,
`runtime_root` i `qualification`; po zakończeniu dochodzą `exit_code` oraz
`finished_at`. Jest to ślad operacyjny, a nie pełny dowód kwalifikacji. Pełny
run/qualification manifest powinien dodatkowo zachować requested/resolved
device, precision, backend, komendę, wersje narzędzi, artefakty i logi.
`completed` opisuje ukończoną operację, ale nie jest samo w sobie dowodem
kwalifikacji runtime’u ani parytetu fizyki.

Wynik jawnie wskazany przez użytkownika ma pierwszeństwo i nie może być
automatycznie usunięty ani przeniesiony. Dla zwykłego `fullmag x.py` zachowaj
publiczny kontrakt sąsiedniego `x.zarr`; wyniki eksperymentów agenta kieruj do
`storage/runs/<worktree-id>/...`, używając task/run ID w nazwie podkatalogu i
zapisując ścieżkę w manifeście oraz rejestrze.

## `justfile` jako wejście operacyjne

Przed ręcznym `just ...` odczytaj repozytoryjny `justfile` i wybierz istniejącą
receptę odpowiadającą platformie, backendowi i celowi. `just` jest wspólnym
wejściem dla użytkownika i agenta, więc ręczne uruchomienie nie omija polityki
storage. Recepta build/run/package/install musi:

1. rozwiązać project root, storage root i profil;
2. wykonać preflight absolutnych ścieżek, markera, containment, właściciela,
   blokad i mountów;
3. ustawić ścieżki narzędziowe przed pierwszym `mkdir`, pobraniem lub zapisem;
4. zarejestrować operację i zawsze zapisać stan końcowy.

Jeżeli recepta zawiera jeszcze literalny `.fullmag`, `C:\fullmag-*`, checkout
albo `/tmp` jako miejsce dużych nowych danych, jest to ścieżka legacy do
naprawy. Nie wolno traktować samego wyszukania tekstu, udanego builda ani
wykrycia GPU jako dowodu, że recepta spełnia tę politykę. Dokładne nazwy
poleceń resolvera są opisane w sekcji poniżej; ich obecność w repozytorium nie
dowodzi jeszcze, że każda recepta z nich korzysta.

Dla FEM/MFEM/CUDA/hypre/libCEED domyślną trasą dowodu pozostaje zarządzana,
container-backed recepta `just`. Hostowy `cargo`, `cmake`, Docker lub binarium
może być diagnostyką, lecz nie zastępuje właściwej trasy runtime.

## Resolver i wejścia użytkownika

Docelowe wejścia użytkownika powinny być utrzymywane jako recepty `just`:

```text
just storage-info
just storage-inventory
just worktree-register ...
just worktree-finish ...
```

Jeżeli są obecne, muszą delegować do wspólnego resolvera; ich brak oznacza
**NOT VERIFIED** dla odpowiedniej ścieżki, a nie zgodę na stare katalogi.
Przed użyciem sprawdź ich obecność w bieżącym `justfile`. Resolver udostępnia
również bezpośrednie operacje `resolve`, `validate`, `run`, `register`,
`finish` i read-only `inventory`. Rozwiązanie może zostać wypisane jako JSON
albo shell environment; `run` przyjmuje komendę dopiero po `--` i wykonuje ją
w profilu. `finish` zapisuje stan `review`, `blocked`, `wip` albo `completed`
wraz z powodem/następnym krokiem. Dokładne opcje aliasów `just` pozostają
kontraktem samego `justfile`; nie należy ich odtwarzać ręcznie w każdej
recepcie.

Do jednorazowej diagnostyki resolvera można użyć jego bezpośredniego wejścia,
np. `python scripts/fullmag_storage.py resolve --repo-root . --profile
windows-native --format json`; uruchomienie z `--create` jest operacją zapisu i
wymaga wcześniejszego preflightu oraz rejestracji zadania.

## Windows

Windows ma dwa rozdzielone typy tras:

- natywny Windows/MSVC dla Rust, Python, Control Room, FDM CPU oraz
  Windows/MSVC + CUDA Toolkit dla FDM GPU;
- Docker Desktop Linux engine dla FEM CPU i FEM GPU.

Wszystkie nowe ścieżki tych tras są potomkami
`<project-root>\storage`. Bind mounty Docker wskazują zaakceptowane podkatalogi
storage, a nie checkout; build/cache projektu nie używa przypadkowych named
volumes. Windowsowy launcher FEM nie używa `wsl.exe` jako ukrytego fallbacku.

`FULLMAG_WINDOWS_CACHE_ROOT`, `FULLMAG_WINDOWS_BUILD_ROOT` i
`FULLMAG_WINDOWS_TEMP_ROOT` są nazwami zgodności. Mogą pozostać wejściem do
kontrolowanej migracji lub adaptera tylko po walidacji do kanonicznego storage;
nie są zgodą na tworzenie nowych rootów na początku dysku. Nowe domyślne
wywołanie nie tworzy `C:\fullmag-build`, `C:\fullmag-cache` ani
`C:\fullmag-tmp`.

## Linux

Lokalną kolejkę Docker Desktop opisuje [instrukcja runnera](local-container-runner.md).
Jej stały koordynator jest jedynym właścicielem SQLite; host przygotowuje kapsuły
i komunikuje się przez API. Nie zakładamy zgodności blokad Win32 i Linux na bind
NTFS. Poniższa historyczna trasa Linux nie narzuca ext4 nowemu profilowi Desktop.

Rozszerzenie z 2026-09-11: [bramka właściwości storage](storage-capability-gate.md)
pozwala badać osobną trasę Docker Desktop bez narzucania jej ext4. Nie zmienia
automatycznie kwalifikacji ani guardów istniejących recept Linux opisanych
poniżej. Wyniki sondy oraz build/runtime/physics pozostają osobnymi dowodami.

Linuxowy profil hosta (domyślnie `linux-host`) obsługuje natywne narzędzia tam,
gdzie dana recepta tego wymaga. Ciężkie buildy i runtime’y używają
container-backed `just` oraz
zarządzanego storage opartego na ext4. Bezpośredni zapis dużych danych na CIFS
jest odrzucany. Mount view, np. `/mnt/fullmag-zfn2-native`, nie jest storage
rootem i nie może być traktowany jako dowolny katalog projektu.

Decyzja hostowa z 24.10.2026 kieruje nowe pliki obrazów ext4 (backing images)
bezpośrednio do `E:\git\storage` (WSL: `/mnt/e/git/storage`), zamiast do
`<storage-root>/build-volumes`. Lokalizacja pliku obrazu nie jest mountem ext4
ani rootem danych użytkownika; nie zmienia `FULLMAG_PROJECT_STORAGE_ROOT`
ani zasady named volumes/BuildKit dla buildu Docker DEV. Przed alokacją
sprawdź obsługę nowej ścieżki przez launcher/resolver. Brak obsługi oznacza
`NOT VERIFIED`, bez tworzenia obrazu w starej lokalizacji. Zmiana dokumentacji
nie stanowi wdrożenia konfiguracji runtime. Jeżeli kanoniczny obraz nie istnieje, resolver
może jawnie użyć istniejącego obrazu legacy wskazanego przez aktywny profil;
zwraca wtedy `native_storage_legacy=true`. Nie oznacza to migracji ani zgody na
tworzenie kolejnego obrazu. Istniejących aktywnych obrazów ext4 nie wolno
mechanicznie przenosić ani podmieniać w ramach tej polityki; pozostają objęte
osobnym planem migracji. Po restarcie wymagany mount musi zostać odtworzony
przed ciężkim buildem. Brak mountu, zła warstwa filesystemu lub brak zapisu
kończy preflight przed utworzeniem danych zamiast zapisu na CIFS albo zwykłym
`/tmp`.

`/tmp` może zawierać mały, krótkotrwały staging tylko wtedy, gdy wymaga tego
konkretne narzędzie i run ma ślad w rejestrze. Nie jest trwałym rootem Cargo,
CMake, CUDA, FEM ani wyników.

## Zakończenie, odzyskiwanie i sprzątanie

### Cykl integracji zadania

Domyślną decyzją użytkownika dla implementacji w worktree jest doprowadzenie
zmian do `master` przez PR i usunięcie worktree zadania po udanej integracji.
Ta autoryzacja obejmuje commit, push brancha zadania, utworzenie i scalenie PR
oraz usunięcie dokładnie tego worktree po kontrolach poniżej. Audyt, plan i jawne
ograniczenia użytkownika, np. „tylko lokalnie” lub „bez merge”, wyłączają
odpowiednie kroki. Nie obejmuje to starych, obcych worktree, cache ani wyników.

1. Ustal lokalny `master`, główny checkout i istniejący rejestr. Utwórz lub
   wykorzystaj jedno `<project-root>/worktrees/<task-id>` z branchem
   `codex/<task-id>`; zapisz ownera, cel i pełny bazowy commit. Domyślną bazą
   jest `master`, chyba że zadanie wskazuje inną. Nie przejmuj aktywnego worktree.
2. Buduj i testuj z worktree przez właściwe recepty `just`, korzystając z
   resolverowego `storage/builds/<worktree-id>/<profile-id>`. Zachowaj dowody
   testów i wymaganych bramek; wykonaj review zmian przed integracją.
   Po każdym ukończonym, logicznie spójnym i adekwatnie zweryfikowanym etapie
   wykonaj osobny commit na branchu zadania. Nie czekaj do końca całej pracy.
   Commit zawiera powiązany kod, testy i dokumentację; nie rozdzielaj zależnych
   zmian na commity łamiące build lub kontrakt. Przejrzyj staged diff i sprawdź
   listę staged files w osobnym poleceniu przed każdym commitem. Zapisz pełny
   hash oraz dowody w checkpointcie. Dokumentacja wymaga adekwatnej kontroli,
   a nie sztucznego testu; niezmienionych zielonych kontroli nie ponawiaj.
   Commity etapów są objęte autoryzacją zadania i nie oznaczają ukończenia
   integracji ani kwalifikacji runtime. Nie uruchamiają oddzielnego merge.
3. Sprawdź osobno listę staged files i commituj tylko zmiany zadania. Wypchnij
   branch zadania do zweryfikowanego remote. Utwórz PR z bazą `master` albo
   kontynuuj istniejący PR tego samego brancha. Zapisz URL i HEAD PR w rejestrze.
4. Sprawdź wymagane CI, review i branch protection dla aktualnego HEAD PR.
   Napraw błędy i konflikty na branchu zadania, ponów dotknięte kontrole.
   Synchronizacja remote potrzebna do tego cyklu jest autoryzowana; zapisz
   użyty ref. Nie omijaj ochrony ani wymaganej akceptacji. Jeśli wszystko
   wymagane jest spełnione, scal PR metodą dozwoloną przez repozytorium.
5. Potwierdź na remote stan PR `MERGED` oraz wynikowy commit. Zakończ polecenia
   używające worktree i przejdź do głównego checkoutu. Sprawdź jego status;
   wybierz `master`, pobierz aktualny ref i aktualizuj wyłącznie fast-forward.
   Nie resetuj, nie stashuj ani nie commituj cudzych zmian. Jeśli aktualizacja
   koliduje z nimi lub lokalny `master` jest rozbieżny, zapisz blokadę.
   Zdalny merge musi mieć lokalny odpowiednik: potwierdź, że lokalny `HEAD`
   głównego checkoutu wskazuje wynikowy commit `master`. Jeżeli główny checkout
   nie może być użyty, ustaw pierwotny worktree na wynikowy ref tylko do
   weryfikacji po sprawdzeniu jego procesów i mountów; cleanup wykonuje wtedy
   inny zachowany checkout, a bez niego zapisz `blocked`. Po merge PR nie
   wykonuj kolejnego merge brancha zadania.
6. Zweryfikuj obecność wyniku PR na `master`, tożsamość źródeł i wymagane
   kontrole integracyjne. Sprawdź brak nowych commitów na branchu zadania od
   HEAD scalonego PR. Przy squash/rebase użyj też dowodu PR i porównania zmian;
   sam brak ancestry nie świadczy o utracie kodu ani o bezpiecznym usunięciu.
7. Przed cleanupem zapisz ścieżki buildów, logów i zachowanych wyników oraz
   stan integracji. Sprawdź dokładną rozwiązaną ścieżkę worktree, status
   obejmujący untracked files, unikalne zmiany, ownership, procesy, kontenery,
   mounty i linki. Z dostępnego cleanup executora — głównego checkoutu albo
   innego zachowanego checkoutu, którego nie usuwasz — wykonaj
   najpierw `worktree-finish ... completed` w jeszcze istniejącym worktree.
   Polecenie sprawdza ownera, brak kontenerów i wykonuje cleanup objęty
   kwalifikacją oraz receiptem; receipt nie dowodzi, że rozpoznano każdą
   starszą tożsamość. Nie usuwaj ręcznie wolumenów przed tym krokiem, bo
   etykiety są dowodem właściciela namespace. Po receipcie cleanupu
   wykonaj niezależny Docker inventory, łącząc bieżące i historyczne Compose
   project IDs/etykiety z registered source/worktree i resolved storage root.
   Dla zakończonej, nieużywanej grupy potwierdź brak jej prywatnych backend
   build/package i frontend namespaces; dla grup, które nadal pozostają w użyciu,
   potwierdź current + jeden bezpośredni rollback bez starszych kwalifikowanych
   generacji. Pusty receipt nie wystarcza, jeśli inventory nadal pokazuje
   należące bajty. Zmierz fizyczne bajty przed/po na backing filesystemie
   Docker oraz na C: osobno, a logiczne `docker system df` zapisz oddzielnie.
   Jeśli pomiar lub niezależny inventory jest niedostępny, oznacz cleanup jako
   `NOT VERIFIED`/`blocked` i nie usuwaj worktree przy nierozstrzygniętej
   tożsamości. Dopiero po tych kontrolach wykonaj `git worktree remove` dla
   pojedynczej zweryfikowanej ścieżki, bez `--force`.
   Zweryfikuj brak wpisu
   w `git worktree list` i brak katalogu. Następnie usuń lokalny branch zadania
   dopiero po potwierdzeniu integracji: dla merge/fast-forward sprawdź ancestry,
   a dla squash/rebase użyj stanu PR `MERGED` oraz porównania zmian. W obu
   przypadkach potwierdź, że żaden inny worktree nie używa brancha, i sprawdź
   jego usunięcie. Nie kasuj przy tym storage ani branchy innych zadań. Jeśli
   Git odmawia, zachowaj dane i zapisz powód.
8. Zaktualizuj rekord pierwotnego worktree w `storage/index` (nie rekord
   głównego checkoutu): PR, merge commit, stan cleanupu, zachowane zasoby
   i następny krok. `worktree-finish ... completed` wykonuje kwalifikowaną
   retencję Docker, lecz nie tworzy PR, nie scala ani nie usuwa worktree. Zachowaj `worktree_id`
   i ścieżkę rekordu przed usunięciem. Raport końcowy zawiera te dowody.

Zadanie jest zakończone po integracji i cleanupie. Przy oczekiwaniu na CI,
review, uprawnienia lub zwolnienie zasobów zachowaj worktree i wpis `review`
albo `blocked`, z przyczyną i konkretnym następnym krokiem. Jawne polecenie
zachowania worktree jest wyjątkiem i musi być zapisane. Nie przedstawiaj
samej gotowości kodu ani PR jako ukończenia pełnego cyklu.

### Wieloagentowa izolacja (Antigravity + Codex) i higiena dysku

Przy równoległej pracy wielu wątków **Antigravity** oraz **Codex** każdy wątek
utrzymuje własne worktree `<project-root>/worktrees/<task-id>`, własną gałąź
oraz niezależną grupę Docker Compose `fullmag-worktree-<worktree_id>` z własnym
portem loopback. Główny checkout `<project-root>/fullmag` pozostaje referencyjnym
`master` i nie jest współdzielonym miejscem równoległych edycji.

W Docker DEV każde worktree publikuje obrazy `fem-gpu-toolchain`, `development-dev`
i `development-backend` pod tagami `fullmag/<projekt-compose>-<obraz>:inputs-<skrót>`.
Dzięki temu dwie grupy budujące te same źródła zachowują własne etykiety aż do
weryfikacji obrazu. Główny checkout zachowuje nazwy `fullmag/<obraz>:inputs-<skrót>`.
Przy ponownym użyciu obrazu kontroler sprawdza jego niezmienny identyfikator
i zapisuje go w polu `image` receiptu. Starsze obrazy nie wymagają zmiany tagu.

### Zamknięcie grupy i spis na Podmanie oraz Dockerze

1. Dla aktywnej pary usług zapisz projekt, zakończ obliczenia i wywołaj
   `just docker-dev-stop-idle "$attempt" "$config_sha256" "$PWD" "$port"`
   w wybranym worktree. Użyj danych tej samej próby development.
   Sprawdź potwierdzenie native drain i zatrzymane ID obu usług.
   Po integracji i weryfikacji czystego checkoutu wykonaj
   `just worktree-close "$task_id" "$owner" "$purpose"`. Zamykanie wymaga
   zgodnego właściciela i generacji. Sprawdza stan Git, blokady, obce mounty,
   procesy oraz plan wycofania. Aktywna operacja, niezidentyfikowany
   kontener lub `target` wymagający zgody wstrzymuje procedurę. Przy przerwaniu
   sprawdź [marker active](docker-build-storage-lifecycle.md#osierocony-marker-active-przy-zamykaniu-worktree).
   Dla worktree bez zasobów silnika ścieżka `no-docker-state` nie tworzy
   wolumenu. Jeżeli istnieje współdzielony magazyn pakietów projektu,
   kontrola korzysta z uruchomionego backendu, aby sprawdzić jego spis.
   Na lokalnym rootless Podmanie bez takiego backendu ten sam skrypt
   odczytuje listę katalogów przez `podman unshare` po weryfikacji grafu
   i wolumenu. Zmiana wolumenu, pojawienie się czytnika lub nieznany
   właściciel wstrzymuje zamknięcie. Nie powstaje nowy kontener.
   Docker Desktop może pokazywać inną ścieżkę niż WSL. Spis rozpoznaje
   wtedy katalog bieżącej dystrybucji po identyfikatorze ścieżki, urządzeniu
   i numerze i-węzła. Odrzuca dowiązania i katalogi z prawem zapisu w kontenerze.
   Sam odczyt spisu nie zezwala na usuwanie pakietów. Brak potwierdzenia
   pochodzenia starszej grupy nadal wstrzymuje zamknięcie.
   Dla pozostałych sprawdź wynik `resources_retired`,
   `control_preservation` i `retired_control_volume_removed` oddzielnie.
   Po wycofaniu cache root control i ledger pozostają chronione z powodu
   braku niezależnie zweryfikowanego archiwum. Użytkownik zachowuje również
   sesje, ustawienia, wyniki i wolumeny `fullmag-shared-*`.
2. `just worktree-gc` oraz `just docker-cache-trim` sporządzają spis.
   Zgłoszenie celu nie daje prawa do jego usunięcia. Grupy wymagają
   kwalifikowanego zamknięcia. Liczba zachowanych obrazów dotyczy
   poszczególnych repozytoriów. Starsze tagi bez dowodu niezależnego
   przypięcia i współdzielony builder pozostają chronione. Nie ma globalnego
   przycinania BuildKit. Do pomiaru bloków użyj
   `just docker-storage-inventory deep packages`. [Stan wdrożenia](../architecture/fullmag-dev-storage-progress.md)
   rozróżnia pomiar logiczny, zajęte bloki i potwierdzony odzysk.
3. `scripts/docker_cache_retirement.py` klasyfikuje jawne montowania WSL2 UNC
   (`\\wsl.localhost\<distro>\<path>` oraz `\\wsl$\<distro>\<path>`) z obcych
   dystrybucji użytkownika (np. `Ubuntu2`) poprzez normalizację do ścieżki POSIX
   i weryfikację kolizji względem `mountpoint` wolumenów Fullmaga. Dzięki temu
   niezależne usługi użytkownika na Docker Desktop nie blokują fałszywie zamknięcia
   worktree Fullmaga, natomiast dystrybucje wewnętrzne Dockera (`docker-desktop`,
   `docker-desktop-data`), nieznane udziały sieciowe UNC oraz ścieżki z traversal
   (`..`) pozostają w twardym trybie *fail-closed*.
4. `scripts/fullmag_storage.py inventory` oraz raporty cleanupu zwracają sekcję
   `disk` z wolnym miejscem (`free_gib`, `used_percent`, `low_disk_warning` przy
   `< 20 GiB` wolnego miejsca lub `>= 90%` zajętości). Przy aktywnym ostrzeżeniu
   agent zgłasza niski zapas dysku przed rozpoczęciem ciężkich buildów.

### Zakończenie źródłowego worktree bez historycznego Compose

Stary, scalony worktree może nie zawierać `compose.toolchain.yaml`. Aktualny
`scripts/fullmag_storage.py finish --state completed` obsługuje wtedy jawne
`--retirement-helper-image sha256:<pełne-64-znakowe-ID>`. Wskazany obraz musi
już istnieć lokalnie pod dokładnie tym ID; finisher nie pobiera ani nie buduje
obrazu. Jest to świadomy pin operatora dla znanego, zakwalifikowanego obrazu
kontrolnego, np. z zachowanej konfiguracji toolchaina lub receiptu. Samo ID
potwierdza niezmienność obrazu, nie jego pochodzenie. Źródło tego wyboru należy
zapisać w planie operacyjnym. Opcja wybiera wyłącznie obraz technicznego helpera kontrolnego.
Tożsamość wybranego worktree, exact task/owner, blokady, inventory, plan
retencji i wymagania dotyczące konsumentów pozostają takie same jak w zwykłym
zakończeniu. Opcja jest niedozwolona dla innych akcji i stanów.

Finisher może przygotować kanoniczny wolumen control wybranej grupy i uruchomić
krótkie helpery retencji; nie uruchamia usług aplikacji ani solvera. Zachowuje
control, ledger i receipty. Jeżeli istnieje prywatny namespace pakietów,
dotychczasowe wymagania jego retencji, w tym zweryfikowany obraz backendowego
helpera i źródła kodu retencji, nadal obowiązują. Pusty plan nie zastępuje
niezależnego sprawdzenia historycznych tożsamości z punktu 7.

Katalog pakietów danej grupy wycofuje proces o UID 65532 w zachowanym obrazie
backendu. Uruchamia moduły `backend_shared_store.py` i `backend_group_retirement.py`
z katalogu `/opt/fullmag` w obrazie. Pliki źródłowe w WSL mogą mieć prawa
`0660`. Proces nie montuje katalogu hosta. Przed importem modułów i po wycofaniu
pakietów porównuje ich SHA-256 z plikami wybranego checkoutu. Przed uruchomieniem
sprawdza też tożsamość wolumenu i przestrzeni kontrolnej. Brak pliku lub
niezgodność sum podczas pierwszego sprawdzenia zatrzymuje operację przed utworzeniem
`group-intents`. Niepewny wynik po rozpoczęciu operacji pozostawia blokadę do wyjaśnienia.

#### Wznowienie po odmowie przed zapisaniem planu

Gdy proces kontrolny nadal trzyma blokadę, zachowaj go razem z wolumenem.
Sprawdź nazwę grupy, właściciela, identyfikator próby i SHA-256 oryginalnego
pliku `cache-retirement/attempts/<attempt>/receipt.json`. Ten tryb obsługuje
wyłącznie błąd `Active operation control helper no longer matches its pinned identity; resources retained`
w stanie `outcome-unknown-resources-retained` dla prywatnego wolumenu grupy.

Narzędzie odtwarza plan z bieżących zasobów. Jego suma musi odpowiadać
`inputs.plan_sha256`. Sprawdza też tożsamość procesu, komendę, obraz, dziennik
(`READY`, `LOGGED` i pusty `build.log`), właściciela, montowania i konsumentów.
Przed potwierdzeniem błędu i po uzyskaniu kolejnej blokady wymaga braku planu,
znacznika zamykania, pomiaru control, wyników wycofania, wyniku obrazów
oraz katalogu `group-intents`. Wznowienie sprawdza istniejący wolumen
bez tworzenia go lub zmiany uprawnień. Dla próby sprzed wprowadzenia
powiązań silnika i pomiaru control odtwarza dokładny skrót dawnego planu v1
wyłącznie w celu potwierdzenia niepowodzenia. Kolejna próba pod osobną
blokadą wymaga aktualnego planu i pełnej kontroli zachowania danych.
Zmiana zasobów lub dowodów po przerwaniu zatrzymuje odzyskiwanie.

W Linux/WSL dla rootless Podmana od 6.1 wybierz
`FULLMAG_CONTAINER_ENGINE=podman` i to samo lokalne gniazdo
`FULLMAG_PODMAN_SOCKET` w konfiguracji głównego checkoutu dla obu poleceń.
Pozostaw `DOCKER_CONTEXT` nieustawiony. Jeśli podajesz `DOCKER_HOST`,
jego adres unix musi wskazywać to samo gniazdo. Potrzebne są klient Docker i klient
Podman. Narzędzie porównuje wynik obu inspekcji na tym samym gnieździe,
w tym podkatalogi wolumenów dostępne w natywnym wyniku Podmana.
Gdy w trakcie inspekcji zniknie kontener, narzędzie może ponowić całą
inwentaryzację najwyżej dwa razy. Każda próba uwzględnia nowe kontenery.
Niezgodność danych lub błąd przy stałej liście zatrzymuje operację.
Domyślna ścieżka Docker zachowuje sprawdzanie `HostConfig.Mounts`.

Użyj poniższych poleceń `worktree-finish` i `worktree-close`. Gdy zamykasz
starszy checkout, uruchom najpierw aktualne narzędzie z zachowanego checkoutu
i jawnie wskaż ścieżkę zamykanego worktree.

```bash
python3 -B scripts/fullmag_storage.py finish --repo-root "$worktree" \
  --task-id "$task" --owner "$owner" --purpose "$purpose" \
  --state completed --retirement-resume "$attempt@$receipt_sha256"
```

Dopiero po sukcesie wykonaj `just worktree-close` w zamykanym worktree.
Proces kontrolny sam zwalnia blokadę po otrzymaniu `failed-confirmed`
z dowodem `preplan_recovery`. Nowa próba wykonuje pełne czyszczenie.
Przy odmowie zachowaj blokadę i dane do wyjaśnienia.

#### Wznowienie przed wycofaniem pakietów

Zachowaj pierwotny proces kontrolny i wolumen. Sprawdź zapis
`cache-retirement/attempts/<attempt>/receipt.json` w tej grupie i oblicz
SHA-256 z oryginalnych bajtów. Po udanym czyszczeniu prywatnego cache
mechanizm rozpoznaje dwa przypadki.

- Starszy proces montował pliki z hosta. Dopuszczalny jest błąd uprawnień
  przy **pierwszym** obliczaniu sum w Pythonie 3.10, przed importem.
  Katalog `group-intents` musi być nieobecny.
- Proces z modułami w obrazie tworzy `group-intents` przed wejściem do
  `retire()`. Pełny ślad błędu musi wskazywać `BlockingIOError` z kodem 11
  i `StoreBusy` przy próbie pobrania współdzielonej blokady `.gc.lock`
  w Pythonie 3.10, przed pętlą po pakietach. Katalog musi być rzeczywisty,
  pusty, na tym samym urządzeniu i należeć do użytkownika procesu.
  Nawet ukryty plik tymczasowy wyklucza wznowienie. Zaczekaj, aż operacja
  trzymająca blokadę zakończy się sama.

Po potwierdzeniu właściciela, planu i braku konsumentów uruchom w worktree
zadania kolejno dwa polecenia. Drugie wykonaj dopiero po powodzeniu pierwszego.

```bash
just worktree-finish "$task" "$owner" "$purpose" completed "$attempt@$receipt_sha256" false
just worktree-close "$task" "$owner" "$purpose"
```

Pierwsze polecenie sprawdza zakończone czyszczenie prywatnego cache, brak procesu
wycofującego pakiety oraz zgodność blokady i zapisów grupy. Pierwotny proces
kontrolny sprawdza `group-intents` i brak wyników późniejszych kroków.
Po zapisaniu `failed-confirmed` sam zwalnia blokadę. Dla `StoreBusy` dowód
`group_store_busy_recovery` wiąże tożsamości procesów i sumy obu potwierdzeń.
Nowa próba porównuje bajty potwierdzenia czyszczenia prywatnego cache i pomija
zakończone czyszczenie. Po `StoreBusy` ponownie sprawdza pusty katalog pod
nową blokadą przed przekazaniem pakietów, także po przerwaniu klienta.

Argument `false` pozostawia porządki na hoście drugiemu poleceniu. Przy odmowie
zachowaj zapisy i blokadę. Nie usuwaj katalogu, pliku blokady ani kontenera
kontrolnego. Sam komunikat `StoreBusy`, inny ślad lub błąd po rozpoczęciu
wycofywania nie uprawniają do ponowienia. Jeżeli kolejna próba ponownie trafi
na zajętą blokadę, sprawdź jej własny identyfikator i sumę nowego zapisu.

Zakończenie jednej grupy sprawdza innych konsumentów współdzielonych pakietów
na podstawie zapisanej kanonicznej ścieżki, hashy identity, etykiet, environment
i dokładnych mountów/subpathów. Nie wymaga dostępności checkoutu innej grupy
na hoście wykonującym cleanup. Niezgodny hash lub mount, nieznany konsument
oraz konsument usuwanego worktree/namespace nadal blokują retencję; pozostałe
grupy i ich pakiety nie podlegają tej operacji.

Ścieżka `worktree-finish`, jej tożsamość Compose i backendowy owner cache
zachowują identyfikator nadany przez resolver, również z początkowym `_`.
Nie generują zastępczego ID ani nowych hashy namespace.
Rozszerzenie dotyczy wyłącznie worktree ID; identyfikatory projektu, Compose,
task i unit zachowują dotychczasowe ograniczenia.

Preflight danych naukowych obejmuje zarówno pliki wersjonowane, jak i ignored
oraz untracked. Sam czysty `git status` nie dowodzi braku wyników w źródłach.
Przed usunięciem zachowaj pełne grupy Zarr, łącznie z chunkami i metadanymi,
oraz sprawdź zgodność zachowanej kopii. Wersjonowanie danych nie zastępuje
zabezpieczenia wyników wymaganego przez plan cleanupu. Nie przechodź przez
junction/symlink do zewnętrznego storage podczas usuwania źródeł; zachowaj
tożsamość i poprzedni stan jego celu.

Każde zakończenie worktree, profilu, builda i runu zapisuje stan końcowy,
również po błędzie, anulowaniu lub przerwaniu. Stan musi wskazywać właściciela,
źródła, ścieżki, procesy/kontenery, lease, ostatnią aktywność, powód
pozostawienia i następny krok. Używane rozróżnienia to co najmniej:
`completed`, `ready-for-review`, `failed`, `blocked`, `wip-retained` oraz
`cancelled`/`abandoned` dla operacji przerwanych. Wygasły lease nie daje prawa
do kasowania.

Cleanup zaczyna się od read-only inventory i dry-runu. Dla worktree bieżącego
zadania autoryzację daje powyższy cykl; pozostałe usuwanie wymaga osobnej
autoryzacji dla dokładnych celów. Zawsze wymaga ponownego sprawdzenia dirty files,
unikalnych commitów i zmian, refów, właściciela, aktywnych procesów,
kontenerów, mountów, junctionów/symlinków i containment. Wiek, nazwa katalogu
ani status `prunable` nie są dowodem zbędności. Nie używaj szerokiego wildcardu
na root dysku i nie usuwaj aktywnego obrazu, runtime’u `current`, WIP ani
wyniku naukowego bez zweryfikowanego zakresu.

## Granica egzekwowania i odbiór

Instrukcje repozytorium wyznaczają zachowanie agenta, a wspólny resolver,
preflight, blokady i konfiguracja sandboxa wyznaczają granicę techniczną.
Preflight musi odrzucić przed pierwszym zapisem: root dysku, checkout,
niezatwierdzony env override, ścieżkę legacy, wyjście przez junction/symlink,
obcy marker, kolizję zapisu i brak wymaganego mountu. Rejestracja właściciela
zadania pozostaje regułą workflow; ręczne polecenie nie jest blokowane z powodu
braku takiego wpisu. Domyślny storage otrzymuje marker podczas inicjalizacji;
niestandardowy root musi mieć wcześniej zatwierdzony marker projektu.
Surowe polecenie uruchomione poza wrapperem może ominąć sam wrapper; dlatego
pełna ochrona wymaga kontrolowanych uprawnień i mountów hosta. Dodatkowo skrypty
`build.rs` głównych crate'ów (`fullmag-build-info`, `fullmag-fem-sys`,
`fullmag-fdm-sys`, `fullmag-postprocess-sys`) wpinają strażnik
`scripts/rust/cargo_target_guard.rs`, który fail-closed odrzuca zapis artefaktów
Cargo do `<repo-root>/target` poza CI i jawnym `FULLMAG_ALLOW_IN_TREE_TARGET=1`,
`Cargo.toml` wymusza kompaktowy `[profile.dev]` (`debug = "line-tables-only"`,
`[profile.dev.package."*"] debug = 0`), a `worktree-gc` raportuje
zbłąkane `<worktree>/target`. Przed usunięciem wymagana jest weryfikacja
mountów i bieżąca zgoda każdego agenta korzystającego z targetu.

Obecność adapterów nie dowodzi działania wszystkich
launcherów, `justfile`, Make, Compose i helperów Linux. Przed oznaczeniem
polityki jako wdrożonej trzeba wykazać przynajmniej: zgodne rozstrzyganie z
worktree na innej głębokości, odmowę legacy/env/junction przed zapisem, reuse
profilu z blokadą, obowiązkowy stan po awarii, Windows Docker Desktop, Linux
ext4/mount guard oraz różnicę inventory przed i po ręcznie uruchomionej recepcie
`just`.

## Wspólne zasoby grup Docker DEV

Wolumeny `fullmag-shared-*` nadal współdzielą Cargo registry/git, store pnpm i
niezmienne pakiety backendu; zasady zgodności, blokady, recovery i retencji
opisuje [shared build storage](shared-build-storage.md). Daily DEV ma
równocześnie dokładnie jeden prywatny `BuildControl.volume` na worktree/grupę
Compose: dotychczasowy root zachowuje control/lock/namespace, a cache backendu,
frontend i ledger używają subpaths `private/backend`, `private/frontend` i
`private/ledger`. Szczegóły, migracja oraz granica wdrożenia:
[ADR 0076](../adr/0076-single-private-volume-per-dev-group.md). Control, ledger,
user storage i źródła nie należą do rebuild wipe. Przy domykaniu zadania nie
usuwaj wolumenu `fullmag-shared-*`; namespace pakietu `groups/<unit_key>` jest
dokładnym subpathem. Implementacja i runtime nowej topologii pozostają
**NOT VERIFIED** do czasu proof mountów i receiptów.
Szczegółowy moment usunięcia compiler outputs `.fullmag-build`, cache-hit i
failed-generation retention określa ADR 0076; zachowanie treści tego kontraktu
nie potwierdza automatyki w runtime.

Po publikacji pakietu, zakończeniu etapu także błędem/anulowaniem, zwykłym
zatrzymaniu po drain i domknięciu zadania wykonaj kwalifikowaną retencję;
preview nie zamyka operacji. Uzgodnij historyczne i obecne identity oraz
sprawdź niezależny inventory po cleanupie, bo samo `worktree-finish` albo
usunięcie worktree nie dowodzi braku pozostałych bajtów Docker. Stare grupy nie
dziedziczą nowego obrazu/konfiguracji. Szczegółowy zakres, zachowywane dane i
pomiar przed/po określa [shared build storage](shared-build-storage.md).
