# Weryfikacja lokalnych reguł FEM i geometrii woodpile

Próby wykonano w grupie Compose `fullmag-worktree-fullmag-4121bd06141fec66`.
[Rejestr zmian](../superpowers/plans/2026-12-18-mesh-ui-woodpile.md) zawiera
identyfikatory źródeł. [Procedura](../../tests/fem_woodpile_validation/README.md)
podaje recepty, a [nota naukowa](../physics/woodpile-geometry.md) równania,
tolerancje i ograniczenia. Instrukcje użytkownika obejmują
[Control Room](../../public_docs/site/frontend/meshing/woodpile.md)
i [Python](../../public_docs/site/python-api/meshing/fem/local-rules.md).

## Czy maleją elementy w wybranym węźle?

W Gmsh 4.15.2 dołożenie sfery o promieniu 20 nm z celem 2 nm i przejściem
10 nm zmniejszyło medianę w środku o 60,3%. Na ośmiu pozostałych
skrzyżowaniach zmiana mieściła się w przedziale od −2,8% do +5,1%.
Obie wartości spełniają progi 20% i 15%. Tło w magnesie wynosiło 5 nm,
w powietrzu 30 nm. Wciśnięcie wynosiło 2 nm przy wysokości 20 nm.

Każda liczba w poniższej tabeli jest medianą najdłuższej krawędzi Tet4
w nm wśród elementów magnetycznych ze środkiem ciężkości w promieniu
12 nm od skrzyżowania. Kolejność to numery prętów w warstwach 0 i 1.

| Wybór | 0/0 | 0/1 | 0/2 | 1/0 | 1/1 | 1/2 | 2/0 | 2/1 | 2/2 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| A, tło | 8,792 | 8,570 | 8,521 | 8,196 | 8,351 | 8,284 | 8,276 | 8,296 | 8,315 |
| B, środek | 8,787 | 8,357 | 8,436 | 8,617 | **3,316** | 8,474 | 8,277 | 8,345 | 8,085 |
| D9, wszystkie | 3,314 | 3,289 | 3,294 | 3,305 | 3,299 | 3,325 | 3,316 | 3,320 | 3,284 |
| D8, wyjątek 0/0 | **8,454** | 3,289 | 3,297 | 3,296 | 3,310 | 3,309 | 3,321 | 3,290 | 3,322 |

W D8 i D9 raport wykazał odpowiednio osiem zastosowań i jedno wykluczenie
oraz dziewięć zastosowań. Każdy punkt aktywny miał pomiar. W D8 najsłabszy
element magnesu miał znacznie niższy wskaźnik jakości niż w D9. Trafność
wyboru i jakość elementów trzeba oceniać osobno.

## Rozdzielczość i koszt

Wiersze obejmują wyłącznie zakończone pomiary siatki. N oznacza wszystkie
węzły, czyli skalarne stopnie swobody P1 przed ograniczeniami. Kolejne dwie
kolumny podają liczby Tet4 w magnesie i powietrzu oraz węzły należące do
magnesu. Statystyki krawędzi dotyczą środkowego skrzyżowania, w R1 w oknie
200 nm. Jakość to minimum miary mean ratio, osobno w obu domenach.
Czas obejmuje najpierw samą budowę, następnie pełny proces z analizą.
RSS to szczyt pamięci procesu, bez pamięci GPU. Wartości w tabeli zachowują
kropkę dziesiętną z raportów JSON.

