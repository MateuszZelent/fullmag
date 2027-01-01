# Współdzielenie zasobów builda pomiędzy grupami DEV

Globalne shared volumes dla Cargo/pnpm/packages nadal podlegają temu przewodnikowi.
Topologię prywatnego storage daily DEV zastępuje [ADR 0076](../adr/0076-single-private-volume-per-dev-group.md):
jeden stabilny `BuildControl.volume` na worktree/grupę. To zmiana kontraktu,
nie potwierdzenie implementacji; Compose, mounty i runtime są **NOT VERIFIED**
dopóki nie istnieje receipt z docelowego hosta.

## Granice

| Dane | Właściciel / współdzielenie | Zapis i blokada |
| --- | --- | --- |
| Obraz toolchaina | zgodne wejścia i immutable image ID | warstwy BuildKit |
| Cargo registry/git | projekt, named volume `fullmag-shared-cargo-v1-*` | Cargo zarządza blokadami swojego cache; bez hostowych credentials/config |
| Store pnpm | projekt, `fullmag-shared-pnpm-v1-*` | flock tylko podczas instalacji; import `copy` |
| Gotowy pakiet backendu | dokładny klucz wejść, `fullmag-shared-packages-v1-*` | jeden publisher na klucz; atomowa publikacja i walidacja SHA-256 |
| Bieżący pakiet / rollback | `groups/<unit_key>` w wolumenie pakietów | regularne, zapieczętowane hardlinki do payloadu; prywatne receipty |
| Workspace, CMake, compiler outputs | grupa / worktree | `private/backend` w stabilnym `BuildControl.volume`, montowany jako `/build`; lifecycle `.fullmag-build` określa ADR 0076; Cargo registry/git pozostają shared |
| node_modules, `.next`, frontend workspace | grupa / dependency seed | `private/frontend` w tym samym prywatnym volume |
| Control i lock/namespace | grupa | dotychczasowy root `BuildControl.volume`, bez wymaganego `control/` |
| Ledger grupy | grupa | `private/ledger` w tym samym prywatnym volume; mount `/host-ledger` |
| Sesje, wyniki | użytkownik | skonfigurowany storage hosta; poza cache |

Globalne shared volumes nie zmieniają tożsamości prywatnego volume grupy:
`BuildControl.volume` jest stabilny względem toolchaina, profilu, dependency
hash i próby. Starsze obrazy oraz zachowane konfiguracje mogą nadal wymagać
starego układu do odczytu i recovery. Nie kopiuj ani nie usuwaj automatycznie
starych wolumenów. Migruj pojedynczą, zatrzymaną i drained grupę z przypiętą
konfiguracją; zachowaj stare cele do archiwizacji, nowego proof mountu i osobnej
kontroli referencji. Wdrożenie nowej topologii pozostaje **NOT VERIFIED**.

Grupy należą do jednego zaufanego użytkownika/zespołu lokalnego. Cały mount
magazynu pakietów jest zapisywalny dla publishera; to protokół współpracy, a nie
izolacja od wrogiego kodu w innym worktree. Nie współdzielić między tenantami.

## Zgodność i współbieżność

Klucz pakietu obejmuje runtime digest rzeczywistych źródeł, commit i pełną native
source identity, toolchain/dependency manifest, profil i features, rozwiązane
architektury CUDA, helpery buildera oraz jawne flagi kompilatora. Nie obejmuje
nazwy agenta ani katalogu worktree. Binaria zawierają commit: nie wolno przedstawiać
pakietu z innego commita jako nowej kompilacji. Dlatego różne commity mogą
współdzielić zależności, ale nie muszą trafić w cache gotowego backendu.

`Store.claim` utrzymuje blokadę konkretnego klucza przez build/publication.
Druga grupa o identycznych wejściach czeka i sprawdza opublikowany wynik; inne
klucze budują równolegle. Istniejąca blokada control/grupy nadal chroni dwa
wątki pracujące na tym samym masterze/worktree.

Linki powstają przez jeden root mount wolumenu: `/opt/fullmag/shared-backend`.
Prywatny mount `/opt/fullmag/package` jest sprawdzanym aliasem katalogu grupy.
Nie tworzymy hardlinków między odrębnymi mountami (możliwe `EXDEV`). Payload ma
tryb bez bitów zapisu. Cache hit zapisuje własny receipt z kluczem i hashem
receiptu producenta; nie udaje lokalnego uruchomienia Make.

