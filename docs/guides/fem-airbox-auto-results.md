# Fullmag FEM — automatyczny dobór airboxa i siatki

**10 grudnia 2026 r.** Wszystkie sześć przebiegów zakończyło się po jednym
zaakceptowanym kroku w podwójnej precyzji. Pary CPU i GPU użyły identycznych
siatek. Przy otworze o średnicy 3 nm mediana liniowego rozmiaru tetraedrów
w materiale była o 27,7% mniejsza niż w pierścieniu kontrolnym. Automat
zachował wszystkie zadane limity.

[Prezentacja PDF](assets/fem-airbox-auto/Fullmag-Automatyczna-siatka-FEM.pdf) · [Edytowalny PowerPoint](assets/fem-airbox-auto/Fullmag-Automatyczna-siatka-FEM.pptx) · [Wyniki obliczeń](assets/fem-airbox-auto/native-verification.json)

- Slajdy 5–10 wyprowadzają równanie poprawki brzegowej i kryterium doboru wymiarów. Wybrane pudełko jest najmniejsze w badanej rodzinie zagnieżdżonych pudełek, które przechodzą test estymatora. Błąd rzeczywisty wymaga porównania z rozwiązaniem referencyjnym.
- Slajdy 23–27 pokazują otwór, sterowanie rozmiarem, niezależne przekroje i porównanie z polem w otwartej przestrzeni.
- Slajd 28 zawiera porównanie CPU i GPU. Slajdy 29–32 pokazują ustawienia w Pythonie i w interfejsie. Slajdy 33–35 pokazują, kiedy automat odrzuca gyroid z pliku STL i jak krzywizna zmienia zalecane rozmiary elementów na osobnej siatce. [Kontrola obsługi STL w wersji v8](assets/fem-airbox-auto/public-routes.json)

![Pierścień kontrolny oraz okolica otworu w górnej warstwie](assets/fem-airbox-auto/defect-strip.png)

## Otwór w górnym pasku i ponowna kontrola granicy

