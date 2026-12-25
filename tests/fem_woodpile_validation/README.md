# Próby siatkowania woodpile

[Geometria, równania i tolerancje](../../docs/physics/woodpile-geometry.md)
oraz [plan odbioru](../../docs/superpowers/plans/2026-12-18-mesh-ui-woodpile.md)
opisują założenia prób. Ten katalog zawiera analizę danych, generator skryptów
i oddzielne próby siatki i solvera. [Porównanie P1 i P2](../../docs/validation/2026-12-21-woodpile-native-comparison.md)
obejmuje natywne wyniki relaksacji na wspólnej siatce. Status `measured` dotyczy wyłącznie
wielkości z danej próby. Przejście testów jednostkowych nie potwierdza
wykonania solvera ani zgodności z publikacją.

## Wykonanie w wybranej grupie DEV

Z katalogu zarejestrowanego worktree z gotowym backendem i frontendem wykonaj
kolejno odpowiednie kontrole. Uruchomienie wymaga tych samych źródeł przez całą
próbę. Nie uruchamiaj drugiej weryfikacji na tej samej grupie w trakcie pomiaru.

```bash
just docker-dev-control-checks "$PWD" woodpile-meshing-contracts
just docker-dev-control-checks "$PWD" woodpile-rust-contracts
just docker-dev-control-checks "$PWD" frontend-woodpile
just docker-dev-control-checks "$PWD" woodpile-qualify-AB
just docker-dev-control-checks "$PWD" woodpile-qualify-R1
just docker-dev-control-checks "$PWD" woodpile-qualify-R2-both
```

Pełny zestaw można wykonać w dziewięciu grupach. Każda próba zachowuje osobny
proces, budżet i wynik. Po błędzie sprawdź raport całej grupy, a po poprawce
ponów odpowiednie identyfikatory.

```bash
for group in AB resolution compact selection scale contact penetration R1 stack; do
  just docker-dev-control-checks "$PWD" "woodpile-qualify-$group" || break
done
```

Dla pojedynczych prób zastąp końcówkę po `woodpile-qualify-` jednym z poniższych
identyfikatorów. `AB` obejmuje dwie osobne generacje i ich porównanie. Każda
próba pracuje w procesie potomnym z limitem 600 s i 4096 MiB RSS lub niższym
limitem środowiska. Kontrola odczytuje szczyt RSS z Linuksa co 0,1 s. Krótkie
przekroczenie może dotrzeć do wyniku dopiero po zakończeniu próby. To pomiar
procesu, bez pamięci GPU i równoległych usług grupy. W razie przekroczenia
raportuje `budget_exceeded`. Zabicie procesu bez raportu jest błędem.
Raport `mesh-report.json`, logi i receipt należą do prywatnego katalogu
operacji weryfikacji. Przed zamknięciem grupy zapisz obserwacje potrzebne
do interpretacji w raporcie zadania.

Jeżeli kontroler zwróci kod 75 i zapisze `blocked_command_index` w pliku
`receipt.json`, wskazane polecenie nie wystartowało z powodu blokady
budowania lub konserwacji pakietów. Poczekaj na zakończenie tej operacji
i ponów tę samą kontrolę. Brak raportu po uruchomieniu polecenia nadal
oznacza błąd weryfikacji.