Przy porównywaniu zapieczętowanych artefaktów walidacja uwzględnia inode,
rozmiar, mtime, tryb i hash. Samo ctime zmienia się również wskutek link/unlink
innej grupy. Mutowalne pliki źródeł nadal mają rygorystyczną kontrolę ctime.

Przerwany restore ma trwały intent przed pierwszym hardlinkiem. Recovery może
usunąć tylko zapisane w nim, zweryfikowane pliki. Gotowy shared kandydat jest
najpierw zachowany w cache, a potem zwalniany; następny start ponownie dobiera
pakiet do aktualnych źródeł. Nie wymaga fikcyjnego Make attempt. Ostatni receipt
recovery i diagnostyka (do 64 MiB) zostają w control grupy.

Store pnpm jest wspólny, ale `node_modules` nie: `--package-import-method=copy`
chroni grupy przed modyfikacją wspólnych plików przez skrypty instalacyjne.
Blokada pnpm pozostaje zajęta przy niepewnym zakończeniu procesu aż do dowodu,
że jego grupa procesów jest pusta. Next działa już bez tej blokady.

## Kontrola retencji na Podmanie

Po sprawdzeniu konfiguracji głównego checkoutu przez
`python3 -B scripts/setup_docker.py --check` użyj
`just docker-storage-inventory fast control`. Historyczna nazwa polecenia
obowiązuje również przy wyborze rootless Podmana. Sprawdź pole
`engine.engine` oraz `automatic_maintenance` własnej grupy. Status dotyczy
ostatniej próby automatycznej. Udana operacja ręczna ma osobny dowód.
Brak potwierdzonego czytnika pozostawia wolumen w stanie `unknown`.
Raport nie uruchamia zatrzymanej usługi ani inicjalizacji.

W nowej grupie inicjalizator zakłada `maintenance-v1` pod blokadą magazynu.
Przy błędzie praw do tego katalogu w istniejącej, zdrowej grupie można
wykonać poniższy krok z jej worktree. Przypnij `attempt` i `config_sha256`
z udanego startu tej grupy. Krok sprawdza istniejący wolumen, katalog grupy
oraz blokadę inicjalizatora. Tworzy wyłącznie brakujący katalog na metadane.
Nie wykonuje GC i nie nadpisuje właściciela istniejącego katalogu.

```sh
python3 -B scripts/docker_dev.py --repo-root "$PWD" maintain-cache \
  --source-root "$PWD" --attempt "$attempt" --config-sha256 "$config_sha256" --initialize-only
```

Dla pomiaru działającego pakietu użyj `just docker-package-metrics "$COMPOSE_PROJECT"`.
Do eksperymentu na prywatnej kopii służy
`just docker-package-trial "$attempt" "$config_sha256" "$PWD" baseline-v1`
oraz ten sam wariant z `candidate-zlib-v1`. Zarezerwuj czas i wolne miejsce
na prywatną kopię. Nie uruchamiaj prób w trakcie publikacji. Poniższe
wywołanie QA korzysta z trzech modułów pomiarowych wybranego checkoutu
przypiętych przez SHA zamiast modułów starszego obrazu. Kontroler, odczyt
potwierdzenia, narzędzia ELF i blokady należą do działającego backendu.
Oba pomiary należy wykonać z identycznym zestawem modułów.

```sh
python3 -B scripts/docker_dev.py --repo-root "$PWD" measure-package \
  --source-root "$PWD" --attempt "$attempt" --config-sha256 "$config_sha256" \
  --checkout-probe --profile candidate-zlib-v1
```

Skróty rozpakowanych sekcji DWARF potwierdzają zachowanie ich treści.
Odtworzenie stosów i uruchomienie programów wymagają oddzielnej kwalifikacji.
Próba nie publikuje zmienionych binariów. Nieznany katalog poprzedniej
próby wymaga sprawdzenia właściciela i blokad.

## Retencja i zakończenie pracy

Historyczny helper ograniczał prywatny Cargo incremental. Ta reguła nie uzasadnia już
zachowywania `.fullmag-build` po udanej publikacji; bieżącą retencję compiler
outputs, cache-hit i jednej nieudanej generacji określa [ADR 0076](../adr/0076-single-private-volume-per-dev-group.md).
Zachowanie pakietu current plus jednego rollbacku oraz globalnych shared volumes
pozostaje częścią tego przewodnika. Nowa automatyka jest **NOT VERIFIED** bez
receiptu i dowodu z docelowego runtime.

