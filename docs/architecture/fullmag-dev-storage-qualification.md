# Kwalifikacja pakietu DEV i pracy z retencją na Podmanie

**T04 i T15 przeszły dla opisanych obciążeń w odizolowanym magazynie B.**
Zaliczenie dotyczy zgodności w obrębie jednego commita oraz działania
frontendu i solvera z kontrolą retencji. Nie rozszerzamy tej zgody
na inne grupy, nowe profile pakowania ani inny silnik. Ciągłe skanowanie
co 100 ms spowalnia FEM CPU, więc pozostaje wyłączone. Dla harmonogramu
z pojedynczą kontrolą uzyskaliśmy przedział obejmujący brak różnicy.

- [Macierz T01–T16 i obserwacja magazynu](fullmag-dev-storage-progress.md#macierz-t01t16)
- [Przyczyny wzrostu o 12,96 GB](fullmag-dev-storage-allocation.md)
- [Metoda i kryteria](fullmag-masterplan-storage-p0-p4.md#testy)

## T04 · Walidacja działającego pakietu po zmianie indeksu

Pierwszą próbę na rzeczywistym pakiecie uruchomiono w grupie
`fullmag-worktree-storage-p0-p4-20261230-0f0f066072a8eefa`, port 3374,
Linux w WSL, Podman 6.1.3, `89-real`, backend 4 CPU i 16 GiB RAM.
Ustawiono `FULLMAG_DEV_GIT_INDEX_REUSE=1` wyłącznie dla tej grupy.
Producent budował z lokalnymi zmianami, w tym z nowym plikiem Rust.
Skrót bazowego commita nie określa samodzielnie zawartości tej kompilacji.

| Pin w magazynie B | Wartość |
|---|---|
| Obraz | `sha256:1be90bd707f9921f5c853ddadb26cb781de554c905e8190e97a801864ad5e0ab` |
| Budowanie | `99e1acd6ae7d40b1b60531b6ac5d3c9d` |
| HEAD producenta i konsumenta | `774a131c341fbed28bfd1591c73b90246010b51b` |
| Snapshot producenta | `db25c622a097f3a589a711d75312499b9c4ccfd489443dcd99744cc5260f4a54` |
| Snapshot po dodaniu do indeksu | `7b0ed3b17fcf738f597e9369b6438b6cef86d838a476953a56c3891e11b74afc` |
| Surowy dowód pakietu | `a3b13e6678325aba459a50cc2c3c5de2436166fe901acb931bf1f9bd5e8ee7c0` |
| Klucz publikacji | `0a51fc832de23ef866798330d4e89e9d62c7f200495b9d5d88670950178e47ce` |
| SHA-256 runtime-provenance przed i po | `c7cfdf923364cc217c714d18510df1dd5a9e05346a0210fc759ee400142b0726` |
| SHA-256 dowodu restartu | `95615bbe23d2ee1d53db833d6585f1ac1e67a4aa2ce6ddb1fae2889385237d7c` |

1. `make` zakończył się kodem 0 w 1 319 695 ms. Po publikacji
   pakiet obejmował 25 plików o alokacji 6 584 971 264 B.
2. Sonda uruchomieniowa launchera potwierdziła zgodność z dodatkowym
   plikiem dokumentacji, następnie z plikiem TSX. Dla nowego źródła
   Rust odmówiła trafienia. Po wycofaniu pliku próbnego zgodność wróciła.
3. Do indeksu dodano te same 21 plików, z czego 13 zmian wchodziło do
   tożsamości wykonawczej. Porównano SHA-256 plików z zestawem sprzed
   próby. Ścisłe związanie z nowym snapshotem zwróciło `false`.
   Zgodność potwierdziły niezależnie `docker_dev_up` i czytnik
   `docker_dev_codegen`. Plik porównania w prywatnym control miał SHA-256
   `2f07fe0b1f9c7233a9a442c3dfc142306d2443e80ee5ddc585cdc03ea7a2795e`.
4. Zwykła recepta `docker-dev` zajęła 27,588 s. Instancja API pozostała
   ta sama. Jawna recepta `docker-dev-restart-idle` zajęła 71,132 s
   z zatrzymaniem i ponownym uruchomieniem obu usług. Zachowano ID
   kontenerów. Zapis `ef6e856bd51a45f5a6512dd6ffa95ddc` ma
   `backend_package_cache_hit=true` i `backend_package_git_index_reuse=true`.
   Dziennik wskazuje `reason=git-index`. Nie wystąpił kolejny etap make.
5. Plik uruchomieniowy `dev-git-index-launch-v1.json` miał skrót
   `2ed629aafedd4e42001d5da4d15f0ca8f279e9d9df38eb0451e7ef87d1a13c94`.
   Porównano inode, długości, mtime i bloki wszystkich artefaktów
   bieżącego i poprzedniego pakietu oraz surowe receipty. Wszystkie
   pozostały identyczne. Wersja w logu backendu i po dwóch rzeczywistych
   Solve w `/v2/sessions/current/status` to
   `0.1.0-dev.20261231.g774a131c341f.dirty.sdb25c622a097+9861`.
   Jest to wersja producenta.
6. Osobna seria `6facfbb099054514` sprawdziła dziesięć zmian wejść
   i dwie różne wersje obrazu, w tym powrót do pierwszego programu
   o SHA-256 `db5680d96b0b3a48bb7acd7890e6ed737e557dba7840650fce3842ebacc0833a`.
   W tych obrazach zainstalowano tę samą wersję rustc. Zmiana
   tożsamości toolchaina i CUDA w macierzy była kontrolą wejść,
   bez wymiany sterownika. Nie użyto ponownie pakietu po innym commicie.
   Prawdziwy build i późniejsze obliczenia wykorzystały kartę dla `89-real`.

Na domyślnej ścieżce obowiązuje rygor v1. Włączenie próby dla grupy
nie daje uprawnień recovery, release ani kwalifikacji naukowej.
Ostrzeżenie o braku automatycznego logowania MicroLab nie dotyczyło
lokalnych uruchomień. Dostępu do zdalnych zasobów nie testowano.

## Weryfikacja po poprawkach z przeglądu

Próba z 31 grudnia 2026 r. na tej samej grupie i porcie. Zmiana
wymagała nowego pakietu. Zachowano poprzednią generację z eksperymentu
T04 oraz dowody sprzed odtworzenia. Kontrola identyfikatorów przed i po
próbach obejmuje uruchomiony kontener, czas jego startu i obraz.

| Element | Pin lub wynik |
|---|---|
| Obraz backendu | `sha256:f88ba67a6743a1759eb1251940781eda5472475529f2e0cceb2ddb65fea2fc7b` |
| Budowanie | `2dec436200114e5686b675c444ed8c5e` |
| HEAD i stan | `200e4d48b423a1d537e3b0b21d1a5329595e572a`, dirty |
| Snapshot | `f5f990272801e404f5da349c5a1f69f53a8f040514d164ab2d956b11863d2f2d` |
| Dowód pakietu | `1c858516549aca6903d8a8635fead356b132563c6cc735c036de34b9919bbd9b` |
| Alokacja 25 artefaktów | 6 586 105 856 B, poprzednie 25 artefaktów 6 584 971 264 B |
| Czas zarządzanego odtworzenia z kompilacją | 20 min 35,257 s. Czas operacji obejmuje preflight i uruchomienie usług. |
| `storage-integrity` | `a6c3b77276344d57a421b06ca1281f0e`, 47 min 50,751 s |
| SHA-256 czterech zgodnych zapisów weryfikacji | `9a64269217256166e8ebffab700eaada1462b8f85af9d09bf1d241803220d5b7` |
| Kody wyjścia poleceń gościa | `[0, 0, 0, 0]`, wysłanie potwierdzone |
| Zaliczone testy | Python 88, sesje 5, runner 8, API 12, worker 4. Trzy testy Rust uruchomiono w obu binariach API. |

W osobnych testach kontraktów na hoście 526 z 527 testów zakończyło się
sukcesem. Test wymagający `/usr/bin/make` wywołał błąd braku narzędzia
i przeszedł wśród 88 testów w zarządzanym backendzie. Sprawdzono także
207 testów walidatora odpowiedzi częstotliwościowej. Liczby z oddzielnych
zestawów nie są liczbą unikalnych testów.

### Poprzednio odrzucone Solve

Skrypty z katalogu `examples` uruchomiono przez
`just docker-dev-script-pinned` z nowymi identyfikatorami żądań
i bez zmian bajtów. W każdym przypadku sprawdzono manifest, ponowny
odczyt tego samego wyniku po skrócie i walidator właściwy dla realizacji.
Ścieżki mają końcówkę `_t15_228c491a6e0940d9_{base,gc}`.
Czasy obejmują cały launcher. Te cztery uruchomienia nie wystarczają
do wnioskowania o czasie samego solvera.

| Przykład | Tryb | Czas [s] | Skany | SHA-256 odczytu |
|---|---|---:|---:|---|
| `fdm_gpu_charge_public` | baza | 53,344 | 0 | `dfcb576970ec9be3b5a5d4cd26067e932951058ad0f4fbd1d1f89b02137a6f49` |
| `fem_frequency_response_gpu_free_smoke` | GC | 60,273 | 562 | `e69d639c9ead75229200a781962e98b1d9ec6200558339aecaa4d70b9e8a6faa` |
| `fem_frequency_response_gpu_free_smoke` | baza | 59,161 | 0 | `17f632dea06e899836798a261bfc2dcabf78c14a52f23626c6b75ed53fa504ab` |
| `fdm_gpu_charge_public` | GC | 53,737 | 502 | `c84a2ce57f4b421edcaa5a4763138ec28e072825646fdffca1ed486f6d23508e` |

- FDM wymagał domyślnej obserwacji energii magnetycznej w stacjonarnym
  zadaniu ładunku bez kroku magnetycznego. Usunięto tę domyślną
  obserwację tylko dla tego planu. Jawne żądania wyjść pozostają wiążące.
  W obu wynikach po 17 plików, `cuda_fdm_charge_only`, jedyny moduł
  `charge`, napięcia 0,025 i 0,075 V, składowa Jx około −2·10¹³ A/m²,
  pozostałe składowe zerowe, residuum 1,3811·10⁻¹⁶.
- FEM stosował wymagania dla iteracyjnego rozwiązania GMRES do wyników
  bezpośredniego solvera cuDSS. Rozdzielono kryteria metod i wymuszono
  zgodność dowodów. W obu wynikach po 64 pliki i 2420 wartości,
  `gpu_sparse_direct_cudss` na GPU, bez zastąpienia CPU. Residua
  8,1635·10⁻¹⁴ oraz 8,0991·10⁻¹⁴ przy tolerancji 0,001.
  Zarr zgadza się z binarnym zapisem wektorów w obu próbach.
  Maksymalna różnica składowej między bazą i GC wynosi
  7,1151·10⁻²⁰, względna różnica normowana L2 wynosi 1,5659·10⁻¹⁵.
  W obu przypadkach zadeklarowany szczyt na urządzeniu to 2 668 516 B
  przy dostępnym budżecie 10 972 220 621 B.

### Dodatkowe kontrole periodycznego airboxu

Przykłady CPU i GPU żądały lokalnego zagęszczenia `thin_film` oraz liniowego
podziału powietrza. Ten zestaw nie spełnia wymagań siatki warstwowej.
W obu ustawiliśmy `grading="geometric"` i zostawiliśmy jedną deklarację
periodyczności. Na GPU wystarcza jawne `study.device("gpu", precision="double")`.
Usunęliśmy powtórzenie ustawienia przez etap `change_device`. Serializacja
identyfikatora takiego etapu z poprzedniej, odrzuconej sesji nie była
dostępna. Nie dodano ogólnego mechanizmu eksportu identyfikatorów etapów.
Nowy projekt nie wymaga odtwarzania niedziałającej sesji.

Przy odmowie przed przyjęciem Solve API zachowuje do 1024 znaków początku
błędu. Launcher do 2048 znaków, z ewentualnym oznaczeniem skróconego
środka i końcówką. Dla tej postaci sprawdzamy długości, pozycję znacznika
oraz wszystkie 1007 wspólnych znaków. Obie projekcje nie pozwalają
porównać całego tekstu. Źródło i sesję wiążą odrębne dowody. Nadal
wymagamy jednoznacznego wpisu odmowy, braku wyniku i poleceń, gotowego
runtime, dwukrotnego odczytu i kontrolowanego wygaszenia. Obie usługi
wyszły z kodem 0 po próbie `5b00d58856f943ca8fcfa1f334253b7a`.
Odtworzenie `02b1d9dec42046aa9095178e11d3ad38` zachowało archiwum.

Próba `3ac112deb7c542ad9843e01bbf98c402` (21 min 32,798 s z odtworzeniem,
pakiet `91549d72e856fd747be6e8ac912d1ddbc3aba52327bfb7b7ed0022c150c7ad6f`)
objęła zmieniony skrypt hosta i wymagała kompilacji. Szczyt cgroup
osiągnął 16 GiB, licznik `oom_kill` wyniósł zero.
W tej grupie wykonano obie listy sprawdzeń siatki, siedem konfiguracji
oraz cztery rzeczywiste podziały Gmsh. W gościu QA wywołano bezpośrednio
funkcje testowe z pełnymi listami parametrów i wymaganą wersją Gmsh.
Warstwa dekoratorów pytest została pominięta. SHA-256 modułu i obu
przykładów porównano po zapisaniu ich do checkoutu.

- Kontrola `0587c831e41442428aec34ddf56cd0a9`, skrót wyjścia
  `01af896915f5e13e39401327d728c5b27e4d8819da5bfbff3c6d05bbe13085ce`.
- GPU `be61f60b78314a37_gc` ukończyło dwa punkty, ale ich
  `mfem_coupled_block_assembly=false` przeczyło manifestowi z wartością
  `true`. Pierwszy walidator żądał też licznika GMRES od cuDSS.
  Ten wynik pozostaje negatywnym przypadkiem walidacji.
- CPU `be61f60b78314a37_base` przerwało Solve. Natywne wykonanie
  bez warstwy HTTP również odtworzyło odmowę akceptacji wyniku CG
  w próbie `c578e5f9eb6c448f9966d95b5da94cc3`. Komunikat potwierdzał
  zbieżność według solvera. Ucięto go przed wartością residuum.
  Zachowano oryginał. Sukces polecenia diagnostycznego oznacza tylko
  odtworzenie błędu.

[Kontrakt FEM](../physics/0532-fem-demag-solver-policy-and-runtime-threading.md)
wymaga niezależnego sprawdzenia. Rozwiązanie z poprzedniej prawej
strony może mieć dużą skalę względem nowej. Po nieudanej certyfikacji
skończonego wyniku przy zbieżności zgłoszonej przez CG ze startu
z poprzedniej wartości dopuszczamy jedną próbę od zera. Obie próby
łącznie muszą zmieścić się w oryginalnym limicie iteracji. Zwykła
ścieżka udanej certyfikacji nie otrzymuje dodatkowego mnożenia przez
macierz. Nie podniesiono tolerancji.

W zapisie cuDSS jeden znacznik montażu obowiązuje dla manifestu
i punktów. Poza kontrolami residuum i pamięci wymagamy potwierdzenia
źródła bloków Poissona, rozmiarów układu, rezydencji GPU oraz zgodności
certyfikatu, szwów i strumienia. Testy GMRES nadal dotyczą GMRES.
Czytnik T13 porównuje Zarr i zapis binarny na wszystkich częstotliwościach.
Błędna druga tablica obala dowód także przy zgodnym pierwszym punkcie.

### Ponowna próba po poprawieniu solvera i eksportu

W próbie `6296487030bf4925b742bc7c919cb181` ponownie użyto obrazu
`f88ba67a6743a1759eb1251940781eda5472475529f2e0cceb2ddb65fea2fc7b`,
4 CPU, 16 GiB i architektury `89-real`. Odtworzenie z kompilacją
trwało 21 min 36,300 s. Podstawą był lokalny commit
`26ef3bce0fd9fd34e8d18206b7a851061d85cc64` z niezapisanymi wtedy zmianami.

| Identyfikator | Wartość |
|---|---|
| Snapshot | `0bc5a1526119709a926d80593de69e33aad267b6bc352e1b8c417a49b0e24541` |
| Potwierdzenie publikacji | `c96bcd67c7a702dc0f0d4502dd9194ce1901573d1babeace205375cedd4183d3` |
| Próba natywna `fem-demag-poisson` | `ba5ae7d4196d4c4a8042c6ce8aa8ac87` |
| Wynik GPU, SHA-256 | `76ce08d20054688ca446a7fabdf3be5b575b418d5310ace3b0ef4ac042f2e41e` |
| Wynik CPU, SHA-256 | `61e85d126dc74923e0106fa819b5da1b11e7906cb29a09045dc3c0d13d55ad66` |

Kompilacja testu natywnego trwała 13,071 s, wykonanie 5,729 s.
Obie komendy zakończyły się kodem 0. Test obejmuje zmianę skali obciążenia
o czynnik 10⁻²⁰ oraz zachowanie poprzedniego rozwiązania przy odmowie.

W serii API `5ba4d003c3df4d8d` zakończono oba Solve. Walidator wymagał
wykonania produkcyjnego na wskazanym urządzeniu, z tolerancją 0,001.
Typ wymuszenia w manifeście sprawdzamy względem danych linearyzacji.
Wcześniejszy walidator wymagał stałej nazwy `field`, choć ten przykład
deklarował `uniform_field`. Zachowano obsługę starszej postaci zapisu.

| Urządzenie i metoda | Punkty | Skończone wartości zgodne w obu zapisach | Względne residuum magnetyczne | Czas [s] | Skany |
|---|---:|---:|---:|---:|---:|
| GPU, cuDSS | 2 | 720 | 4,492·10⁻¹⁵ | 56,173 | 524 |
| CPU, Schur | 1 | 360 | 7,114·10⁻⁴ | 59,846 | 0 |

W obu punktach GPU montaż bloków był potwierdzony. Największe
względne residuum Poissona na GPU wynosiło 1,6251·10⁻¹⁴. Poprzedni sprzeczny
wynik wciąż jest odrzucany z powodu znacznika pierwszego punktu.
Różna liczba częstotliwości wyklucza wnioskowanie o względnej szybkości
lub zgodności fizycznej urządzeń z tych dwóch przebiegów.

Kontrole `storage-lifecycle` w Podmanie, próba
`321dadc134c7417492004185fbc4674b`, zakończyły się kodem 0.
Z 649 testów 648 przeszło, jeden pominięto. W obrazie QA z Pythonem
3.10 test identyfikacji wersji użył parsera TOML dostarczanego przez pip.
Nie zmieniono zależności wykonawczych. Po kontrolowanym zatrzymaniu
obie usługi zwróciły 0. Zgodność potwierdzono ponownym odczytem każdego
z 25 plików pakietu bieżącego i 25 plików poprzedniego. Zajmowały
odpowiednio 6 586 155 008 B i 6 586 109 952 B. W inwentarzu 57
katalogów wyników 49 zastanych przed kontynuacją zachowało identyczne
skróty i inwentarze. Powtórzono kontrolę 42 wyników z wcześniejszymi
przypiętymi skrótami, w tym 13 zestawów odpowiedzi.

## Weryfikacja po restarcie WSL i granica ścieżki otwartej CPU

W magazynie B przerwany start `f6cf8968ccb942f0a20f3627fd65b097`
rozliczono wyłącznie jako `failed-confirmed`. Podgląd i zapis zwróciły
ten sam SHA-256 `8945b5c0fb4e8050ee4c5359818aaaccc1e0bb5e87dd5edd95cde8655b379159`.
Próba `373793ff94484832b97ff35a9fca030c` z nowym katalogiem sesji
zbudowała pakiet dla drzewa `81abbdbde4325aa05dc309cf47a830385d9d489c`.
Na tej samej instancji API powtórzono FDM charge GPU oraz FEM
swobodny GPU, periodyczny GPU i periodyczny CPU. Residua wyniosły
odpowiednio 1,38 × 10⁻¹⁶, 8,06 × 10⁻¹⁴, 3,99 × 10⁻¹⁵ i 7,11 × 10⁻⁴.
Potwierdzono ponownie odczyt czterech Zarr po archiwizacji na WSL.

[Osobny test DG0 w CI](https://github.com/MateuszZelent/fullmag/actions/runs/52977475222/job/164028954974)
wykazał błąd przy publikacji po relaksacji PG-BB. Otwarte warianty ABI CPU
przenoszą wymuszenie oraz fazę, ale pomijają nazwę rodzaju wymuszenia.
Wynik natywny zawiera wtedy `field` w punktach oraz `uniform_field`
w nagłówku serii v1. Podczas istniejącej aktualizacji diagnostyki runner
ustala nazwę z tego samego wejścia, z którego zbudował wektory wymuszenia.
Zachowuje fazę, sprawdza zgodność obu serii z punktem i odrzuca obce
etykiety. Ścieżka v15 z jawną nazwą nie korzysta z tego tłumaczenia.
Regresję sprawdzają `storage-integrity` oraz natywna próba
`mapped_dg0_pg_bb_transfers_accepted_nonuniform_state_to_native_response`.
Cztery powtórzenia z poprzedniego akapitu poprzedzały tę zmianę.

## Co zmienił przegląd

Przegląd Antigravity objął 14 wybranych plików źródłowych w worktree
przed drugą kompilacją. Recenzent nie otrzymał wyników ani dostępu do
silnika. Poniżej podano wynik sprawdzenia uwag w repozytorium i próbach
lokalnych. Recenzent nie weryfikował kolejnych poprawek.

| Ryzyko | Ustalenie i odpowiedź |
|---|---|
| Zachowane mtime i długość | Odtworzono nieaktualny SHA po edycji i po podmianie pliku. Dodano do klucza urządzenie, inode, tryb i ctime. Stary format pamięci skrótów jest pomijany. Nie wymusza to czytania wszystkich niezmienionych plików przez Git. |
| Uszkodzone pochodzenie pakietu | Brak pliku, ucięty JSON i powtórzone klucze przerywały opcjonalną sondę. Teraz wykluczają skrót. Pełne kontrole ścieżek i pakietu pozostają wymagane. Obecność poprzedniego skrótu konfiguracji wyklucza wyjątek w recovery. |
| Podman po odtworzeniu | Obie kontrole nieobecności wymagają tego samego pełnego ID, kodu 1 natywnego `container exists`, dokładnego komunikatu z interfejsu zgodności oraz pustego wyniku listy. Odświeżenie frontendu uruchamia kontrolę zdrowia przypiętego kontenera także w środowisku bez automatycznych kontroli. Testy tych negatywnych ścieżek używają atrap. |
| Utrwalenie workspace | Jedno wywołanie `syncfs` na deskryptorze katalogu przed publikacją gotowości zastępuje globalne `sync`. Inne grupy mogą nadal używać tego samego systemu plików. Po podmianie pliku JSON utrwalamy też katalog nadrzędny. |
| Wyjścia FDM | Przed publikacją i przy odtwarzaniu sprawdzamy moduł, urządzenie, brak fallbacku i zgodność migawki. Niekompletna kopia w prywatnym katalogu nie pojawia się jako kompletna. Ostatnie kopiowanie do projektu nadal podlega dzierżawie i regułom wznowienia. Nie wprowadzono automatycznego ponownego Solve. |
| FEM z cuDSS | Sprawdzamy źródło residuum, urządzenie rozwiązane przez plan, liczniki, tolerancję i dane solvera w punktach oraz diagnostyce. W ścieżce periodycznej uwzględniamy plik par i zapisujemy faktyczną tolerancję. Do odczytu służy istniejący mechanizm bezpiecznego otwierania artefaktów. |

### Granice potwierdzenia

- Blokada klucza chroni pojedynczą publikację. Inne klucze mogą budować
  równolegle. Próba GC nie czeka z blokadą wyłączną za aktywnym producentem.
  Nie skracamy dzierżawy w trakcie kompilacji lub kontroli tylko dlatego,
  że klient mógł utracić łączność.
- Kontrole indeksu są celowo węższe od pełnej deduplikacji między grupami.
  Otrzymanie cudzej kopii przez cache nie czyni grupy producentem. Nie ma
  zgody na zamianę tożsamości takiego pakietu. Brak optymalizacji częściowego
  `git add` oznacza możliwy dodatkowy build.
- Weryfikacja pamięci na GPU następuje w solverze po analizie macierzy.
  Zerowa pozycja dla buforów CPU Bernstein w P1 nie oznacza zerowego zużycia
  VRAM. Raport cuDSS sprawdzamy także względem budżetu urządzenia.
  Pole rezerwacji GPU na etapie planowania może wynosić tylko 1 B bez
  jawnej deklaracji. Nie jest to globalna rezerwacja VRAM dla wielu grup.
  Globalna rezerwacja dysku ma osobny dziennik.
- Aliasy SONAME powstają przez `os.link`. Odmowa pełnego rozliczenia po
  wykryciu nieoczekiwanego symlinku pozostaje celowa. Historyczny rejestr
  źródeł dopuszcza tylko bezpośrednie katalogi pod `worktrees`. Stosowanie
  prefiksu grup worktree do tych wpisów ma uzasadnienie w walidatorze.
- Pomiary solvera po poprawkach korzystały tylko z nowego obrazu.
  Pierwszy eksperyment T04 miał odrębne piny i zestaw danych.
- Przy inspekcji wolumenu odróżniamy dokładny mount grupy od dostępu
  do całego katalogu. Zajęta kontrola nie wstrzymuje odczytu już
  opublikowanych dziennych rekordów. Niestabilny spis można ponowić
  w tym samym oknie. Taki odczyt nigdy nie upoważnia do usuwania.
- Plan FDM z aktywnym modułem prądu wymaga jawnego GPU i trybu
  ścisłego już w `current_transport.rs`. Nie zmieniono zachowania
  `auto`. Worker odrzuca kontekst zamrożonego etapu w tej ścieżce.
  Wynik stacjonarny nie staje się potwierdzeniem kroku czasowego.
- Pliki pomocnicze magazynu i kompilatora są wejściami obrazu w
  [docker_dev.py](../../scripts/docker_dev.py). Skrócona lista sondy
  usługi sama nie rozstrzyga o dopuszczeniu obrazu.
- Preflight FEM dolicza periodyczne pary. Drobne pliki analizy FMR
  korzystają z zapasu na metadane. Nie zarezerwowano równocześnie
  teoretycznego maksimum dla każdego z trzech opcjonalnych plików
  (po 16 MiB). Limity odczytu, sumy i publikacji obowiązują również po
  obliczeniach. Ponadwymiarowy zestaw może zostać odrzucony na tym
  późniejszym etapie. Nie sprawdzano plików o maksymalnej wielkości.

## T15 · GC podczas pracy

### Plan powtórzenia T15

Przed pomiarami przyjęto kolejność baza i GC w parzystych parach,
GC i baza w nieparzystych. Każdą partię rozpoczynają cztery pary rozgrzewające procesy.
Oba ramiona każdej pary używały tego samego hosta i obrazu.
Worker z `nice 19` wywołuje `Store.collect(max_entries=0, bounded=True,
preview=True)` dla trzech wpisów syntetycznych w odrębnym katalogu.
Sprawdza dowiązania, skróty i stan przy ponownym zajęciu blokady.
Odstęp w nowej próbie wynosi 100 ms. Jest krótszy od 5 s pierwszego
ponowienia w zwykłym harmonogramie. Wcześniejsza próba przeciążeniowa
z odstępem 10 ms pozostaje odrębnym pomiarem. Nie uśredniamy obu serii.

- Dla HMR 360 par, 20 wywołań `/v2/platform/health` w każdym ramieniu,
  WebSocket i odczyt zmienionej strony HTTP. Ciągłość instancji API i obu
  usług podlega sprawdzeniu.
- Dla łącznej przepustowości 360 par. Trzech pracowników w izolowanych
  grupach kompiluje, publikuje, odtwarza i uruchamia programy kontrolne.
  Czas grupowy trwa od wysłania pierwszego polecenia do odczytu ostatniego
  wyniku. Mierzone są programy próbne. Czas pełnego buildu Fullmaga podajemy osobno.
- Dla natywnego wykonania zaczynamy od 120 par na każdą realizację.
  Mierzymy stałą pracę od startu procesu do wyjścia wraz z zapisem
  artefaktów w odrębnym katalogu weryfikacji. W parach muszą zgadzać
  się problem, żądana i rzeczywista realizacja, liczba kroków albo
  punktów odpowiedzi i wynik. Osobna próba przez API sprawdza publikację
  rzeczywistych projektów. Metod nie łączymy w jedną statystykę.
- Podajemy medianę ilorazów w parach i 95% przedział percentylowy z 4000
  losowań pełnych par ze zwracaniem, ziarno 1031. Dla API liczymy iloraz
  kwantyli na całych ramionach i ponownie próbkujemy całe pary. Dla
  niejednoznacznych wyników podwajamy liczebność wraz z pierwszą serią.
  Nie usuwamy długich obserwacji. Wskaźniki czasowe porównujemy górną
  granicą, przepustowość dolną, zgodnie z pkt 10.3 masterplanu.

### Wyniki przy odstępie 100 ms

W tabeli podano mediany czasu dla obu ramion w ms oraz statystyki
ilorazu z GC / bez GC. Wiersze API dotyczą kwantyli z 7200 wywołań
dla każdego ramienia. Wyższa przepustowość oznacza większą ilość pracy
w sekundzie. Wynik trzech agentów pochodzi z oddzielnego eksperymentu
z tym samym budżetem i liczbą zadań w każdym ramieniu.

| Pomiar | Pary | Baza [ms] | GC [ms] | Iloraz czasu i 95% przedział | Iloraz przepustowości i 95% przedział |
|---|---:|---:|---:|---|---|
| FDM CPU, relaksacja | 240 | 209,261 | 209,851 | 1,003609 [0,992344–1,019685] | 0,996404 [0,980695–1,007715] |
| FDM GPU, 10 kroków | 120 | 616,140 | 616,620 | 1,008867 [0,993397–1,018237] | 0,991211 [0,982089–1,006647] |
| FEM CPU, odpowiedź częstotliwościowa | 240 | 609,818 | 613,682 | 1,010204 [1,005215–1,018016] | 0,989899 [0,982303–0,994812] |
| FEM GPU, relaksacja | 120 | 1124,300 | 1134,586 | 1,002941 [0,996577–1,017334] | 0,997068 [0,982962–1,003440] |
| Trzech agentów | 360 | 175,155 | 175,080 | 0,998989 [0,983712–1,016056] | 1,001013 [0,984198–1,016557] |
| HMR, komunikat | 360 | 615,096 | 623,665 | 1,012276 [0,996517–1,026681] | — |
| HMR, zmieniona treść strony | 360 | 831,831 | 810,420 | 0,998233 [0,980100–1,009702] | — |
| API p50 | 360 | 1,762 | 1,764 | 1,000806 [0,993625–1,008376] | — |
| API p95 | 360 | 2,370 | 2,321 | 0,979449 [0,955817–1,006421] | — |

Dla pierwszych 120 par CPU górne granice czasu wyniosły 1,036674 i
1,023471. Obie serie powiększyliśmy o kolejne 120 par bez odrzucania
pierwszych. W 720 mierzonych parach wykonano 4180 skanów. Wszystkie
obliczenia zachowały żądany backend i urządzenie, tryb ścisły oraz
podwójną precyzję. Maksymalny bezwzględny błąd składowej pola końcowego
względem pierwszego przebiegu danej partii wyniósł 4,45·10⁻¹⁶ lub mniej.
Dla FEM CPU porównywano też SHA-256 pliku skalarów. Dla każdej serii
wymagano tych samych wejść IR, liczby kroków albo punktów, tożsamości
programu i zgodności energii końcowej. Dla HMR w 2936 skanach wymagana
była ciągłość obu usług, zmiana treści strony i niezmienny nagłówek
`x-fullmag-api-instance`. Próba obejmowała WebSocket i HTTP. Nie mierzyła
płynności renderowania WebGL. Przepustowość agentów obejmuje 780 skanów
i wymaga jednoczesnej pracy trzech procesów kompilacji.

### Decyzja o częstotliwości kontroli

Wszystkie granice przedziałów czasowych i przepustowości przy 100 ms
mieszczą się w progach 2%, 3% i 5% dla odpowiednich metryk. W FEM CPU
widać jednak powtarzalny koszt około 1,02%. Zgodnie z pkt 10.3
**ciągłe skanowanie co 100 ms nie przechodzi kwalifikacji**.
Nie dodaliśmy takiej konfiguracji do usług.

Powtórzyliśmy FEM CPU w 240 kolejnych parach. Worker zaczyna od jednej
kontroli i czeka 5 s przed ewentualną kolejną. To minimalny czas
pierwszego ponowienia po zajętej blokadzie w
[workerze utrzymania](../../docker/all-in-one/backend_auto_maintenance.py).
Przy sukcesie zwykła operacja kończy się po jednej kontroli.
W każdym mierzonym ramieniu z GC faktycznie wystąpił jeden skan,
łącznie 240. W ramionach bazowych skaner był wyłączony.

| FEM CPU, odstęp 5 s | Baza | GC | Mediana ilorazów w parach i 95% przedział |
|---|---:|---:|---|
| Czas [ms] | 590,142 | 593,184 | 1,000604 [0,997404–1,007195] |
| Przebiegi/s | 1,694509 | 1,685818 | 0,999397 [0,992857–1,002604] |

Obie granice spełniają warunek dla solvera. Nie stwierdziliśmy
powtarzalnego spowolnienia w tej serii. Mediana ilorazów w parach
może różnić się od ilorazu median. Błąd składowych pola wyniósł zero.
Próba nie testuje wielogodzinnej presji na dysk ani usuwania
historycznych pakietów. Dla pozostałych pomiarów wykorzystano
bardziej intensywną serię przy 100 ms. T15 nie zastępuje pomiarów
pełnych, zimnych buildów dla wszystkich przyszłych zmian profilu.

### Odtwarzanie obliczeń

W każdym CSV ujemne numery par oznaczają pierwszą rozgrzewkę. Przy
łączeniu partii zachowano tylko pierwszą rozgrzewkę i wszystkie pomiary
po rozgrzaniu. Partii dodatkowej z innym odstępem nie łączymy z główną.

```sh
python3 -B scripts/podman_storage_performance.py \
  docs/architecture/fullmag-dev-storage-agents.csv \
  docs/architecture/fullmag-dev-storage-hmr.csv \
  docs/architecture/fullmag-dev-storage-native.csv \
  docs/architecture/fullmag-dev-storage-cadence.csv
```

| Zakres | Pary od zera | Próba lub zestaw | SHA-256 receiptu albo identyfikator API |
|---|---|---|---|
| 4 realizacje | 0–29 | `0a082956906d4720ba042570b6ddb48b` | `299ffd98f2ff8fd0c640ed4dd7822265aea2f9228618b35f3ff8ec91e8c74bc5` |
| 4 realizacje | 30–59 | `63f98bae7a304048b4e1a34341f9306c` | `3a2248d8fca4c4d0ec279a57c734ef3b59197991a469d43906a6ead319e0ba1e` |
| 4 realizacje | 60–89 | `af07e11626f540eb82743e533aa8de3d` | `f5527e6a6f05a53ef7cc1b28890831d7d1f6e2f44fcd2213412c9ddcff415aeb` |
| 4 realizacje | 90–119 | `098c0b39bfed4c3cabb33c06b6e44907` | `33c47ec24bff9e95418df1dcc68409d2d16415a15860a8a715453bad725554c3` |
| CPU | 120–239 | `3ca004a5d86242b9969ee9d4819ab2ba` | `bdce05add25d9757940b79380ecc567651862f6b27096444e6cdc17112e141d9` |
| HMR | 0–89 | `23c97d6b54ca473f` | `d0550182-396f-444c-a155-39f335695830` |
| HMR | 90–179 | `23ee01a350134820` | `d0550182-396f-444c-a155-39f335695830` |
| HMR | 180–269 | `f2fdd5292c2e4f2c` | `d0550182-396f-444c-a155-39f335695830` |
| HMR | 270–359 | `2351667677c84927` | `d0550182-396f-444c-a155-39f335695830` |
| Agenci | 0–359 | `c454c556f0ee4052` | kontrola równoczesności |
| FEM CPU, 5 s | 0–239 | `97081a4840a141a982f173f58b693243` | `fc578301f7d66b1dc5b9cd48f5d73ea95e94743b651b9dcab6150d2bbd5fd78c` |

### Próba bez wyniku

Pierwszy kontroler pomiarów otrzymał SIGTERM. Samo jego wyjście nie
oznaczało zakończenia procesu gościa. Odczekaliśmy do powrotu do znanego
zestawu procesów, potwierdziliśmy stan API, ostatni kompletny wynik,
pustą kolejkę, właściciela, konfigurację i stan blokad. Pod blokadą
zachowaliśmy oryginalny dokument oraz poprzedni stan i opublikowaliśmy
informację o utracie kontrolera. Po wyjściu pomocnika pod nową blokadą
sprawdziliśmy dziennik, tożsamość obu usług i wyłączność dostępu.
Rezerwacja 32 GiB została rozliczona, zaległe saldo spadło do 0 B.
Było to jednorazowe rozliczenie operacyjne. Nie ustalono wyniku polecenia
w gościu ani pochodzenia sygnału. Żadna para z tej próby nie weszła do CSV.

- Próba `c904e0498be448cca5a03da886645330`, stan `failed-confirmed`.
- Wejście `bebd00b048d72b4824b90d7cbc455e35f651df09c54f6ee7feba64abb8297efe`.
- Plan `67b2c15f66eec4d2c3d333252a2bbbc4211b8b62912500b6c514b8d226515c68`.
- Wynik rozliczenia `4f0e0a0a0553ca33d2ba58c4d39a4148061907c97e5278687adb62980ab3f373`.
