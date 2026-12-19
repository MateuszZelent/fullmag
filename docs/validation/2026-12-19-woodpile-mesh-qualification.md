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

## Powłoka Ni

Źródłem wymiarów jest [praca Guo, Lenz, Gołębiewskiego i współautorów](https://pmc.ncbi.nlm.nih.gov/articles/PMC12862454/).
W R0 pobranie `8_sublayers.stl` z [Zenodo](https://zenodo.org/records/18552513)
kończyło się HTTP 403, również w powtórzeniu 18 grudnia przez API plików.
Nie uzyskano bajtów modelu do sprawdzenia sumy ani skali. Brakuje porównania
z oryginalnym STL i odtworzenia modelu MPH. R1–R3 dotyczą rekonstrukcji
parametrycznej. Przesunięcie podwarstw i liczba prętów są założeniami rekonstrukcji.

W R1 pierwotna interpolacja przyniosła nakładające się trójkąty. Próba
przejścia przez STL przekroczyła 600 s. Kontrola OCC wykazała zawracanie
promienia południka przy biegunie. Po poprawce interpolacji i wyłączeniu
takiego przejścia dla parametrycznego woodpile geometryczne R1 przeszło
z tymi samymi rozmiarami i progami. Zmierzono jedną składową Ni i dwie
niemagnetyczne, w tym wspólną wnękę. Cztery przekątne nie wykazały przegrody.
Maksymalny błąd współrzędnej naroża na konturze wewnętrznym wyniósł
0,019 nm, na zewnętrznym poniżej 0,001 nm. Grubości w 18 przekrojach
normalnych wyniosły 29,56–30,40 nm przy dopuszczalnych 27–33 nm.

## Identyfikatory prób

| Kontrola | Identyfikator operacji |
|---|---|
| A, B | `7739f5a175f04b61944d00daba883dbf` |
| D9, D8, przed grupowaniem | `a380dd997c834198abf0844d6d22de30` |
| D9, D8, wspólne pole odległości, dane w tabelach | `1b8d5caacd184ff3995061aa90606411` |
| F, szczelina i styczność | `11fd5fb3925648e88ed88cfecbc93758` |
| C1, C0.5 i E, pierwsza seria | `af4c2e3d218147d69b0f695c18fee8c3` |
| R1, przekroczenie czasu | `64f5cd8209b6446cbde95940503edab3` |
| R1, identyfikacja nakładających się ścian | `fc757f1b4adc4a65babc38a5f752fbae` |
| R1, po korekcie | `5fc8db4f448740d68365fed67b51db55` |