W nowym obrazie backend z `FULLMAG_AUTO_CACHE_MAINTENANCE=1` po gotowości
API uruchamia pojedynczy nadzorowany proces. Zajęta blokada grupy lub
wspólnego magazynu daje `deferred-busy`. Kolejne próby następują po około
5, 15, 45, 120 i najwyżej 300 sekundach z losowym przesunięciem.
`runtime-service/cache-maintenance.json` zapisuje m.in. próbę, liczbę ponowień,
termin i wynik. Po restarcie odczytywana jest zgodna zaległość. Sprawdzaj
też stan `shared_cache` starszego receiptu. Potwierdzenie lokalnej części
nie wystarcza do zamknięcia odroczonej operacji. Ręczna komenda sygnalizuje
odroczenie kodem 75. Przy utracie odpowiedzi gościa najpierw ustal wynik
i sprawdź lease. Nie kasuj znacznika aktywnej operacji.

### Jedna kontrola wspólnego magazynu po zmianie

Po gotowości API każda grupa nadal sprawdza pakiet bieżący, rollback i prywatny
cache. Przy ponowieniu odroczonej kontroli wspólnej ten sam skrót zweryfikowanego
pakietu pozwala pominąć lokalną retencję. Przy ponowieniu automatycznym
i zgodnym skrócie receiptu worker może odroczyć zajętą operację albo potwierdzić
wcześniej ukończony skan bez ponownego czytania plików pakietu. Ta ścieżka
nie zmienia danych. Nowy skan, odzyskanie dziennika albo zmiana receiptu
wymagają pełnej walidacji. Nie ma procesu skanującego co 5 sekund.
Ręczne `maintain-packages` wymusza sprawdzenie także bez zmian.

Na jednym wolumenie pakietów Podmana tylko jeden proces na raz uzyskuje
wyłączny `flock` katalogu `locks`. Ta blokada obejmuje również hashowanie.
Zamykanie deskryptora po awarii zwalnia blokadę. Publikacja i odczyt pakietów
nadal używają osobnych blokad kluczy oraz `.gc.lock`. Zajęty proces GC
powoduje odroczenie kolejnego zlecenia. Po ponowieniu worker sprawdza,
czy poprzednik ukończył kontrolę.

Worker porównuje metadane `artifacts`, `staging` i indeksu referencji, limity
oraz stan wolnego miejsca (poniżej 20 GiB lub zajętość co najmniej 90%).
Zwolnienie starszego pakietu albo wycofanie grupy aktualizuje czas modyfikacji
`locks`, bo zniknięcie dowiązań może być niewidoczne w katalogu pakietów.
Samo dodanie grupy nie wymusza kontroli. Zmiany sprawdzamy przy kolejnym
zleceniu. Po 24 godzinach kolejne zlecenie wymusza kontrolę także bez zmian,
m.in. na wypadek zmian spoza launchera. Starsze obrazy nie uczestniczą
w koordynacji do czasu ich zarządzanej aktualizacji.

W `result.shared_cache` pole `gc_action=scanned` oznacza wykonanie kontroli.
`gc_recorded=true` potwierdza zapis jej znacznika. Cztery małe atrybuty
rozszerzone `user.fullmag.gc-v1-*` katalogu `locks` rozdzielają podgląd od
wykonania oraz oba tryby indeksu. Brak obsługi atrybutów pozwala na kolejne
pełne kontrole pod blokadą. W aplikacji nie potwierdzamy niedokończonej partii.
`gc_action=coalesced` oznacza pominięcie powtórnego spisu i hashowania.
W szybkim spisie odpowiadają temu pola `shared_gc_action` oraz, po skanie,
`shared_gc_recorded`. Znacznik nigdy nie uprawnia do usunięcia danych.
Odzyskiwanie dziennika i kontrola stagingu poprzedzają decyzję o pominięciu.
Przed usuwaniem nadal obowiązuje sprawdzenie zawartości i powtórny spis pod
blokadą.

Limit 8 wpisów i 64 GiB logicznych danych obowiązuje dla `artifacts`.
Bieżące wersje, bezpośrednie rollbacki, staging i otwarte operacje mają
własne zasady. Podczas ograniczonego przebiegu GC sprawdza metadane,
a pełne hashe wylicza dla wybranych kandydatów. Katalog producenta,
którego wszystkie pliki mają inne dowiązania, może przejść do
`maintenance-v1/references` bez kopiowania plików. Ten dodatkowy indeks
ma limit 16 wpisów i 64 GiB logicznych danych. Po zaniku ostatniego
zewnętrznego dowiązania kolejne GC ponownie ocenia wpis. Ilość miejsca
odzyskanego po zmianie nazwy lub usunięciu jednego linku może wynosić zero.

