# Odtwarzalna siatka krzywoliniowa Fullmaga dla Ni-28

## Cel i sposób pracy

Jeden publiczny skrypt definiuje bryłę, powietrze, reguły siatki, relaksację i wymuszenie. Użytkownik zmienia poziom N0–N3 i uruchamia zwykłe Build Mesh lub Solve. Budowa nie wymaga pliku wejściowego siatki, prywatnego importu ani narzędzi badacza. Gmsh pozostaje biblioteką wewnętrzną Fullmaga. To samo wejście i wersje narzędzi mają dawać tę samą numerację i geometrię. Zmiana geometrii lub reguły unieważnia stary wynik.

Użytkownik wybrał reguły na obiekcie oraz `study.build_mesh()`. Oddzielne polecenia obróbki kolejnych siatek dałyby wgląd w stany pośrednie, lecz wymagałyby synchronizowania ich z modelem i przyciskiem Build. Odczyt gotowej siatki COMSOL pozostaje kontrolą porównawczą. Nie jest wymagany do zbudowania żadnego z poziomów.

## Publiczny kontrakt

* Pozostają `study.universe.mesh(...)` dla powietrza, `body.mesh(...)` dla rozmiarów i `study.fem_geometry_order("quadratic")` dla geometrii. Profil bazowy jest jawny. Użytkownik podaje rozmiar korpusu, rozmiar w strefach końców, odległość przejścia i tolerancję przesunięcia węzłów interfejsu. Domyślna ochrona CAD poza nową opcją pozostaje bez zmian.
* Na `body.mesh` dodajemy operację miejscowego podziału w przestrzennych przedziałach współrzędnych SI, z budżetem podziałów wspólnych krawędzi. Kolejność operacji ma znaczenie. Selekcja odnosi się do geometrii obiektu i współrzędnych świata. Pusta selekcja, przekroczenie limitu, niedodatni jakobian i nieobsługiwane kombinacje kończą budowę czytelnym błędem.
* Parametry i wykonane kroki przechodzą przez istniejący mechanizm operacji, dokument projektu, eksport edytowalnego skryptu, metadane ProblemIR oraz raport wspólnej siatki. Identyfikator obiektu, nazwa geometrii i etykieta są odrębne. Nie zmieniamy równań dynamiki, zasad wyboru urządzenia ani istniejących projektów. Zakres odbioru to wygenerowana wspólna siatka Tet4 z mapą P2 dla jednego obiektu w prostopadłościennym powietrzu, FEM CPU. Nie wprowadzamy nowego panelu.

## Budowa i próba

Wewnętrzny generator używa geometrii OCC Fullmaga, wspólnych powierzchni oraz kompletnej kontroli 20 współczynników wyznacznika. Podział krawędzi obejmuje wszystkie stykające się tetraedry w obu materiałach. Węzły pochodzą z dokładnego ograniczenia mapy P2 rodzica. Po podziale przeliczamy topologię, role, markery, jakość i sygnatury. Raport ma pokazywać liczbę elementów, minimalną jakość, wybrane i wykonane podziały oraz koszt korekty.

Skrypt tworzy 28 prętów w ośmiu warstwach jako różnicę sum brył. N0 generuje bazę. N1 i N2 dzielą odpowiednio 6500 i 14 500 krawędzi bazy na wszystkich 56 końcach. N3 dodaje do N2 1000 podziałów przy końcu nr 18 w warstwie L3 od strony ujemnej osi Y. Numer 18 w filmie nie jest numerem elementu. Zbadamy zgodność z wcześniejszą serią, rozróżniając odtworzenie współrzędnych i topologii od zbliżonej gęstości. Parametry źródłowe COMSOL podajemy osobno, w tym aktywne nadpisania minimum i maksimum, wzrost i krzywiznę. Nie utożsamiamy kalibracji Gmsh z COMSOL.

Sprawdzamy test elementu zakrzywionego i interfejsu, poprawne odrzucenia, zapis i odczyt reguł, rzeczywiste Build N0–N3 i powtórzenie z czystego skryptu. Warunki dla Ni-28 obejmują jedną spójną powłokę, dwie objętości powietrza, 56 końców, dolne ograniczenie znormalizowanego jakobianu powyżej 0,10, objętość w granicach 1% od 4,800589 µm³ oraz niezmienność pozostałych 55 końców po ostatniej operacji. Po kwalifikacji siatki uruchamiamy pełny punkt r3 na CPU z progami poprzedniej serii i kontrolą RAM. Bez równoległych symulacji i strojenia parametrów na podstawie fazy.

## Granice odtwarzania

Operacje podziału dotyczą krawędzi czworościanów już wygenerowanej siatki. Wcześniejszy wybór krawędzi CAD w Mesh → Edge pozostaje odrębnym etapem. Bieżące zadanie dotyczy skryptu, Build i przenoszenia reguł. Zachowujemy obsługę istniejących projektów.

Wzorzec geometrii to `examples/fem_woodpile_ni_28.py`. Wymiary odcinka prostego i półosi rdzenia to 4000, 125 i 350 nm. Po dodaniu 30 nm do obu półosi odejmujemy sumę rdzeni od sumy płaszczy. Powietrze ma rozmiary 40 × 40 × 40√2 µm. W próbie r3 pole statyczne 0,7734693876390623 T leży pod 45°, a wymuszenie 1 mT wzdłuż z ma częstotliwość 14,263 GHz. P2 Lagrange z pełną masą, start równoległy do pola, próg relaksacji 0,001 A/m, wejście do RF z progiem 0,003 A/m, reszta RF do 10⁻⁹. Osiem wątków CPU i 32 GiB pamięci roboczej. Średni błąd fazy mierzymy w 28 dyskach o promieniu 5 px względem K1 i S6.

Odniesienie stanowią zapisane wejścia i pomiary N0–N2 z niezależnej serii 4297 oraz projekt siatki N3 przed Solve. Cel to odtworzenie podziału i kształtu przy tych samych bibliotekach. Różnice topologii, pozycji punktów oraz sygnatur raportujemy oddzielnie. Przy różnicach nie przenosimy wyników, tylko ponawiamy odpowiednie obliczenia. Minimalna jakość jest dolnym ograniczeniem det J mapy P2 podzielonym przez det J mapy liniowej tego samego czworościanu. Bierzemy minimum 20 współczynników Bernsteina wielomianu trzeciego stopnia.
