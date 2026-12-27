# Walidacja C04 w trzech wymiarach

**Wszystkie cztery ścieżki spełniły kryteria numeryczne C04 3D.** Zbadaliśmy skończoną parę Py/Ru/Py z płaskimi i schodkowymi
powierzchniami. Wymiana międzywarstwowa IEC, magnetostatyka i wymiana
wewnątrz ferromagnetyków działają równocześnie. Każdy pomiar wykonaliśmy
osobno na CPU i GPU, w obu metodach. [Protokół i równania](Metoda.md)
opisują geometrię, granicę Robina, wagi objętościowe i kryteria.

![Przekrój przez uskok, wpływ geometrii na sprzężenie i ewolucja dwóch stanów niekolinearnych](comparison.png)

## Co pokazały obliczenia

**Zmiana geometrii.** Środkową jedną czwartą powierzchni podnieśliśmy o 1 nm
w obu warstwach. Pionowy odstęp Ru i stałe IEC pozostały jednakowe.
Z różnicy energii magnetostatycznych AP i P wyznaczyliśmy równoważne
sprzężenie wzdłuż X. Sprzężenia i ich różnice podajemy
w µJ/m². Dla CPU i GPU zaokrąglają się do tych samych wartości.
Ostatnia kolumna podaje większy z dwóch błędów względnych.

| Metoda | Płasko, n = 12 | Uskok, n = 12 | Różnica, n = 4 | Różnica, n = 12 | Błąd różnicy na gęstej siatce |
|---|---:|---:|---:|---:|---:|
| Całka powierzchniowa | −1090,8789 | −1087,0363 | — | 3,8426 | — |
| FDM | −1090,8789 | −1087,0363 | 3,8426 | 3,8426 | 8,24 × 10⁻¹² |
| FEM | −1098,3794 | −1094,1826 | 3,3773 | 4,1968 | 9,22% |

Zmiana dodatnia oznacza słabszą magnetostatyczną preferencję ustawienia
antyrównoległego. W tej małej próbce pole krawędzi istotnie wpływa na
wynik. Odczyt nie wyznacza osobnego współczynnika materiałowego dla Ru.
W FEM odchylenie zmienia znak po zagęszczeniu. Dwa podziały nie wystarczają
do ekstrapolacji. Powiększenie marginesu powietrza z 24 do 40 nm przesuwa
wynik dla n = 12 do 4,2028 µJ/m². Zmiana to 0,155% wartości
niezależnej całki. Maksymalna względna zmiana energii początkowej przy
tej kontroli wynosi 0,526%.

**Dynamika.** Oba zadane kąty, 106,26° i 73,74°, pozostają niekolinearne.
Dla każdego kąta porównujemy trajektorię w dziewięciu chwilach na
przedziale 0–0,9095 ps. Największy błąd pochodnej początkowej w FEM
zmienia się z 13,72% przy n = 4 do 3,08% przy n = 12.
Na gęstej siatce dla kąta ostrego sam błąd wynosi 1,55%.
Po wyłączeniu odmagnesowania maksymalna zmiana składowej
średniej warstwy wyniosła 7,31 × 10⁻³ w FDM i 7,16 × 10⁻³ w FEM.
Po wyłączeniu IEC wyniosła odpowiednio 6,28 × 10⁻⁴ i 6,29 × 10⁻⁴. Dotyczy to ruchu
z kąta rozwartego na uskoku dla n = 4. W obu filmach pojawia się
niejednorodność przestrzenna. Dla gęstych siatek odchylenie RMS od średniej
na końcu każdej z dwóch trajektorii na uskoku przekracza 0,020.