### Dodatkowy indeks odwołań do pakietów

Nowa grupa rootless Podmana domyślnie używa dodatkowego indeksu. Zachowana
konfiguracja istniejącej grupy nadal ma pierwszeństwo. W trybie z indeksem
automatyczny GC nakłada dodatkowy miękki budżet 16 GiB na odtwarzalne
pakiety producentów w `artifacts`, których każdy plik payload ma jedno
dowiązanie. Liczy przydzielone bloki, bez manifestów i katalogów. Pole
`exclusive_payload_bytes` mierzy ten koszt po operacji, w podglądzie przed
operacją. `preview.remaining_exclusive_bytes` prognozuje wynik jednej partii.
GC weryfikuje najwyżej dwa wpisy w partii i ponawia odroczoną pracę.
Kolejność wyznacza czas modyfikacji katalogu publikacji, a przy remisie klucz.
Budżet fizyczny pozostawia dwa najnowsze wpisy. Nadal obowiązują nadrzędne
limity logiczne. Przy ich przekroczeniu preferowane jest przeniesienie dowodu
powiązanego pakietu do indeksu przed utratą dwóch ostatnich wolnych wpisów.
Usunięty wpis może wymagać ponownego zbudowania przy powrocie do starego
commita. Zmiana budżetu unieważnia znacznik poprzedniego skanu.

Nowa grupa Docker oraz grupa z jawnym `FULLMAG_DEV_PACKAGE_REFERENCES=0`
domyślnie używa tylko `artifacts` do wyszukiwania pakietów.
Jej worker zachowuje limit 8 wpisów i 64 GiB oraz nie dodaje ani nie wycofuje
wpisów z `maintenance-v1/references`. Zmiana trybu jednej grupy nie usuwa
wcześniejszych dowodów. Odzyskanie przerwanej operacji może odczytać istniejący
dowód producenta lub dokończyć dokładnie tę operację według jej dziennika.
Nie zmienia to kryteriów zgodności pakietu.

Podczas kwalifikacji w izolowanej grupie ustawienie zmiennej procesu
`FULLMAG_DEV_PACKAGE_REFERENCES=1` przy `just docker-dev` pozwala workerowi
obsługiwać dodatkowy indeks. W tym trybie po chybieniu w `artifacts`
backend sprawdza dowód producenta pod tym samym kluczem, listę plików,
skróty i zgodność z bieżącymi wejściami. Wymaga zgodności ustawienia
z argumentem startowym `--package-references`. Obraz bez obsługi tego
argumentu odmawia startu. Stan dodatni zapisuje się w wejściach próby
jako `package_references=true`. Wynik utrzymania zawiera pole
`package_references` również przy wartości `false`.

Zmiana trybu wymaga zarządzanego odtworzenia usług danej grupy.
Brak zmiennej dla istniejącej grupy zachowuje przypięte ustawienie.
Jawne `0` wybiera powrót do wyszukiwania w `artifacts`. Ustawienie
`FULLMAG_DEV_SHARED_GC_PREVIEW=1` pozostaje niezależne. Ogranicza
zmiany wykonywane przez wspólny GC. Nie włącza dodatkowego indeksu.

### Próba automatycznej retencji bez odpinania wspólnych pakietów

Na współdzielonym hoście podczas kwalifikacji można podać zmienną procesu
`FULLMAG_DEV_SHARED_GC_PREVIEW=1` przy `just docker-dev` dla swojej grupy.
Launcher przypina tryb do konfiguracji backendu i dodaje do polecenia startu
`--preview-shared-gc`. Starszy obraz bez tej opcji odmówi startu. Zmiana
trybu wymaga zarządzanego odtworzenia usług, dla którego obowiązuje zwykła
kontrola bezczynności. Restart istniejącego kontenera zachowuje tryb.
Nowa grupa bez tej opcji ma standardową retencję. Jawne `0` przy ponownym
`up` wybiera standardową retencję.

**Zakres podglądu obejmuje wyłącznie GC w `artifacts` i indeksie referencji.**
Obowiązuje też przy ręcznej retencji z wnętrza tak skonfigurowanej usługi.
Bieżąca grupa nadal publikuje pakiety, utrzymuje rollback i stosuje normalną
retencję własnych starszych kopii i prywatnych plików kompilacji. Inne grupy
zachowują swoją politykę. Pełny odczyt bez uruchamiania grupy zapewnia
`just docker-storage-inventory deep packages`.