| Próba | N | Tet4 M / pow. | N w M | Mediana / p95 [nm] | Jakość M / pow. | Czas [s] | RSS [MiB] | Objętość M [nm³] |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| A | 20478 | 64731 / 55907 | 15876 | 8.351 / 9.199 | 0.02224 / 0.02780 | 11.07 / 15.09 | 241.1 | 1554598 |
| B | 24991 | 89634 / 59716 | 20113 | 3.316 / 3.719 | 0.01728 / 0.01469 | 13.32 / 17.49 | 292.6 | 1554691 |
| C1 | 50200 | 243367 / 66243 | 44963 | 1.655 / 1.875 | 0.01116 / 0.02228 | 24.23 / 31.35 | 436.0 | 1554813 |
| D9 | 59994 | 289550 / 81171 | 54126 | 3.299 / 3.733 | 0.01975 / 0.02100 | 29.13 / 36.70 | 497.2 | 1555534 |
| D8 | 55567 | 263117 / 79399 | 49723 | 3.310 / 3.745 | 0.00231 / 0.02556 | 27.06 / 34.49 | 462.0 | 1555558 |
| E | 185339 | 926577 / 209749 | 177984 | 3.273 / 3.733 | 0.01422 / 0.00720 | 113.10 / 139.89 | 1193.6 | 1570599 |
| F-gap-mesh | 21351 | 66046 / 59512 | 16633 | 8.084 / 9.373 | 0.03257 / 0.03903 | 10.16 / 14.17 | 245.0 | 1564341 |
| R1 | 85495 | 153280 / 359704 | 45103 | 16.032 / 18.804 | 0.03009 / 0.01258 | 42.43 / 48.46 | 658.9 | 376256470 |

W B liczba węzłów wyniosła 13,5% liczby w E. Obie mediany w środku
różniły się o około 1,3%, lecz objętości magnetyczne różniły się o 1,0%.
Próby mierzą różne dyskretyzacje tej samej geometrii. Z porównania
samych median nie wynika równoważność fizyczna. W tych siatkach nie
stwierdzono żadnego odwróconego ani zdegenerowanego Tet4.

W pierwszej serii C przy 0,5 nm proces przekroczył 4096 MiB po 226 s.
To pomiar przerwanego procesu, bez wyniku dla siatki. W F przy przejściu
do szczeliny lub styczności próba ponownego użycia poprzedniej reguły
zakończyła się oczekiwanym błędem przypisania. W nowej siatce szczeliny
2 nm sześć prętów tworzyło sześć składowych, żadna z czterech przekątnych
w każdym z dziewięciu węzłów nie przecinała materiału w płaszczyźnie środkowej.

## Mniejsza strefa i duże macierze

Po zgrupowaniu pól ponowienie C0.5 przy promieniu 20 nm zatrzymało się na
limicie pamięci po 228,81 s. W osobnej serii Compact zmniejszono promień
do 10 nm na wszystkich trzech poziomach. Pozostały te same parametry
geometrii, przejście 10 nm oraz okno pomiaru rdzenia 12 nm. Nie należy
łączyć jej z pierwotnym B w jednym porównaniu zbieżności. W D256 i D289
tło wynosiło 8 nm, cel 3 nm, promień 12 nm. Dane poniżej obejmują
skrzyżowanie najbliższe początkowi układu, w D256 o współrzędnych
(−45, −45, 0) nm. Pełne pokrycie oceniono oddzielnie.

| Próba | N | Tet4 M / pow. | N w M | Mediana / p95 [nm] | Jakość M / pow. | Czas [s] | RSS [MiB] | Objętość M [nm³] |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Compact-B | 21297 | 69886 / 55770 | 16703 | 3.417 / 4.211 | 0.02224 / 0.02375 | 26.56 / 33.69 | 264.7 | 1554521 |
| Compact-C1 | 25140 | 94271 / 55907 | 20550 | 1.708 / 2.430 | 0.02224 / 0.05235 | 12.88 / 17.01 | 284.3 | 1554639 |
| Compact-C0.5 | 41463 | 212134 / 42396 | 38818 | 0.900 / 1.481 | 0.01094 / 0.00530 | 28.48 / 34.64 | 396.4 | 1554660 |
| D256 | 305985 | 1108428 / 740782 | 243737 | 5.045 / 5.844 | 0.01555 / 0.00655 | 318.72 / 349.49 | 2177.3 | 46069786 |
| D289 | 344896 | 1249171 / 835518 | 274814 | 4.978 / 5.758 | 0.00983 / 0.00602 | 368.88 / 403.03 | 2479.1 | 52017328 |