| Identyfikator | Co sprawdzamy |
| --- | --- |
| `A`, `B`, `C1`, `C0.5` | Kupon 3 × 3, tło 5 nm. B ma jedno trafienie 2 nm, C odpowiednio 1 i 0,5 nm. Promień strefy 20 nm, przejście 10 nm. |
| `D9`, `D8` | Wszystkie dziewięć skrzyżowań albo osiem z wyłączeniem `L0:R0/L1:R0`. |
| `Compact-B`, `Compact-C1`, `Compact-C0.5` | Osobna seria z promieniem 10 nm po przekroczeniu budżetu przy 20 nm. Cele 2, 1 i 0,5 nm, tło 5 nm i przejście 10 nm. |
| `D256`, `D289` | HXT, tło 8 nm, cel 3 nm, promień 12 nm, przejście 10 nm. Siatki 16 × 16 i 17 × 17. Długości 1,6 i 1,7 µm. 34 pręty w D289 tworzą jeden obiekt. Osobną próbą dla wielu grup Airbox jest `test_airbox_feature_refinement.py`. |
| `E` | Jednolite tło 2 nm w materiale. |
| `F0.5-A` do `F4-C0.5` | Kombinacje prefiksów `F0.5-`, `F1-`, `F4-` z A, B, C1 i C0.5. Promień i przejście serii Compact. Okno powietrza i obrzeża 30 nm. Dla F0.5 i F1 z celem 0,5 nm pierwszą próbą jest HXT. Zmienia się wciśnięcie w nm. |
| `F-gap`, `F-tangent` | Poprzedni wybór skrzyżowania ma zostać odrzucony przed generacją. `F-gap-mesh` osobno buduje szczelinę 2 nm bez starego wyboru. |
| `R1` | Dwa prostopadłe pręty z powłoką Ni 30 nm. Tło 30 nm i cel 10 nm w węźle. |
| `R2-base`, `R2-joints`, `R2-caps`, `R2-both`, `R2-global` | Osiem podwarstw. W R2 żądamy HXT. W R3 zaczynamy od algorytmu 1, który zakończył wszystkie próby R2 po odrzuceniu HXT. Tło 60 nm, lokalnie 30 nm dla 63 skrzyżowań lub 48 końców, następnie oba zestawy i wariant globalny 30 nm. |

## Ponowienie najgęstszych prób

Po wyczerpaniu budżetu pamięci uruchom osobny pomiar C0.5, F0.5-C0.5 i
F1-C0.5 na gotowym backendzie z wystarczającym limitem grupy.

~~~bash
just docker-dev-control-checks "$PWD" woodpile-qualify-dense
~~~

Każda próba zleca maksymalnie 8192 MiB i zachowuje limit 600 s. Kontroler
przed każdym uruchomieniem szacuje dostępny budżet z widocznych limitów
grupy, z marginesem 512 MiB. Rozszerzony profil wymaga skończonego limitu.
Kontroler zapisuje limit próbkowanego RSS procesu w polu
`memory_limit_mib`. Przy mniej niż 256 MiB nie uruchamia procesu.
Zachowaj wynik wcześniejszej próby z limitem 4096 MiB i porównaj raporty.

## Powtórzenie pomiarów lokalności

Na tej samej wersji źródeł i Gmsh uruchom poniższe kontrole kolejno.
Zachowaj identyfikatory obu prób AB, aby rozpoznać zmienność samego tła.

```bash
just docker-dev-control-checks "$PWD" woodpile-qualify-AB
just docker-dev-control-checks "$PWD" woodpile-qualify-AB
just docker-dev-control-checks "$PWD" woodpile-qualify-selection
just docker-dev-control-checks "$PWD" woodpile-qualify-penetration
```

Porównaj `topology_sha256` obu A. Jeśli skróty się różnią, przedstaw zmianę
A względem powtórzonego A w każdym oknie obok efektu B/A. W raporcie
`comparisons` każda para pochodzi z jednej próby. Pole `locality` zachowuje
wynik podstawowego B/A. Osobne wywołanie tylko dla B nie tworzy pary.
Przekroczenie budżetu C0.5 może zakończyć całą kontrolę kodem niezerowym.
Wtedy osobno odczytaj statusy A i B, ich porównanie oraz przyczynę
nieukończenia C0.5. Czas `elapsed_s` i maksimum RSS `peak_rss_bytes`
obejmują proces potomny wraz z analizą. Czas generatora to `build_seconds`.

## Odczyt wyniku

- Porównujemy medianę i percentyl 95 najdłuższej krawędzi każdego Tet4
  według położenia jego środka ciężkości. W podstawowym kuponie rdzeń
  sięga 12 nm, a przejście obejmuje odległości powyżej 20 do 30 nm.
  W Compact i F, w tym w tle F, rdzeń sięga 10 nm, a przejście obejmuje
  odległości powyżej 10 do 20 nm. Dodatkowa sonda `survey_12nm` służy
  wyłącznie porównaniu ze starszymi pomiarami. Łączenie różnych geometrii
  lub okien `probe_windows_m` oraz raportów bez tych danych jest niedozwolone.
  Nie można przeliczyć historycznych median na nowe okna.
- Osobno mierzymy obrzeże kwadratu przecięcia, powietrze i każdą zewnętrzną
  półelipsoidę zakończenia. Dla szczeliny nie istnieje obrzeże styku.
  W R rdzeń zachowuje promień 200 nm. Brak próbek w wymaganej strefie
  uniemożliwia zaliczenie próby.