Przy nowym zdarzeniu worker sprawdza pierwszą partię, łącznie z hashami kandydatów i ponowną
kontrolą pod blokadą. W `result.shared_cache` zapisuje stan `no-op`,
puste listy wykonanych operacji i osobny `preview`. W tym polu
`remaining_bytes` to przewidywany rozmiar logiczny indeksu po tej partii,
a `more` sygnalizuje możliwe dalsze partie. Podgląd nie przyznaje prawa
wycofania wpisów i nie stanowi dowodu odzysku miejsca. Szybki spis
`control` oznacza udaną próbę polem `shared_preview=true`. Powtórzenie
bez zmian zapisuje `preview_only=true` i `gc_action=coalesced` bez kopiowania
wcześniejszej listy kandydatów.

Przed planowaniem zmian sprawdź `just docker-storage-inventory fast all`,
a dla bloków pakietów `just docker-storage-inventory deep packages`.
Oba polecenia wykorzystują istniejące usługi. Kod 2 wymaga sprawdzenia
brakujących lub niestabilnych odczytów. Szczegóły i zakres kwalifikacji
zawiera [raport wdrożenia](../architecture/fullmag-dev-storage-progress.md).

W zakresie `deep packages` sprawdź `unresolved_groups`. Każdy klucz jest
wyprowadzany z ID projektu cache, identyfikatora worktree i kanonicznej
ścieżki źródła. Raport porównuje dostępne wpisy rejestru przed i po skanie,
także dla nieobecnych checkoutów. Pole `owner_evidence` wyjaśnia możliwe
pochodzenie katalogu. Ścieżka mogła zostać użyta przez kilka generacji.
Wpis rejestru nie daje samodzielnej zgody na wycofanie grupy.
Pole `control_consumers` pokazuje także proces kontrolny, który nadal może
utrzymywać blokadę po odłączeniu obu usług od pakietów. Nie zatrzymuj go ręcznie.
Kod 2 dotyczy również nierozliczonych grup przy stabilnym pomiarze bajtów.
Przy zmianie czytnika podczas pomiaru podział bloków zostaje unieważniony.

Polecenie `just docker-storage-inventory fast layers` odczytuje tagi,
obrazy i skróty warstw z użyciem tego samego gniazda silnika.
`just docker-storage-inventory deep layers` dodaje próbkę `SizeRw` dla
zweryfikowanych usług DEV, również zatrzymanych. Nie uruchamia ich
ani nie montuje wolumenów. Zakres `deep all` łączy oba raporty
z pomiarem wolumenów. Rozmiary obrazów zawierają wspólne warstwy
i nie wolno ich sumować. `SizeRw` może się zmienić podczas pomiaru.
Na Podmanie `just docker-storage-inventory fast builder` zlicza osobno
zewnętrzne kontenery i obszary robocze Buildah. Takie same liczniki
zawiera zakres `all`. Opcjonalne `just docker-storage-inventory deep builder`
uruchamia też odczyt `podman system df` dla całego magazynu. Może on być
kosztowny przy dużych wolumenach. Przed pomiarem i po nim zestaw zewnętrznych
kontenerów musi pozostać taki sam. Liczba i rozmiar obrazów obejmują
również obce projekty i współdzielone warstwy. Podman nie podał liczby
bloków wyłącznych dla Buildah, więc `builder_cache_bytes` pozostaje
`null`. Wskaźnik `RawReclaimable` może obejmować obrazy w użyciu.
Raport pomija tę wartość i nie upoważnia do usuwania danych.

W zakresach `builder` i `all` pole `disk_budget.podman_after_reservations`
uwzględnia nierozliczone zobowiązania z istniejącego rejestru. W sekcji
`reservations` są kwoty według fazy, wolne bajty dysku nadrzędnego WSL
i chronione minimum. Pole `available_bytes` zewnętrznego rekordu podaje
pozostałe miejsce przed odjęciem chronionego minimum. Brak rejestru
oznacza sam pomiar systemu plików. Odczyt nie tworzy blokad ani wolumenów.

Na rootless Podmanie `disk_budget.podman_graph_root` pokazuje wolne
bajty i inode nawet bez uruchomionej usługi DEV. Wynik może obejmować
ten sam dysk co wolumeny. Nie dodawaj go do ich pojemności. Brak zgodności
z tożsamością magazynu lub licznikami daje `unknown` i kod 2. Zasady kontroli
przed pobraniem obrazu opisuje [przewodnik DEV](docker-volume-development.md).