| Metoda | Urządzenie | Próby 3D | Maks. błąd początkowej energii pola¹ | Maks. błąd pochodnej¹ | Zmiana po podziale kroku przez 2 | Zmiana po zagęszczeniu siatki |
|---|---|---:|---:|---:|---:|---:|
| FDM | CPU | 26 | 6,00 × 10⁻¹² | 0,034% | 8,44 × 10⁻¹⁴ | 3,04 × 10⁻⁵ |
| FDM | GPU | 26 | 8,93 × 10⁻¹³ | 0,034% | 8,44 × 10⁻¹⁴ | 3,04 × 10⁻⁵ |
| FEM | CPU | 36 | 2,67% | 3,075% | 2,17 × 10⁻¹² | 3,65 × 10⁻⁴ |
| FEM | GPU | 36 | 2,67% | 3,075% | 2,17 × 10⁻¹² | 3,65 × 10⁻⁴ |

¹ Dla n = 12 i podstawowego obszaru powietrza. Energia odnosi się do
pola odmagnesowania. Ostatnie dwie kolumny podają maksymalną
bezwzględną zmianę składowej średniej magnetyzacji znormalizowanej.

| Porównanie | Maks. różnica składowej średniej warstwy | Maks. różnica składowej energii lub sumy [J] |
|---|---:|---:|
| FDM CPU i GPU | 5,43 × 10⁻¹⁴ | 1,01 × 10⁻²⁹ |
| FEM CPU i GPU | 6,66 × 10⁻¹⁶ | 2,93 × 10⁻³² |

Maksymalna różnica FDM i FEM przy n = 12 wyniosła 7,80 × 10⁻⁵ dla
średnich warstw. Maksymalny błąd normy spinów w migawkach wyniósł 1,78 × 10⁻¹⁵.
W żadnym z 13 888 przyjętych kroków energia całkowita nie wzrosła. Rozdzielczość i krok czasu dobrano do tej geometrii.
Próba obejmuje początek swobodnej ewolucji z tłumieniem pod stałym polem.
Nie wyznacza linii rezonansowych ani czasu przełączenia.

**Pole na etapach RK4.** Dla 35 przypadków FEM z odmagnesowaniem
na każdym urządzeniu wykonano 3476 kroków. W tych przebiegach
liczniki rozwiązań Poissona i wywołań prawej strony są równe.
CPU raportuje 17 380 rozwiązań (5 na krok), a GPU 13 939 (4 na krok
i jedno dodatkowe na przebieg). Kontrola bez odmagnesowania zgłosiła
zero rozwiązań. Maksymalne końcowe residuum CG na CPU wyniosło
1,02 × 10⁻¹³. Na GPU użyto bezpośredniego rozwiązania cuDSS.

**Poprawka FDM.** Obie implementacje przełączały się na przybliżenie
dipolowe zbyt wcześnie wzdłuż cienkiej osi. [Reprodukcja i test](Newell.md)
obejmują niezależną kwadraturę pary komórek, bezpośrednie jądro CUDA
FP64 i FP32 oraz oddzielny wzorzec dla całej próbki. W próbie z uskokiem
i magnetyzacją wzdłuż Z błąd względny energii FDM przy n = 12 spadł
z około 1,60 × 10⁻⁴ do 6,00 × 10⁻¹² na CPU i 6,24 × 10⁻¹³ na GPU.
Zgodność obu urządzeń sama nie wykrywała tej usterki.

## Zakres wniosku

- Wynik dotyczy jednej skorelowanej topografii o wysokości RMS 0,433 nm.
  Pole uwzględnia powierzchnie zewnętrzne i pionowe ścianki. IEC działa
  na poziomych parach, przy stałym odstępie pionowym 1,48 nm.
- W FDM użyliśmy masek i jawnych par w planie testowym. W FEM obszar
  Ru zawiera elementy niemagnetyczne domeny potencjału. Nie dodano
  publicznego konstruktora dowolnej topografii ani mikroskopowego modelu Ru.