- W B/A dla każdego wciśnięcia mediana w środkowym rdzeniu ma zmaleć
  o co najmniej 20%. W D9/D8 tę samą zmianę sprawdzamy w narożniku 0/0
  wykluczonym w D8. W każdej parze dopuszczalna zmiana w ośmiu pozostałych
  rdzeniach wynosi 15%. Raport pokazuje także ilorazy p95 i obu statystyk
  przejścia. Dla każdego trafienia wymagamy `coverage.complete` oraz
  `measurement.status` równego `measured` z niezerową liczbą próbek albo
  `excluded` dla jawnego wyłączenia.
- Sondy w czterech kierunkach przekątnych sprawdzają wklęsły kontur przy
  skrzyżowaniu. W każdej wymagamy jednego przedziału w materiale oraz
  odchylenia współrzędnej naroża najwyżej o docelowy lokalny rozmiar elementu.
  Dla Ni mierzymy początek i koniec przedziału względem osobnych obrysów
  wewnętrznego i zewnętrznego. Reguła warstw przypina `inner_state="overlap"`.
  W szczelinie oczekujemy zera przedziałów. W środku połączonego rdzenia
  nie może wystąpić nikiel. Pełne połączenie wymaga wspólnych trójkątnych
  ścian. Dla R oczekujemy jednej spójnej objętości Ni i dwóch składowych
  niemagnetycznych, wewnętrznej i zewnętrznej.
- Na każdym pręcie R mierzymy grubość po trzech normalnych odcinka prostego
  i trzech normalnych każdego zakończenia. Tolerancja wynosi ±3 nm osobno
  dla grubości i dla położenia każdej z obu granic powłoki. Liczba
  przeciętych tetów nie oznacza liczby warstw. Próbki nie pokrywają całej
  powierzchni. Liczba węzłów P1 nie uwzględnia eliminacji więzów solvera.
- Weryfikujemy znak objętości elementu oddzielnie od miary jakości
  `mean_ratio`, równej jeden dla regularnego czworościanu. Błąd, brak
  próbki lub przekroczenie limitu kończy kontrolę niezerowym kodem.

## Sprawdzenie w przeglądarce

Na osobnym porcie grupy przygotuj działającą sesję `woodpile_mesh_qa`
z [przykładu 3 × 3](../../examples/fem_woodpile_mesh_qa.py). Wybierz
ją jako bieżącą. Scenariusz zmienia jej reguły i uruchamia Build.
Powtórzenie wymaga świeżej kopii przykładu bez lokalnych reguł.
Dla działającego frontendu na porcie 3397 wykonaj w tym samym worktree

```bash
python3 -B scripts/docker_dev_browser_qa.py --repo-root "$PWD" --source-root "$PWD" --port 3397 --timeout 900 --woodpile
```

Aby dodatkowo sprawdzić pełną powłokę, przed testem otwórz w oddzielnej
sesji `woodpile_ni_cad_28` [model Ni](../../examples/fem_woodpile_ni_28.py)
z `refine_joint = True`. Nazwa jest zarezerwowana w tym scenariuszu dla
modelu referencyjnego. Zostaw go w drugiej karcie przed pierwszą budową.
Test porównuje liczby prętów w obu sumach i szuka 56 końców na oczekiwanych
wysokościach w buforze pozycji wysłanym do WebGL. Uwzględnia obroty i
przesunięcia podwarstw. Potem wybiera narzędzie Edge i odczytuje identyfikatory
czterech łuków z podglądu WebGL. Zmienia grubość strefy z 20 do 25 nm
i wraca do 20 nm bez Apply. Wymaga niezmienionej sceny i rewizji.
Wynik `nickel` i dodatkowe ujęcie są obecne tylko przy tym wariancie.
Test rozdziela podgląd pełnej powłoki od pomiarów po Build na próbce 3 × 3.

## C i kontrola wykonania natywnego

Po opublikowaniu pakietu z czystego commita worktree na działającej grupie
wykonaj po kolei poniższe kontrole. Wymagają zgodnego skrótu źródeł i plików
pakietu oraz tej samej usługi przed próbą i po niej.

```bash
just docker-dev-control-checks "$PWD" woodpile-convergence-cpu
just docker-dev-control-checks "$PWD" woodpile-convergence-gpu
just docker-dev-control-checks "$PWD" static-field-probes
```