Ręczną retencję na przypiętej zdrowej grupie uruchamia poniższa recepta.

```sh
just docker-dev-maintain-cache <attempt> <config_sha256> <source_root>
```

Zapisz projekt i zakończ symulację. Z worktree zadania przeprowadź
kontrolowane zatrzymanie bezczynnej grupy. Po potwierdzeniu integracji,
właściciela, czystego checkoutu i braku obcych użytkowników wykonaj zamknięcie.
Dla grupy bez usług pomiń polecenie zatrzymania.

```sh
just docker-dev-stop-idle "$attempt" "$config_sha256" "$PWD" "$port"
just worktree-close "$task_id" "$owner" "$purpose"
```

Samo zatrzymanie bezczynnej grupy wymaga dostępnego lokalnie obrazu
pomocniczego, istniejącego wolumenu i co najmniej 1280 MiB oraz 256 wolnych
inode na potwierdzenia. Launcher sprawdza je przed zajęciem blokady i ponownie
pod blokadą przed zatrzymaniem usług. Brak zasobów przerywa operację.
Restart, odtworzenie usług i kompilacja zachowują próg 32 GiB.
Mniejsza rezerwa nie upoważnia do pobierania obrazu ani kasowania danych.

`worktree-close` ponownie sprawdza dowód zatrzymania i dokładne ID usług.
Może usunąć wyłącznie zakwalifikowane cache `private/backend` i
`private/frontend` oraz dokładny namespace `groups/<unit_key>` po kontroli
odbiorców. Nie usuwa całego `BuildControl.volume`: zachowuje root control,
`private/ledger`, receipts i provenance, dopóki osobna archiwizacja nie
potwierdzi ich retencji. Aktywny/zachowany kontener, obcy konsument, nieznana
tożsamość albo błąd Dockera blokują `completed`. Trwały plan i znacznik
zamykania blokują nowe zarządzane starty. Receipt ma potwierdzić dokładnie
usunięte podścieżki i namespace. Dopiero potem usuń worktree i zintegrowany
branch, a wynik zapisz w rekordzie.

Jeśli próba została przerwana podczas czyszczenia prywatnego cache i helper
nadal trzyma lease, przypnij identyfikator próby i SHA-256 surowych bajtów
`cache-retirement/attempts/<attempt>/receipt.json` z kontrolnego wolumenu
tego worktree. Z istniejącego worktree użyj:

```sh
just worktree-finish <task_id> <owner> <powód_i_dowód_integracji> completed <attempt>@<receipt_sha256>
```

Wznowienie wymaga tego samego planu, znacznika zamykania, właściciela, profilu
i braku innych konsumentów usuwanego cache. Oryginalny helper musi zakończyć
logowanie. Komenda zachowuje pierwotny receipt i zapisuje terminal
przerwanej próby, po którym jej helper zwalnia lease. Nowa próba ponownie
sprawdza plan i mounty przed usuwaniem pozostałych podścieżek. Stan po
rozpoczęciu retencji wspólnego namespace’u wymaga osobnej diagnozy.

Przed usunięciem worktree wykonaj niezależny inventory z użyciem
zarejestrowanego source/worktree, storage root oraz bieżących i dawnych Compose
project IDs/etykiet. Receipt potwierdza wyłącznie zasoby objęte planem. Jeśli
inventory znajdzie należące do grupy bajty wymagające wycofania, cleanup nie
jest zakończony: zachowaj checkout, zapisz `blocked` z dokładnymi celami i
dokończ kwalifikowaną retencję przed usunięciem worktree i zamknięciem zadania.

**Nigdy nie usuwaj całego `fullmag-shared-*` razem z pojedynczym worktree.**
Wspólne pakiety, Cargo/pnpm, control, ledger, sesje i wyniki pozostają.
Nie ma automatycznej migracji ani zbiorczego kasowania dawnych, nieznanych grup.
Zidentyfikowane i kwalifikowane stare namespace'y nadal wymagają usunięcia;
nierozpoznana tożsamość blokuje closeout zamiast pozostawiać je po cichu.
Cargo registry/git i pnpm store są współdzielone, ale ta zmiana nie ustanawia
ich wspólnego limitu bajtowego. Kwalifikowane zakończenie worktree usuwa jego
prywatny pełny target; niezależny inventory potwierdza, że żaden starszy
namespace nie został pominięty. Długotrwały master nadal wymaga obserwacji
pozostałych części target i BuildKit.