- **Kwalifikacja materiałowa pozostaje otwarta.** [Wcześniejsza próba
  C04](../README.md#wynik-obliczeń) oraz jej powtórzenie zachowują osobną
  ocenę amplitudy sprzężenia, pętli i gałęzi optycznej. Test syntetyczny
  nie dostarcza brakujących pomiarów tej samej próbki. Nie wyjaśnia
  automatycznie rozbieżności względem doświadczenia.

## Dowody i odtwarzanie

[Rewizja pomiarowa](https://github.com/MateuszZelent/fullmag/tree/1a698836be40a942828628a4fafae7fc2139eee4)
zawiera kod, protokół i progi. [Mapa źródeł](source-map.json) podaje
symbole, wiersze i skróty plików tej rewizji. Po pomiarze zmieniliśmy
kolejność sprawdzania trajektorii w analizatorze. Weryfikuje teraz
kompletność wszystkich próbek przed porównaniem urządzeń. Ponowna ocena
zwróciła identyczne pliki JSON i CSV. Wyniki pochodzą z jednego pełnego
uruchomienia na AMD Ryzen Threadripper 3960X i NVIDIA GeForce RTX 4080 SUPER
ze sterownikiem 617.42. Pakiet i obie biblioteki mają zapisane
skróty SHA-256. Wykonanie wymaga FP64 i nie dopuszcza zastąpienia GPU
kodem CPU.

- [Surowy raport](qualification.json) obejmuje 60 grup,
  112 testów zewnętrznych oraz ich obserwacje. W czterech
  grupach 3D mieszczą się 124 symulacje, w tym 60 trajektorii
  i 64 jednokrokowe kontrole stanów początkowych. [Macierz](matrix.csv) i [wynik oceny](results.json) zawierają
  wartości bez zaokrąglania do formatu tabel.
- [Trajektorie](trajectories.csv) zawierają dla obu kątów i obu geometrii
  pełne wektory średnich warstw na gęstej siatce, czas w sekundach, kąty
  i energie. [Skrypt wykresu](plot_3d.py) korzysta z Matplotlib.
- [Kontrole wzorca](test_reference.py) oraz [próby uszkodzenia
  danych](test_assess_3d.py) można wykonać bez GPU. Te ostatnie modyfikują
  wyłącznie kopie wyników w pamięci, w tym przypadek identycznego błędu
  energii na obu urządzeniach.

Z katalogu głównego repozytorium można odtworzyć ocenę w nowym katalogu.
Wystarczy Python 3.10 lub nowszy. Matplotlib jest potrzebne tylko do wykresu.

```bash
D=docs/validation/rkky/c04_3d
OUT=$(mktemp -d)
python3 -B "$D/assess_3d.py" "$D/qualification.json" --out "$OUT" --require-quantitative
python3 -B -m unittest discover -s "$D"
python3 -B "$D/../c04/assess.py" "$D/qualification.json" --out "$OUT/material"
cmp "$D/results.json" "$OUT/results.json"
cmp "$D/matrix.csv" "$OUT/matrix.csv"
python3 -B "$D/plot_3d.py" "$D/qualification.json" --out "$OUT"
cmp "$D/trajectories.csv" "$OUT/trajectories.csv"
(cd "$D/.." && sha256sum --quiet -c SHA256SUMS.txt)
```

Dla nowego pomiaru użyj czystej rewizji w zarejestrowanym worktree,
gotowego środowiska Docker DEV z CUDA oraz pakietu natywnego z tego samego
commita. Wystarczy jedno z poniższych równoważnych poleceń.

```bash
just verify-rkky-c04 "$(git rev-parse HEAD)"
# Albo bez just
python3 -B scripts/run_rkky_qualification.py --source "$(git rev-parse HEAD)" --suite all
```

Raport i katalogi ocen obu prób C04 powstają w
`artifacts/qualification/rkky/`. Pełne uruchomienie wymaga również
spełnienia progów ilościowych 3D. Tryby diagnostyczne `snapshot` i
`--case` nie stanowią dowodu kwalifikacji.