Wersję `fullmag.automatic-fem-mesh.v8` sprawdzono na commicie
`7045999dcbeabe109ec6a33798c04aa569f5d4b0`. Wszystkie sześć skryptów z katalogu
[airbox_auto_qualification](https://github.com/MateuszZelent/fullmag/tree/7045999dcbeabe109ec6a33798c04aa569f5d4b0/examples/airbox_auto_qualification)
wykonało po jednym kroku relaksacji o czasie `1e-17 s` w podwójnej precyzji.
Dla każdej pary potwierdzono w metadanych zrealizowane silniki
`fem_cpu_native` oraz `fem_native_gpu`, status `measured` i identyczność
bajtową topologii FMMT. Wspólna próba DEV to
`0a8769ca4ed2433ea8f71bbcc976b339`, a SHA-256 konfiguracji to
`b3eb6988ca5c8d3fd04ce13cfc464bf852af3c0e1fe06fdb8157e31e3c39d34f`.
We wszystkich trzech rekordach GPU pola `solver_gpu_name` i `solver_gpu_ordinal`
mają wartość `null`.

| Geometria | Airbox [nm] | Tet4 | DOF P2 | Sondy geometrii | Błąd pola / limit | Sondy pola | Maks. różnica CPU–GPU [A/m] |
|---|---|---:|---:|---:|---:|---:|---:|
| Pełne paski | 36 × 24 × 24 | 77 536 | 105 777 | 129/129 | 0,9040 | 15 | 2,25 × 10⁻⁷ |
| Powłoki | 60 × 60 × 28 | 232 553 | 314 001 | 149/149 | 0,9415 | 27 | 8,08 × 10⁻⁷ |
| Paski z otworem | 36 × 24 × 24 | 244 285 | 329 935 | 149/149 | 0,8006 | 27 | 3,68 × 10⁻⁷ |

Błąd pola w tabeli dotyczy interpolacji na siatce. Ostatnia kolumna zawiera
największą normę różnicy wektorów `H_demag` na CPU i GPU w tych samych
punktach. Dla pasków z otworem do piętnastu punktów w warstwach i szczelinie
dodano dwanaście przy defekcie. Leżą na wysokości z = 4 nm, na promieniach
0,8 nm w powietrzu oraz 1,8 nm w materiale, co 60° od 15°. Maksymalne różnice
wyniosły odpowiednio 3,68 × 10⁻⁷ i 2,08 × 10⁻⁷ A/m. Zgodność urządzeń po jednym kroku
sprawdza wykonanie. Zbieżność rozwiązania wymaga dodatkowego porównania
z niezależnie zagęszczonym wzorcem.

### Porównanie pól we wszystkich węzłach

Dodatkowo porównaliśmy pole rozmagnesowujące w pełnych tablicach węzłowych
po pierwszym kroku. Dla każdej pary zgadzają się identyfikator topologii,
mapa lokalnych węzłów, maska aktywnego materiału i czas solvera. Maksima
policzono po wszystkich węzłach siatki, a RMS po węzłach aktywnych magnetycznie.

| Geometria | Wszystkie węzły | Aktywne węzły | Maks. różnica [A/m] | RMS w materiale [A/m] |
|---|---:|---:|---:|---:|
| Pełne paski | 13 720 | 6 491 | 3,22 × 10⁻⁶ | 2,85 × 10⁻⁷ |
| Powłoki | 40 198 | 16 997 | 4,58 × 10⁻⁶ | 3,51 × 10⁻⁷ |
| Paski z otworem | 42 404 | 30 734 | 6,71 × 10⁻⁶ | 3,79 × 10⁻⁷ |

Wartości maksymalne z sond i ze wszystkich węzłów dotyczą różnych zbiorów
punktów. [Porównanie pól węzłowych](assets/fem-airbox-auto/porownanie-pol.json) · [Indeks pól](assets/fem-airbox-auto/indeks-pol.json)

### Śledzenie tej samej szczeliny

Przykłady odejmują walec o średnicy 3 nm od górnego paska. Uruchom wariant
[dla CPU](https://github.com/MateuszZelent/fullmag/blob/7045999dcbeabe109ec6a33798c04aa569f5d4b0/examples/airbox_auto_qualification/airbox_perforated_cpu.py)
oraz [dla GPU](https://github.com/MateuszZelent/fullmag/blob/7045999dcbeabe109ec6a33798c04aa569f5d4b0/examples/airbox_auto_qualification/airbox_perforated_gpu.py).
Oś walca przechodzi przez x = 4 nm, y = 0. Po zmianie siatki automat ponownie
przecina tetraedry wzdłuż pierwotnej prostej. Odcinek powietrza musi zawierać
poprzedni środek i stykać się z tym samym materiałem po obu stronach. Brak
prześwitu na tej linii trafia do `geometry.missing_clearances`. Pomiar drugiego
otworu w tym samym pasku nie może zastąpić brakującego odcinka.

Pierwszy pomiar dał pięć sond otworu na 1 858 Tet4. Po zwiększeniu
rozdzielczości krzywizny do współczynnika 0,60 automat odtworzył pięć
odcinków i dodał trzynaście nowych na 3 883 Tet4. Najmniejsza szerokość
wyniosła 2,905 nm. Odpowiada jej lokalny cel 0,214 nm w powietrzu.
Na gotowej siatce 26 ze 149 sond przecinało otwór. Lista utraconych
prześwitów była pusta. Metoda obejmuje otwory, które wykryła siatka wstępna.

Na przykładowej linii w płaszczyźnie z = 4,076 nm szerokość zmieniła się
z 2,782 nm przez 2,914 nm do 2,984 nm. Dla szerokości po drugim pomiarze
cel wynosi `h = 0,59 × 2,914 / 8 ≈ 0,215 nm`. Pole rozmiaru ma postać walca
wzdłuż tej linii o promieniu `1,5h + 0,65 × 4h ≈ 0,881 nm` i długości
`2,914 nm + 3h ≈ 3,559 nm`. Obrót sondy obraca również walec.
[Wzory i kryteria pomiaru](https://github.com/MateuszZelent/fullmag/blob/7045999dcbeabe109ec6a33798c04aa569f5d4b0/docs/physics/fem-field-guided-meshing.md)

### Wynik doboru gradacji i pomiar lokalny

W każdej geometrii automat wybrał współczynnik gradacji 1,50 przy tolerancjach 3 000 A/m i 4% oraz
budżecie 480 000 DOF P2. Dla otworu jedna poprawka obniżyła wskaźnik pola
z 1,697 do 0,801 i usunęła trzy naruszenia geometrii. Przy gradacji 1,30
po dwóch poprawkach wskaźnik pola spadł do 0,633, ale jedna cięciwa miała
1,386 dopuszczalnej długości. Wskaźnik granicy dla marginesu 3 nm wyniósł
3,274, a dla 6 nm spadł do 0,867.

### Niezależny pomiar wokół otworu

Wybierz tetraedry górnego paska o środkach w zakresie 2,5 < z < 5,5 nm.
Porównaj pierścienie 1,5 ≤ r < 2,0 nm wokół osi otworu i wokół osi
kontrolnej przy x = −4 nm, y = 0. Niech V oznacza objętość tetraedru.
Mediana ∛V wyniosła 0,1450 nm
przy otworze (4 420 Tet4) i 0,2004 nm w polu kontrolnym (1 843 Tet4).
Oznacza to spadek o 27,7%. W każdym z 12 sektorów po 30° mediana była mniejsza od
mediany całego pierścienia kontrolnego.

Przetnij tetraedry prostymi, ograniczając ich parametr do przedziału,
w którym wszystkie współrzędne barycentryczne są nieujemne. Posortuj
odcinki według początku i sprawdź ciągłość pokrycia. Zmierz najdłuższy
odcinek w pojedynczym tetraedrze. W otworze poprowadź średnice na wysokości
3,27, 4,17 i 4,86 nm, od 7° co 15° na każdej wysokości. W materiale użyj
linii równoległych do osi otworu, od 7° co 15° na pełnym okręgu.

| Położenie | Liczba linii | Tet4 na linię | Najdłuższy odcinek | Limit |
|---|---:|---:|---:|---:|
| Powietrze w otworze | 36 | 33–43 | 0,331 nm | ¼ zmierzonej szerokości |
| Ferromagnetyk przy r = 1,85 nm | 24 | 38–49 | 0,413 nm | ⅓ grubości |

Wszystkie 60 przekrojów miało ciągłe pokrycie. Zmierzona średnica wyniosła
2,9938–2,9999 nm. W dziewięciu dodatkowych przekrojach prostopadłych do
pasków najdłuższe odcinki miały 0,870 nm w szczelinie i 1,087 nm w materiale.
Każdy z 244 285 tetraedrów miał dodatnią objętość.

### Wzorzec pola w pobliżu ścianki

Wartość odniesienia w przestrzeni otwartej wyznaczono dla zadanej
magnetyzacji początkowej. Do pola pełnych pasków dodano pole ładunku na
ściance otworu. W górnym pasku magnetyzacja jest skierowana wzdłuż −x,
a normalna z materiału do otworu jest skierowana do osi walca. Gęstość
ładunku powierzchniowego wynosi więc `Mₛ cos θ`. Całkowanie wzdłuż osi
walca jest analityczne. Pozostałe całki rozwiązano numerycznie i sprawdzono
wyniki po podwojeniu rzędu kwadratury.

Porównaj wektory po pierwszym kroku FEM z dwiema reprezentacjami tego samego
wzorca. Wartość punktową oblicz w położeniu sondy. Drugą wartość uzyskaj
przez projekcję z diagonalną macierzą mas na wspólne węzły P1 oraz
interpolację w tetraedrze sondy. W tabeli podano pierwiastek ze średniej
kwadratów norm różnic wektorów po sześciu punktach na każdym okręgu.

| Położenie | Wzorzec punktowy [kA/m] | Wzorzec po projekcji P1 [kA/m] |
|---|---:|---:|
| Powietrze, r = 0,8 nm | 1,23 | 1,13 |
| Ferromagnetyk, r = 1,8 nm | 12,54 | 1,32 |

Przy ściance interpolacja silnie zmienia odczyt. Oba porównania dotyczą tego
samego rozwiązania. Do oceny pola punktowego potrzebny jest osobny test
zbieżności przy zagęszczaniu siatki.

### Porównanie z wcześniejszym polem rozmiaru

Wersja `fullmag.automatic-fem-mesh.v6` z commita
`3723e8dc236624b75b8ddcdae19a25c8c1c99bbe` używała pól o kształcie
prostopadłościanów równoległych do osi. W tym samym przykładzie miała
286 834 Tet4, 387 178 DOF P2 i 130 sond. Po wprowadzeniu obróconych walców
i powtórnym śledzeniu sond siatka ma o 42 549 tetraedrów mniej. W obu
przypadkach dobrano ten sam airbox i tę samą gradację.

Po korekcie sumowania strumieni na krawędziach i w narożnikach oszacowany
błąd obcięcia w płaskiej szczelinie pełnych pasków wyniósł 9 956,30 A/m
dla marginesu 3 nm oraz 2 323,83 A/m dla 6 nm przy limicie 2 395,09 A/m.


## Gyroid o okresie 40 nm

**Pełny automat w wersji v8 odrzuca gyroid z pliku STL.** Ograniczenie dotyczy
sposobu zapisania geometrii. Fullmag potrafi automatycznie siatkować bryły
tworzone w OpenCASCADE, także po operacjach logicznych. Współosiowe powłoki
i paski z otworem przeszły próby FEM na CPU i GPU. Importowana geometria
trafia na wspólny warunek wejściowy automatu przed wyborem granic i rozmiarów.
[Sprawdzenie geometrii](https://github.com/MateuszZelent/fullmag/blob/7045999dcbeabe109ec6a33798c04aa569f5d4b0/packages/fullmag-py/src/fullmag/meshing/_gmsh_occ.py#L130) · [Wejście do automatu](https://github.com/MateuszZelent/fullmag/blob/7045999dcbeabe109ec6a33798c04aa569f5d4b0/packages/fullmag-py/src/fullmag/meshing/_automatic_mesh.py#L531)

Badaliśmy skończoną komórkę o boku 40 nm. Dla X = 2πx/a, Y = 2πy/a, Z = 2πz/a
ściankę wyznacza warunek |cos X sin Y + cos Y sin Z + cos Z sin X| ≤ 0,40.
Przetestowaliśmy pliki o 23 856, 63 816 i 110 328 trójkątach. Każdy plik
sprawdziliśmy w pięciu trybach. Były to podgląd wymiarów, podgląd z propozycją
siatki i trzy warianty przygotowania FEM z automatem dla samego powietrza,
samego materiału i obu razem. **Wszystkie 15 prób** zwróciło ten sam komunikat
`automatic mesh preparation requires native OCC magnetic bodies`. Dla gyroidu
przygotowanie zakończyło się przed uruchomieniem solvera.

**Osobny eksperyment geometryczny.** Z równania powierzchni utworzyliśmy
trzy zgodne siatki pomocnicze Tet4 z oznaczeniami obu ośrodków. Detektor
Fullmaga otrzymał po 96 sond startowych dla każdego ośrodka. W zestawieniu
pozostają odcinki, których oba końce leżą wewnątrz kostki o boku 34 nm
współśrodkowej z komórką. Dla każdego odcinka sprawdziliśmy ośrodek
w dziewięciu punktach od 10% do 90% długości, korzystając z równania G.

| Podziały na oś | Tet4 | Najkrótszy wykryty odcinek w materiale | Najkrótszy zgłoszony kanał | Poprawne odcinki w powietrzu |
|---|---:|---:|---:|---:|
| 23 | 138 954 | 3,02 nm | 0,10 nm, błędny | 20/22 |
| 35 | 433 872 | 3,01 nm | 14,33 nm | 23/23 |
| 47 | 928 248 | 3,05 nm | 14,26 nm | 20/20 |

Na najgęstszej siatce wszystkie 54 wewnętrzne odcinki ścianki przeszły
kontrolę dziewięciu punktów. Dla 32 z nich kryterium krzywizny obniżyło
zalecany rozmiar względem jednej trzeciej grubości. Mediana zmalała z 1,133
do 1,019 nm. Dla 20 kanałów mediana jednej czwartej szerokości wyniosła
3,749 nm. Podane minima dotyczą próbki odcinków. Są to zalecenia detektora
przed generowaniem docelowej siatki. [Algorytm pomiaru](https://github.com/MateuszZelent/fullmag/blob/7045999dcbeabe109ec6a33798c04aa569f5d4b0/packages/fullmag-py/src/fullmag/meshing/_mesh_features.py#L462)

Dla gyroidu z pliku pozostaje zbudowanie zgodnej siatki pilotażowej
z powierzchni, sprawdzenie ciągłości kanałów, wygenerowanie siatki
z lokalnymi ograniczeniami oraz niezależne porównanie pola. Model nieskończonej
sieci wymaga ponadto okresowych warunków brzegowych. Test dotyczył jednej
skończonej komórki.

Osobny prototyp STL oszacował bok 120 nm dla jednorodnie namagnesowanego gyroidu. Slajdy 36–40 przedstawiają siatki z pliku STL i test wpływu granic. [Opis prototypu, kod i wyniki](../../examples/airbox_auto_qualification/stl_gyroid/README.md)

## Co sprawdzono w Fullmagu

[PR #725](https://github.com/MateuszZelent/fullmag/pull/725) dostarczył sterowanie
gradacją oraz podgląd rozmiaru airboxa i automatycznej siatki. Użytkownik
potwierdza zmianę wymiarów Universe. Przy pełnym doborze do formularzy trafiają
wartości z raportu. Wariant ręczny pozwala skopiować same wymiary.
W końcowych sześciu raportach sprawdzono wartości ustawień i liczby zastosowanych
pól lokalnych. Dla paska z otworem powietrze miało 18 obszarów walcowych i 74
prostopadłościenne. Górny pasek miał 65 walcowych obszarów zagęszczenia,
a dolny 23 prostopadłościenne. Te liczby dotyczą pól sterujących Gmsh.

[PR #732](https://github.com/MateuszZelent/fullmag/pull/732) zawiera śledzenie otworów,
walcowe pola rozmiaru, sumowanie strumieni na wszystkich ścianach brzegowych
oraz poprawki odzyskiwania. Scalenie do `master` ma identyfikator
`34630ade1b5a2358c97a343c3d1683aa17924853`. Dla badanej wersji GitHub Actions
zakończył 33 zadania powodzeniem i pominął 13. [Przebieg CI](https://github.com/MateuszZelent/fullmag/actions/runs/48547046764)

Po anulowaniu wcześniejszej próby przed obliczeniami solver pokazał
`awaiting_command`. Procedura odzyskiwania wymaga zgodnego identyfikatora i czasu
uruchomienia, potwierdzonego anulowania oraz zerowej liczby kroków i zerowego
czasu solvera. Sprawdza rezerwacje przed zmianą stanu. Procedura zachowała
historię, a poprzedni backend zakończył pracę z kodem 0. Wszystkie nowe próby
dostały własne identyfikatory. Otwarcie rejestru zasobów i kontrola uprawnienia
do startu korzystają ze wspólnego limitu 35 s. Kontrola obejmuje też obserwację,
która zakończyła się sukcesem po upływie limitu.

- Sprawdzenie geometrii, automatycznej siatki i pól rozmiaru objęło 77 testów i 10 podtestów. Sprawdzono również notę naukową i mapę źródeł.
- Testy zgodności odzyskiwania obejmowały 51 testów i 87 podtestów.
- Wszystkie 9 testów przygotowania FEM w Rust przeszło, w tym symulacja zajętości rejestru przez 6 s i odrzucenie sukcesu po wspólnym limicie czasu. Skrót `just docker-dev-control-checks` odrzucił nazwę tej grupy testów. Uruchomiono je projektowym kontrolerem `scripts/docker_volume_checks.py --scope fem-response-preparer-contracts` w tej samej grupie Docker DEV. Identyfikator kontroli to `6721b0102ad140e5bb4fef2a80fdab90`.
- W Chromium sprawdzono widoczny obszar WebGL, tryby Wireframe, Points i Off, podgląd poprzedniej siatki i potwierdzenie zmiany Universe. Osobny pomiar wydajności gestów w widoku 3D pozostał nierozstrzygnięty. Używał starego selektora licznika klatek.

## Jak odczytać archiwum sieciowe

Katalog względem `FULLMAG_RESULTS_ARCHIVE_ROOT` to `2026-12-10/PR725-FEM-airbox`.
Indeks `indeks-symulacji.json` zawiera 19 wykonanych prób, ich identyfikatory,
ścieżki w archiwach i SHA-256. Plik `indeks-pakietow.json` podaje rozmiar,
liczbę plików i sumę całego pakietu. Pliki `.sha256` umożliwiają weryfikację
przed rozpakowaniem.

| Pakiety | Zawartość |
|---|---|
| 01–04 | Trzynaście wcześniejszych przebiegów, testy interfejsu, eksperyment geometryczny z gyroidem, próby z defektem i diagnostyka |
| 05–08 | Siatki wersji v6 i v7 oraz przebieg odzyskiwania po anulowaniu |
| 09–10 | Pełne paski, kolejno CPU i GPU |
| 11–12 | Współosiowe powłoki, kolejno CPU i GPU |
| 13–14 | Paski z otworem, kolejno CPU i GPU |
| 15 | Siatki v8, niezależne przekroje, pomiary i ilustracje |
| 16 | Testy regresji i zapis odtworzenia grupy |
| 17 | Zestawienie kwalifikacji, skrypty, 19 oryginalnych manifestów, sześć grup Zarr z pomiarami, FMMT w pakietach 09–14, porównania pola i kontrola prezentacji |
| 18 | Wyniki testów przygotowania FEM, kontrole CI i stanu sesji |
| 19 | Gyroid w wersji v8, 15 prób w pięciu trybach, kontrola krzywizny, dane i weryfikacja 36 slajdów |
| 20 | Pełne pola węzłowe, stany początkowe i końcowe, mapy węzłów i metadane 19 przebiegów |

W pakietach 09–14 katalog `native` zawiera skrypt i sąsiedni Zarr
dla danego przebiegu, a `evidence` zawiera m.in. topologię FMMT, raport
przygotowania, identyfikatory urządzenia i wektory pola w sondach.
W pakiecie 17 katalog `fullmag-airbox-auto-7045999d/runs` zawiera dodatkowo
grupy Zarr z pozycjami, łącznością Tet4, znacznikami i próbkami pola.

Wykonano pojedynczy krok `1e-17 s`, a okres zapisu pełnego pola wynosił
`1e-15 s`. Standardowy archiwizator zaliczył pierwsze 13 przebiegów do
`no_published_data`. Plik `indeks-symulacji-0.json` jest pustym wynikiem
tego wstępnego skanowania. Właściwe archiwum obejmuje komplet wytworzonych
danych, w tym odczytane oddzielnie sondy i siatki. Każdy pakiet odczytano
z SMB i sprawdzono względem źródeł. Do analizy używaj danych z pakietów
09–17 i 20, a dla gyroidu z pakietu 19. Wstępne nieudane próby i diagnostyka pozostały w archiwum.


Pakiet 20 zawiera 152 tablice w formacie `.f64le`, po osiem na przebieg.
Indeks wiąże identyfikator przebiegu solvera z manifestem Zarr i skryptem.
Zapisano magnetyzację, pola rozmagnesowujące, efektywne i wymienne, moment
siły oraz trzy gęstości energii. Zweryfikowano długość i SHA-256 każdej
tablicy z manifestem solvera. Dziesięć pomocniczych masek podglądu odtworzono
z kanonicznej maski aktywnych węzłów. Ich długości i skróty SHA-256 zgadzają
się z zapisanymi przez solver.

Aby powtórzyć porównanie, umieść obok siebie pakiet
`20-pola-wezlowe-19-przebiegow.tar.gz`, pliki `indeks-pol.json`,
`porownanie-pol.json` i [skrypt sprawdzający](assets/fem-airbox-auto/sprawdz-pola.py).
Uruchom `python3 sprawdz-pola.py` z zainstalowanym NumPy.

Zestaw `Fullmag-STL-gyroid-prototyp.zip` zawiera surowe siatki, dane i logi prototypu z aktualizacji prezentacji do 41 slajdów. Pakiet ma 124 844 148 bajtów i SHA-256 `7303b82f34d0e49a828238fda25295d2f7644380694c9820621c3c2986aa5deb`.