Dwie pierwsze próby uruchamiają `convergence.py` dla B, C1 i C0.5 serii Compact oraz globalnego E.
Pole `global_control` porównuje B z E, w tym koszt B/E dla liczby węzłów,
czasu i szczytu RSS. Wartość `comparable: false` oznacza zmierzoną różnicę
powyżej progu, a `null` brak podstaw do porównania. Limit E nie unieważnia
odrębnego wyniku zbieżności lokalnej. Każdy
poziom ma ten sam budżet co próba siatkowania. Wymagamy trzech różnych
siatek i malejącej mediany najdłuższej krawędzi w oknie środkowym.
Pole początkowe to spirala w XY o długości fali 300 nm, jedyną energią
jest wymiana. Solver zwraca jedno pole `H_ex` w chwili zerowej.
Sprawdzamy identyfikator uruchomienia, zapisany plan FEM, obie listy CSR,
markery objętości i ścian, współrzędne z tolerancją dwóch jednostek
ostatniego miejsca po zapisie JSON, stan w węzłach oraz zrealizowane
trafienie. Skróty uporządkowanych węzłów, Tet4 i markerów komórek są
oddzielne dla wejścia i planu. Planista może przegrupować elementy według
regionu. Komórki i ściany dopasowujemy po `global_ordinals`. Każdy węzeł
musi mieć ten sam, jednoznaczny odpowiednik we wszystkich czworościanach
i trójkątach, z zachowaniem kolejności lokalnej. Pole `renumbered` raportuje
zmianę numeracji. Wymuszony GPU wymaga potwierdzenia
wykonania wymiany na urządzeniu bez fallbacku.

W `convergence.json` zapisujemy identyfikatory, koszty, średnie pole,
energię solvera, niezależną całkę P1, energię analityczną na zmierzonej
objętości, moment całkowity, moment podzielony przez wartość nasycenia
i średnią magnetyzację w oknie o promieniu
20 nm. Zmiany między poziomami sprawdzamy według progów z noty naukowej.
Roboczy Zarr tej sondy testowej jest usuwany po każdym poziomie.
Raport i receipt zachowuje prywatny wolumen grupy. To próba statyczna.
Nie weryfikuje relaksacji, kroków LLG, parytetu urządzeń na tej samej siatce
ani widma powłoki.

Trzecia kontrola obejmuje regresję statycznego pola dla sześcianu FDM
na CPU i GPU oraz próbę FEM na dwóch czworościanach na obu urządzeniach.
Wyniki tej kontroli są niezależne od kwantyfikacji wpływu siatki na kupon.

## R0 i R3