W D256 i D289 generator odrzucił wynik HXT z powodu degeneracji.
W obu raportach zapisano `conformal_occ_hxt_degenerate_retry_delaunay`.
Ostateczne siatki powstały algorytmem 1 przy żądanym 10. Miały po jednej
spójnej składowej każdego materiału i nie zawierały niewłaściwie
zorientowanych ani zdegenerowanych Tet4. Zmierzono odpowiednio 256/256
i 289/289 węzłów. Zakresy median to 4,898–5,136 nm i 4,919–5,138 nm.
Maksymalny błąd obrysu wyniósł 0,198 nm w obu próbach. Cel pola rozmiaru
nie ustanawia ścisłego ograniczenia najdłuższej krawędzi.

W oddzielnym teście Airbox 32 rozłączne sfery i zewnętrzna ściana
dały 33 grupy. Gmsh zbudował wspólną siatkę OCC, z 32 markerami brył
i markerem 0 dla powietrza. Zarejestrowano 12 zapytań odległości
obejmujących 528 par grup. Test podziału grup weryfikuje każdą parę
kombinatorycznie. Nie mierzono szerokości 528 szczelin.

## Zmiana wciśnięcia

W pierwszej serii F okno o promieniu 20 nm dla strefy lokalnej nie sięgało
do narożników na przekątnych przy wciśnięciu 4 nm. W dziewięciu oknach
zabrakło próbek powietrza. Powtórzenie przy stałym promieniu przeglądu
30 nm dla wszystkich F zachowało okno rdzenia 12 nm i mierzyło przejście
wyłącznie między promieniami 10 a 20 nm dla strefy lokalnej. Otrzymano
poniższe pełne pomiary, za każdym razem dla dziewięciu skrzyżowań.

| Próba | N | Tet4 M / pow. | N w M | Mediana / p95 [nm] | Jakość M / pow. | Czas [s] | RSS [MiB] | Objętość M [nm³] |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| F0.5-A | 21225 | 66255 / 58816 | 16570 | 8.002 / 9.035 | 0.02349 / 0.01815 | 11.13 / 15.30 | 242.9 | 1563542 |
| F0.5-B | 22076 | 71277 / 59161 | 17427 | 3.427 / 4.204 | 0.04149 / 0.02407 | 12.13 / 16.19 | 278.0 | 1563488 |
| F0.5-C1 | 26037 | 95379 / 60155 | 21367 | 1.712 / 2.415 | 0.01566 / 0.02702 | 13.45 / 17.58 | 293.9 | 1563484 |
| F1-A | 20969 | 65883 / 57701 | 16356 | 8.181 / 9.206 | 0.01219 / 0.02226 | 11.01 / 15.11 | 237.6 | 1561744 |
| F1-B | 21817 | 71057 / 57863 | 17198 | 3.438 / 4.241 | 0.02957 / 0.02687 | 11.74 / 15.66 | 269.9 | 1561708 |
| F1-C1 | 25677 | 95242 / 58279 | 21029 | 1.709 / 2.438 | 0.02429 / 0.01676 | 13.10 / 17.17 | 293.1 | 1561644 |
| F4-A | 19737 | 63044 / 52769 | 15174 | 8.409 / 9.288 | 0.00874 / 0.04649 | 10.39 / 14.38 | 237.9 | 1528174 |
| F4-B | 20507 | 68057 / 52535 | 15996 | 3.449 / 4.158 | 0.04394 / 0.01157 | 11.11 / 15.04 | 262.7 | 1528045 |
| F4-C1 | 24386 | 92478 / 52678 | 19855 | 1.709 / 2.415 | 0.01183 / 0.04094 | 12.28 / 16.43 | 282.2 | 1528141 |
| F4-C0.5 | 40778 | 210835 / 39633 | 38130 | 0.900 / 1.474 | 0.01217 / 0.00632 | 27.79 / 33.92 | 379.9 | 1528080 |

| Wciśnięcie [nm] | Pole analityczne w połowie odległości osi [nm²] | Mediana B/A w środku | Zakres B/A w 8 oknach kontrolnych |
|---:|---:|---:|---:|
| 0,5 | 177,75 | 0,428 | 0,991–1,046 |
| 1 | 351 | 0,420 | 0,965–1,038 |
| 4 | 1296 | 0,410 | 0,988–1,030 |