### Wymagane zastosowanie retencji i kontrola historycznych grup

Po każdej publikacji pakietu, zakończeniu etapu builda (również błędem lub
anulowaniem), zwykłym zatrzymaniu po drain oraz domknięciu zadania uzgodnij
receipt dokładnej próby i zastosuj kwalifikowaną retencję. Automatyczny worker
po gotowości API może już wykonać część pracy: przyjmij go tylko na podstawie
receiptu z właściwym attempt, image/config i source identity. Jeśli receipt nie
potwierdza pełnego zakresu albo zdarzenie nie ma wspieranej ścieżki apply,
użyj istniejącej kwalifikowanej procedury. Preview/dry-run nie zamyka etapu.
Brak obsługi lub nierozstrzygnięty owner oznacza `blocked` z dokładnymi
pozostałymi celami i następnym krokiem; nie omijaj blokad i nie kończ zadania
z przemilczanym cleanupem.

Dla grupy pozostającej w użyciu zachowaj tylko zweryfikowany pakiet `current`
i jeden bezpośredni `rollback`. Starsze pakiety i kopie rotacji usuń po
sprawdzeniu pełnego, niecyklicznego łańcucha receipt/rotation oraz braku
aktywnych referencji, lease i pinów. `.development/backups` w pakiecie jest
technicznym materiałem do rollbacku; sama nazwa nie czyni go wynikiem
naukowym. Nie usuwaj bieżącego pakietu, bezpośredniego rollbacku, aktywnego
kandydata ani artefaktu wskazywanego przez uruchomionego konsumenta.

Scaloną i nieużywaną grupę wycofaj przez `worktree-close` po potwierdzonym
drain i sprawdzeniu braku innych konsumentów. Oczekiwany
zakres obejmuje jej prywatne backend build/package i frontend namespace, także
pozostałe po wcześniejszej konfiguracji, oraz tylko jej wpisy `groups/<unit_key>`.
Zachowaj współdzielone Cargo/pnpm i payloady innych grup, control, ledger,
receipty/provenance, wyniki, sesje, ustawienia i aktywne piny/referencje.
Kwalifikowane prywatne pakiety starszej generacji nie mają pozostawać tylko
dlatego, że pochodzą ze starego worktree.

Inwentarz musi łączyć zarejestrowany worktree/source root i rozwiązany storage
root z bieżącym oraz historycznym Compose project ID i etykietami wolumenów.
Stare i nowe schematy należy uzgodnić przed kwalifikacją; filtr wyłącznie po
aktualnym project ID nie wykrywa namespace'ów z poprzedniej tożsamości.
Zestaw kandydatów w planie/receipcie porównaj z niezależnym inventory po
identity i nazwach namespace. Receipt `succeeded` z pustą listą kandydatów nie
zamyka cleanupu, gdy niezależny inventory nadal znajduje należące do grupy
bajty. Obecność polecenia lub receipt nie dowodzi, że wdrożona implementacja
obejmuje każdą historyczną tożsamość. Zweryfikuj zakres apply po pełnej
inwentaryzacji; jeśli pozostają kwalifikowane bajty, cleanup nie jest zakończony.

Każdy checkpoint cleanupu zapisuje fizyczny pomiar przed i po na filesystemie
backing Docker oraz na C: oddzielnie; jeżeli backing image leży na innym dysku,
zmierz i ten wolumen. Zapisz użyte/zajęte bajty, wolne bajty i źródło pomiaru.
`docker system df` pozostaje oddzielną księgowością logiczną — nie sumuj
obrazów i BuildKit jako niezależnych fizycznych bajtów. Bez pomiaru po apply
odzyskane miejsce jest `NOT VERIFIED`.

Stare grupy nie dziedziczą nowego obrazu ani konfiguracji; `docker restart` ich
nie migruje. Wykonaj kwalifikację przez aktualną, przypiętą procedurę i ponów
niezależny inventory. Jeżeli tożsamości lub odbiór starej grupy nie są
rozstrzygalne, pozostaw ją nietkniętą i zapisz `blocked` z dokładnymi nazwami
celów, etykietami/ID oraz warunkiem bezpiecznego wznowienia. Wiek, rozmiar, nazwa,
zakończenie procesu lub brak uruchomionego kontenera same w sobie nie dowodzą
zbędności. Nie używaj globalnego prune ani `compose down -v`.