Skrypt `reference.py` obsługuje lokalne dane z [Zenodo](https://zenodo.org/records/18552513).
Tryb `R0 <katalog> --unit um` jest przykładem dla jednostki potwierdzonej jako
mikrometr. Wybierz `m`, `mm`, `um` lub `nm` na podstawie metadanych.
STL sam nie zawiera zobowiązania do jednostki. Kontrola oblicza MD5 i SHA-256
dla zestawu źródłowego. Bez zgodności z katalogowym MD5 oryginału nie interpretuje
STL jako źródła. Nie naprawia ani nie łączy bliskich wierzchołków. Położenia
zakończeń przy obu ekstremach X i Y sprawdzają naprzemienność ośmiu warstw
dla modelu wyrównanego do osi. Obrócony lub ucięty model wymaga osobnego
uzgodnienia układu. Nawet zgodny skrót MPH nie oznacza porównania przekrojów.

Dla czterech oryginałów z rekordu 18552513 przyjmij roboczo nm dla STL
i uruchom `reference.py R0 <katalog> --unit nm`. Oczekiwane wyjście 1
odpowiada wykryciu różnicy rozpiętości. W katalogu danych uruchom
`python3 -B <ścieżka-do-repo>/tests/fem_woodpile_validation/source_sections.py`
z NumPy i SciPy. Skrypt wymaga dokładnych SHA-256 źródeł, odczytuje
`geom1` i siatkę z archiwum MPH bez uruchamiania zapisanej w nim logiki.
Na standardowym wyjściu zwraca przekroje STL i siatki MPH oraz lokalne
maksima z obu tabel sygnału. Liczby odnoszą się wyłącznie do tych plików.
Wynik punktowy nie stanowi dowodu zbieżności rozwiązania.

Poniższe polecenia generują tekst edytowalnego skryptu dla wybranego urządzenia.
Nie wywołują Solve. Przygotowanie siatki i wykonanie obliczeń wymagają
zarządzanego środowiska Fullmaga i osobnego dowodu wykonania.

```bash
PYTHONPATH=packages/fullmag-py/src python3 -B tests/fem_woodpile_validation/reference.py R3 --field-t 0.2 --angle-deg 0 --device cpu
PYTHONPATH=packages/fullmag-py/src python3 -B tests/fem_woodpile_validation/reference.py R3 --field-t 0.79 --angle-deg 45 --device gpu --response
```

### R3 w grupie DEV

Dla działającego backendu z czystego commita najpierw sprawdź geometrię
`woodpile-qualify-R1`. Potem wykonaj osobne próby techniczne na dwóch
prętach. Pierwsza wykorzystuje 0,8 T i 45°. Druga wykonuje własną relaksację
przy 0,79 T i 45°, po czym dopuszcza punkt RF przy 14,26 GHz.

```bash
just docker-dev-control-checks "$PWD" woodpile-r3-R1-static
just docker-dev-control-checks "$PWD" woodpile-r3-R1-rf
```

Dla ośmiu podwarstw sprawdź uprzednio `woodpile-qualify-R2-both`.
Kolejne próby używają generatora R2-both.

```bash
just docker-dev-control-checks "$PWD" woodpile-r3-R2-200mT-0deg
just docker-dev-control-checks "$PWD" woodpile-r3-R2-200mT-45deg
just docker-dev-control-checks "$PWD" woodpile-r3-R2-800mT-0deg
just docker-dev-control-checks "$PWD" woodpile-r3-R2-800mT-45deg
just docker-dev-control-checks "$PWD" woodpile-r3-R2-rf
```

Każde polecenie obejmuje jedną próbę na CPU w podwójnej precyzji.
Limit 600 s i 4096 MiB RSS obejmuje wspólnie siatkowanie, kontrolę powłoki,
statykę i ewentualny etap RF. Przy skończonym limicie pamięci cgroup v2
budżet jest dodatkowo ograniczony do wolnej pamięci usługi pomniejszonej
o 512 MiB. Poniżej 256 MiB nie uruchamiamy procesu. Próbkowanie RSS nie
gwarantuje ochrony przed natychmiastowym wyczerpaniem pamięci. Wynik
`budget_exceeded` albo zakończenie bez raportu nie kwalifikuje próby.

Przed Solve skrypt powtarza kontrolę siatki, wnęki, grubości i trafień.
Wynik `mesh_failed` kończy próbę. Brak zbieżności według momentu siły
(`not_converged`) lub brak certyfikatu ponownego wyznaczenia pól
(`uncertified`) blokuje RF. Przy zgodności SHA-256 stanu i odcisku
topologii v3 wykorzystujemy tę samą siatkę i przekazujemy końcowe wartości
węzłowe jako `SampledMagnetization`. Całki i wsparcie pola w Ni wyznaczamy
w numeracji planu statycznego. Plan RF musi zachować jego skrót uporządkowanych
węzłów, Tet4 i markerów. Sprawdzamy również stan i parametry wymuszenia. Wymagamy solvera
produkcyjnego CPU z dynamiczną demagnetyzacją oraz skończonego pola
kartezjańskiego z osobnymi kanałami rzeczywistym i urojonym. Brak
któregokolwiek dowodu nie zalicza próby.

Raport `reconstruction.json` zawiera status, koszt, identyfikatory
uruchomień, skróty, energię, średnią magnetyzację i zależnie od zakresu
dwie surowe intensywności oraz współrzędne maksimum modułu składowej Z.
Roboczy Zarr jest usuwany po kontroli. Pojedynczy punkt nie daje widma
ani mapy modów. Pole `reproduction` pozostaje `NOT VERIFIED` nawet przy
poprawnym wykonaniu. Przykład GPU powyżej ilustruje zapis intencji w DSL.
Ścieżka GPU z dynamiczną demagnetyzacją wykorzystuje także obliczenia
hosta, dlatego ta próba nie wystawia dowodu wykonania strict GPU.

### Porównanie widma

Dla statyki wykonaj kombinacje pól 0,2 i 0,8 T oraz kątów 0° i 45°.
Dla widma przy 45° każdy krok pola jest oddzielnym punktem odpowiedzi.
Do `response_signal` przekaż węzły w metrach, wyłącznie czworościany Ni
i znormalizowane zespolone wartości węzłowe składowej Z z tej samej generacji.
Funkcja zakłada wycentrowany stos R2 bez obrotu. `spectrum` zachowuje
surowe sygnały, osobne normalizacje i lokalne maksima dyskretne. Nie
interpoluje pików ani nie potwierdza, że pole wygenerowane w modelu
odpowiada polu z pracy. Sprawdź położenia maksimum i mapy przestrzenne,
a także zmianę przy zagęszczeniu skanu pola i siatki.

Próby R1–R3 powyżej dotyczą regularnej rekonstrukcji. R2 ma 24 pręty
i sześć różnych rzędów w obu orientacjach. Nie należy jej używać do oceny
zgodności z geometrią opublikowaną przez autorów.

## Powłoka z modelu MPH o 28 prętach

[Przykład w Pythonie](../../examples/fem_woodpile_ni_28.py) odtwarza układ
4, 4, 3, 3 powtórzony dwukrotnie i siedem pozycji poprzecznych w obu
orientacjach. Parametry dotyczą [modelu MPH autorów](https://zenodo.org/records/18552513).
Plik STL z tego samego zestawu ma inne zakończenia prętów.
Skrypt `compare_ni_28.py` uruchom w katalogu z oryginalnym plikiem
`woodpile_14GHz_FULL_ROT.mph` i z `packages/fullmag-py/src` na `PYTHONPATH`.
Porównuje węzły obu powierzchni z parametrami sceny załadowanej z przykładu.

Dla wariantu A ustaw `refine_joint = False`, dla B ustaw `True`.
Zachowaj tę samą geometrię, tło i parametry generatora. Zapisz katalog CAD
w `Ni-28.fmce`, topologie z obu przebudów w `Ni-A.fmmt` i `Ni-B.fmmt`
oraz odpowiednie dane JSON zgodnie z opisem w `verify_ni_edges.py`.
Uruchom ten skrypt w katalogu z pomiarami, z włączonymi asercjami.
Porównuje zamknięte przecięcie w środku i osiem przecięć kontrolnych.
Domyślnie odtwarza wciśnięcie 410 nm. Dla próby 430 nm zmień
`penetration` w obu skryptach. Pobierz ponownie katalog CAD, a w B
wskaż cztery nowe łuki zewnętrzne środkowego skrzyżowania warstw 2 i 3.
Dla nowej pary użyj osobnego katalogu i opcji `--penetration-nm 430`.
Wyszukiwanie obejmuje połowę wciśnięcia z zapasem 6 nm po każdej stronie.
Dopiero zgodność z równaniami obu elips kwalifikuje punkty. Każda próba
porównuje dwie siatki przy stałej geometrii i wymaga kompletu 172 pętli CAD.
[Raport](../../docs/validation/2026-12-19-woodpile-mesh-qualification.md) rozdziela wyniki pomiaru geometrii,
siatkowania i obliczeń.

### Pomiar 56 końców prętów Ni

Dla geometrii 410 nm zachowaj B jako `Ni-B.fmmt` z `Ni-B.json`.
Po dodaniu powierzchni obu stron 56 końców do tych samych czterech
łuków zapisz `h30/build.fmmt` z `h30/build.json`. Użyj tego samego katalogu
CAD i uruchom z tego katalogu danych poniższe polecenie. Zmienna
`FULLMAG_ROOT` wskazuje checkout.

```bash
python3 -B "$FULLMAG_ROOT/tests/fem_woodpile_validation/verify_ni_caps.py" \
  Ni-B.fmmt h30/build.fmmt --fmce Ni-28.fmce --check > konce.json
```

Skrypt odtwarza pary powierzchni z próbek CAD i porównuje je z raportami
generatora. Każdy koniec powinien osiągnąć co najwyżej 80% pierwotnej
mediany w obszarze celu i od 85% do 115% w tle. Opcja `--check` zwraca
kod 1 po niespełnieniu tych roboczych progów, a nieprawidłowe wejście
zwraca kod 2. Osobno odczytaj liczbę wierzchołków wewnątrz powłoki
i Tet4 łączących obie jej strony. Same progi długości krawędzi nie
rozstrzygają o rozdzielczości przez grubość ani o zbieżności fizyki.