Lokalność B względem A przeszła przy każdej głębokości. Pole w tabeli
to wartość nominalna. Z siatki zmierzono położenie przecięć czterech
półprostych z obrysem. W środkowym węźle przy 0,5 nm błąd spadł
z 0,236 nm do poniżej 0,001 nm dla B, a dla C1 wyniósł 0,0095 nm.
Samo zagęszczanie nie gwarantuje monotonicznego spadku błędu obrysu.

Przy wciśnięciach 0,5 i 1 nm dwukrotnie przerwano poziom C0.5 na limicie
pamięci podczas generowania w Gmsh. W powtórzeniu z żądaniem HXT zanotowano
odpowiednio 147,72 s i 4149 MiB oraz 145,97 s i 4097 MiB. Nie potwierdzono
końcowego algorytmu ani siatki. Przy 4 nm najdrobniejszy poziom powstał
po przejściu z Delaunaya na HXT. Pozostałe zakończone F wykonano
Delaunayem. Te próby dotyczą geometrii i lokalności. Nie wyznaczono
z nich zbieżności rozwiązania fizycznego.

## Powłoka Ni

Źródłem wymiarów jest [praca Guo, Lenz, Gołębiewskiego i współautorów](https://pmc.ncbi.nlm.nih.gov/articles/PMC12862454/).
19 grudnia pobrano z [Zenodo, wersja 1](https://zenodo.org/records/18552513)
STL, MPH i oba pliki FMR dla 14 GHz. Cztery sumy MD5 są zgodne z rekordem.
[Skrypt kontroli źródeł](../../tests/fem_woodpile_validation/source_sections.py)
przypina też SHA-256. Wyniki dotyczą konkretnych plików. Siatkę trójkątów
i czworościanów odczytano z zapisu COMSOL 6.1.0.357 w archiwum MPH bez
uruchamiania programu. Skrypt nie interpretuje dowolnego modelu COMSOL.

**R0 wykrył rozbieżność geometrii.** Jednostką `geom1` w MPH jest nm.
Przyjmując nm również dla bezjednostkowego STL, otrzymano zgodny rozstaw
poprzeczny, wysokość i średnice w prostym odcinku. Zachowano oryginalną
skalę. Rozpiętość w płaszczyźnie jest o 4,64% mniejsza niż w MPH i R2,
czyli poza ustaloną tolerancją 2%. Automatyczne skalowanie wszystkich osi
pogorszyłoby zgodność grubości i wysokości.

| Wielkość | STL | Siatka archiwalna MPH | R2 w Fullmagu |
|---|---:|---:|---:|
| Rozpiętość X i Y [nm] | 4110 | 4310 | 4310 |
| Wysokość [nm] | 3231,32 | 3231,32 | 3174,87 |
| Pręty od dołu | 4, 4, 3, 3, 4, 4, 3, 3 | 4, 4, 3, 3, 4, 4, 3, 3 | 8 × 3 |
| Kierunek najniższej podwarstwy | Y | Y | X |
| Odstępy osi w pionie [nm] | 350 i 357,11 | 350 i 357,11 | 353,55 |
| Pełny przekrój zewnętrzny [nm] | ok. 310 × 760 | 310 × 760 | 250 × 700 |
| Pełny przekrój wnęki [nm] | ok. 250 × 700 | 250 × 700 | 190 × 640 |

W STL sprawdzono 447 012 trójkątów bez sklejania wierzchołków tolerancją.
Dwie spójne powierzchnie o głębokościach 0 i 1 ograniczają jedną powłokę
o objętości 4,537 µm³. W MPH odczytano 62 002 węzły i 361 713 Tet4.
Domena 2 ma 149 077 Tet4 o objętości 4,780 µm³. Jej 98 498 ścian granicznych
porównano ze ścianami pozostałych domen i z listą trójkątów archiwum.
Domena 1 sięga do brzegu powietrza, domena 3 wypełnia wnękę. Wartości
odnoszą się do płaskich ścian elementów. Jedna warstwa Ni tworzy zewnętrzną
i wewnętrzną granicę, bez dodatkowego materiału w środku prętów.

Poniższe sondy przecinają powierzchnie pod tymi samymi współrzędnymi
względem dolnego pręta równoległego do Y. Przyjęto X osi równe −1500 nm,
a Z osi ustalono oddzielnie z końcówek każdej siatki. Odsunięcia od osi
omijają wierzchołki. Liczby oznaczają współrzędne przecięć w nm.
Nie są to wszędzie pomiary po normalnej.

| Sonda | STL | MPH |
|---|---|---|
| Prosty odcinek, względne X przy Y = 1751,73 oraz ΔZ = 2,37 | −154,98 / −124,99 / 124,99 / 154,98 | −154,89 / −124,91 / 124,88 / 154,89 |
| Pierwsze skrzyżowanie, względne Z przy ΔX = 2,37 oraz Y = −1496,83 | −379,82 / −349,83 / 699,77 / 729,86 | −378,68 / −348,41 / 697,90 / 728,37 |
| Dodatni koniec, Y przy ΔX = 2,37 oraz ΔZ = 3,17 | 2024,83 / 2054,89 | 2123,89 / 2154,32 |

W węźle obie sondy wykazują wspólną wnękę między drugą i trzecią
współrzędną. Na końcu zewnętrzny kontur jest przesunięty o 99,43 nm.
Wynik wyjaśnia różnicę długości, bez przypisywania STL historii operacji CAD.

Dla kątów 0° i 45° wskazano największą z 50 próbek kwadratu modułu
zespolonego sygnału w każdej serii. Po przeliczeniu drugiej kolumny
z A/m na µ₀H maksima próbek danych autorów wynoszą odpowiednio
0,284 i 0,365 T dla FINAL oraz 0,284 i 0,324 T dla CAPS. Są to maksima
próbek całego zakresu, bez interpolacji i bez identyfikacji konkretnego
modu. W MPH lista częstotliwości zawiera 14,263 GHz. R3 bada inny układ
przy 14,26 GHz. R1–R3 pozostają rekonstrukcją parametryczną, a zgodność
widm z pracą nie została potwierdzona.

W R1 pierwotna interpolacja przyniosła nakładające się trójkąty. Próba
przejścia przez STL przekroczyła 600 s. Kontrola OCC wykazała zawracanie
promienia południka przy biegunie. Po poprawce interpolacji i wyłączeniu
takiego przejścia dla parametrycznego woodpile geometryczne R1 przeszło
z tymi samymi rozmiarami i progami. Zmierzono jedną składową Ni i dwie
niemagnetyczne, w tym wspólną wnękę. Cztery przekątne nie wykazały przegrody.
Maksymalny błąd współrzędnej naroża na konturze wewnętrznym wyniósł
0,019 nm, na zewnętrznym poniżej 0,001 nm. Grubości w 18 przekrojach
normalnych wyniosły 29,56–30,40 nm przy dopuszczalnych 27–33 nm.

### Osiem podwarstw

Każdy z pięciu wariantów miał tę samą geometrię. Zmierzono 63 skrzyżowania,
48 zakończeń i 216 odcinków normalnych. Gmsh odrzucił zdegenerowaną próbę HXT
i zastosował Delaunaya w każdym wariancie. Czas obejmuje ponowienie.
Statystyki krawędzi podano dla skrzyżowania najbliższego początkowi układu.
Dwa pierwsze wiersze mają komplet pomiarów oraz **niezaliczoną geometrię**.

| Próba | N | Tet4 Ni / pow. | N w Ni | Mediana / p95 [nm] | Jakość Ni / pow. | Czas [s] | RSS [MiB] | Objętość Ni [nm³] |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| R2-base | 116627 | 295606 / 400246 | 95553 | 63.118 / 73.839 | 0.04920 / 0.00302 | 241.39 / 250.73 | 1163.0 | 4135312065 |
| R2-joints | 238954 | 465730 / 1006617 | 149354 | 40.936 / 44.407 | 0.05038 / 0.00709 | 320.02 / 336.86 | 1899.3 | 4131537757 |
| R2-caps | 451681 | 491776 / 2332566 | 158145 | 63.122 / 72.528 | 0.04358 / 0.00490 | 440.42 / 466.82 | 3169.9 | 4138471323 |
| R2-both | 571030 | 657533 / 2919953 | 211675 | 40.867 / 44.926 | 0.04539 / 0.00851 | 539.52 / 570.77 | 3963.3 | 4133396540 |
| R2-global | 404033 | 1142661 / 1193132 | 367308 | 41.154 / 44.643 | 0.04880 / 0.00152 | 535.26 / 567.06 | 3342.8 | 4143440770 |

| Wariant | Trafienia aktywnych reguł | Grubość min–max [nm] | Maks. błąd wewn. / zewn. [nm] | Wynik |
|---|---|---|---|---|
| Tło 60 nm | brak reguł | 28,662–30,571 | 3,019 / 2,929 | 30 przekroczeń przy łukach końców |
| Skrzyżowania 30 nm | 63/63 | 28,969–30,571 | 3,019 / 2,929 | 30 przekroczeń przy łukach końców |
| Zakończenia 30 nm | 48/48 | 29,597–30,401 | 1,070 / 0,932 | zaliczono |
| Obie strefy 30 nm | 111/111 | 29,192–30,401 | 1,070 / 1,296 | zaliczono |
| Globalnie 30 nm | brak reguł | 29,192–30,452 | 1,070 / 1,296 | zaliczono |

W każdym przypadku wystąpiła jedna spójna powłoka i dwie niemagnetyczne
składowe, wnęka i otoczenie. Nie wykryto przegrody ani niewłaściwego Tet4.
Przy tle i samych skrzyżowaniach wszystkie grubości były w granicach
27–33 nm, ale wewnętrzna powierzchnia przekroczyła tolerancję położenia 3 nm.
Dlatego potrzebne są osobne pomiary obu powierzchni.

Wariant z obiema regułami zmniejszył liczbę Tet4 w Ni o około 42% względem
globalnego. W otoczeniu miał około 2,45 razy więcej Tet4. Łącznie wymagał
o około 41% więcej węzłów i 19% więcej pamięci. Dla tej geometrii samo
zawężenie reguły do kontaktów i zakończeń nie dało oszczędności całości.
Warto porównywać osobno obie domeny i obejrzeć strefę przejścia w powietrzu.

## Identyfikatory prób

| Kontrola | Identyfikator operacji |
|---|---|
| A, B | `7739f5a175f04b61944d00daba883dbf` |
| D9, D8, przed grupowaniem | `a380dd997c834198abf0844d6d22de30` |
| D9, D8, wspólne pole odległości, dane w tabelach | `1b8d5caacd184ff3995061aa90606411` |
| F, pierwsza seria dodatniego wciśnięcia | `a54b12fc05cc4d3ba651a5f299a39ff2` |
| F, ze stałym oknem przeglądu | `f2adfe49ec5c4de2b5995842a96a2d1c` |
| F, szczelina i styczność | `11fd5fb3925648e88ed88cfecbc93758` |
| C1, C0.5 i E, pierwsza seria | `af4c2e3d218147d69b0f695c18fee8c3` |
| R1, przekroczenie czasu | `64f5cd8209b6446cbde95940503edab3` |
| R1, identyfikacja nakładających się ścian | `fc757f1b4adc4a65babc38a5f752fbae` |
| R2, obie reguły przed grupowaniem, przekroczenie czasu | `d8234cc7525e47d4be7b4fa9417e71a6` |
| R2, komplet pięciu wariantów po grupowaniu | `def732c423dc4265ac2dfae66d0f1fdd` |
| R1, po korekcie | `5fc8db4f448740d68365fed67b51db55` |
| C0.5, ponowienie pierwotnej próby | `246e90d175f24e37a5abd489507550ae` |
| Compact, trzy poziomy rozdzielczości | `578ab5877f134d8c9b859a80c7a2d33a` |
| Macierze 16 × 16 oraz 17 × 17 | `52ad2bbb6530437ba9e88b5c19d8e300` |
| 214 testów po poprawieniu okna F i renderowania projektu | `51518adfb5204bb290d66a6a912152fd` |
| 33 grupy ścian i 212 testów siatki łącznie | `8bb2c10d52e54f208f7cd907ec97b953` |
| 47 testów Rust z zapisem i otwarciem projektu | `8fcfdd1b85c94d9f9eda89017a8a12f7` |
| 668 testów Control Room, typy, ESLint i React Doctor | `85165ab9fe584450b526ca3b9c855eb9` |