## Aktualizacja istniejącej grupy ze starszego worktree

Opisane dalej recepty mogą odtwarzać historyczny układ wielu wolumenów.
Zachowaj je do odczytu/recovery; nowa migracja do ADR 0076 odbywa się wyłącznie
dla jednej zatrzymanej/drained grupy, po archiwizacji receipts i kontroli
wszystkich mountów. Nie twórz ani nie usuwaj starych volume’ów automatycznie.

Kod aplikacji i wersja narzędzi operacyjnych mają osobne tożsamości. Przy
zarządzanym `recreate-volume` można wskazać `--helper-source-root` oraz
`--helper-source-commit` jako parę. Launcher musi pochodzić z tego przypiętego
checkoutu helperów; pliki infrastruktury muszą odpowiadać jego commitowi,
indeksowi Git i bajtom na dysku. Oba checkouty należą do tego samego Git common
directory i korzystają z właściwego adaptera hosta: Windows lub Linux/WSL.

```sh
python <helpers>/scripts/docker_dev.py --repo-root <main-checkout> recreate-volume \
  --source-root <app-worktree> --attempt <retained-attempt> \
  --config-sha256 <retained-compose-sha256> --port <retained-port> \
  --helper-source-root <helpers> --helper-source-commit <full-commit-sha>
```

Wskazanie helperów zmienia tylko obraz narzędzi oraz szablon Compose. Live
source, Git aplikacji, jej tożsamość, toolchain, sesje i wybór cache nadal
pochodzą z `--source-root`. Pin trafia do trwałych receipts przed usunięciem
starych kontenerów i jest ponownie sprawdzany przy starcie oraz wznowieniu.
Nie znosi żadnej bramki stopped/drain, kontroli ID i konfiguracji ani recovery.
Nieobsługiwane kombinacje recovery są odrzucane przed mutacją.

Nowy obraz przypina również bajty pary helperów aktywacji. Późniejsze operacje
aktualnym launcherem mogą odczytać je ze wskazanego niezmiennego obrazu; nie
wymagają zachowania tymczasowego worktree helperów. Zwykły restart kontenera
używa wyłącznie już zainstalowanego obrazu i konfiguracji. Dalsze operacje
hostowe na starym worktree wykonuj aktualnym launcherem: jego stara lokalna
kopia nie otrzymuje nowych funkcji przez samą zmianę obrazu.

Migracja jest sekwencyjna. Przed każdym krokiem ponownie sprawdź aktywność:
inny wątek może uruchomić grupę po inwentaryzacji. Działającą grupę odłóż do
naturalnego zatrzymania. Osierocony lease, brak potwierdzonego drain, niezgodne
ID, niedostępny ledger lub brak receipts wymagają właściwego recovery;
nie oznaczają zgody na `--fresh-state`, kasowanie markerów ani powtórzenie Solve.
`recreate-volume` uruchamia nowe usługi i czeka na kwalifikację. Zachowanie
grupy offline wymaga późniejszego zarządzanego zatrzymania z drain.

Stare prywatne wolumeny pozostają do czasu kwalifikacji nowej grupy. Nie
deklaruj odzyskanego miejsca ani współdzielenia na podstawie samego planu:
sprawdź rzeczywiste mounty, nowy receipt, wynik retencji i konsumentów starych
wolumenów przed ich oddzielnym kwalifikowanym usunięciem.

## Weryfikacja

Testy interpreted obejmują pojedynczego publishera przy równoległych żądaniach,
niezależne klucze, przerwanie procesu, niekompletną publikację, błędne ścieżki,
zmieniony payload, prywatny receipt, recovery building/ready, zmianę źródeł,
GC z zachowaniem hardlinków current/rollback i współbieżną rotację pakietu.
Testy host adaptera sprawdzają dokładne etykiety, subpath, inne grupy i blokowanie
własnych lub nieznanych konsumentów. Rzeczywiste mounty/UID muszą zostać sprawdzone
na Dockerze osobno. Pomiar przyspieszenia wymaga tego samego źródła/toolchaina,
zimnego i ciepłego uruchomienia; nie wynika z liczby przechodzących testów.

Dokumentacja pnpm: [store na różnych filesystemach](https://pnpm.io/faq),
[metoda importu pakietów](https://pnpm.io/settings#packageimportmethod).

Dokumentacja Cargo: [profile incremental](https://doc.rust-lang.org/cargo/reference/profiles.html#incremental), [target i miejsce na dysku](https://doc.rust-lang.org/cargo/faq.html).
