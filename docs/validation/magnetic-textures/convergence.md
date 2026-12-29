# Zbieżność analizy tekstur i porównanie dyskretyzacji FDM

## Zakres

Kontrola dotyczy próbkowania, detekcji i przyczynowego pomiaru prędkości.
Porównuje pole analityczne na środkach komórek FDM z polem zapisanym w
węzłach Tet4 i przeciętym płaszczyzną P1. Oba warianty mają ten sam obszar
fizyczny i te same parametry tekstury. Test nie uruchamia solvera LLG ani
GPU. Ostatnia sekcja opisuje oddzielną serię rzeczywistych symulacji FDM CPU.

## Pole odniesienia

Dla odległości $r$ od środka, kąta azymutalnego $\varphi$, promienia $R$
i szerokości ściany $w$ używamy tekstury Néela o ujemnej polaryzacji rdzenia.

```{math}
:label: texture-convergence-field
\theta(r)=2\operatorname{atan2}\!\left(\sinh(R/w),\sinh(r/w)\right),
\qquad \mathbf m=(\sin\theta\cos\varphi,\sin\theta\sin\varphi,\cos\theta).
```

Środek porusza się w kierunku $x$ po zadanej trajektorii. Druga współrzędna
pozostaje stała.

```{math}
:label: texture-convergence-motion
x(t)=x_0+A\sin(\omega t+\phi),\qquad
v_x(t)=A\omega\cos(\omega t+\phi).
```

Współrzędne $r,R,w,x,x_0,A$ są w metrach, $t$ w sekundach, $\omega$ w
$\mathrm{rad\,s^{-1}}$, $\theta,\varphi,\phi$ w radianach, a
$\mathbf m$ jest bezwymiarowe. Prędkość $v_x$ ma jednostkę
$\mathrm{m\,s^{-1}}$. Ładunek na całej płaszczyźnie wynosi $Q=-1$ dla
normalnej $+z$ i przyjętej orientacji. Skończone okno wnosi błąd brzegowy.

## Próby i kryteria

- Przestrzeń obejmuje pole 56 × 56 nm, promień 12 nm i ścianę 3,5 nm.
  Środek jest przesunięty względem siatki. FDM próbkuje środki komórek
  o bokach 4, 2 i 1 nm. FEM dzieli każdą komórkę przestrzenną na sześć
  czworościanów Kuhna, tworzy pole węzłowe i przecina slab na wysokości
  1,3 nm. Jest to siatka kontrolna, nie wynik generatora siatek solvera.
- W każdym zagęszczeniu wymagamy jednej tekstury Néela, błędu środka
  poniżej $0{,}5h$, względnego błędu promienia poniżej 2% i błędu ładunku
  poniżej $10^{-3}$. Dla tej konkretnej trajektorii sprawdzamy też spadek
  bezwzględnego błędu środka i względnego błędu promienia. Nie zakładamy
  monotoniczności błędu ładunku ograniczonego skończonym oknem.
- Próbki czasu mają odstępy 200, 100 i 50 ps i wspólny koniec 200 ps.
  Prędkość śledzenia jest różnicą wsteczną. Porównujemy ją z dokładną
  sieczną i z pochodną w końcu przedziału. Błąd przestrzenny prędkości
  ma próg 0,05 m/s. Wymagamy spadku błędu czasowego i zmierzonego błędu
  względem pochodnej. To kontrola różnicowania próbek, bez kroku integratora
  solvera.

## Uruchomienie

Z katalogu repozytorium, z dostępnymi zależnościami Python projektu.

```bash
PYTHONPATH=packages/fullmag-py/src OPENBLAS_NUM_THREADS=1 python -B scripts/analysis/verify_magnetic_texture_convergence.py
PYTHONPATH=packages/fullmag-py/src OPENBLAS_NUM_THREADS=1 python -B -m unittest scripts/test_verify_magnetic_texture_convergence.py
```

Opcja `--output /nowa/sciezka.json` zapisuje raport bez nadpisywania pliku.
Kod wyjścia 1 oznacza niespełnienie bramek analitycznych. Raport zawiera
błędy każdej próbki, czas ścienny oraz maksymalny RSS w jednostkach
`getrusage` systemu. Na Linux RSS jest podawany w KiB.

## Wynik kontroli źródłowej z 29 grudnia 2026

W WSL obie ścieżki spełniły bramki analityczne. Błąd promienia FDM dla
4/2/1 nm wyniósł około 0,998% / 0,215% / 0,056%, a Tet4/P1 około
0,865% / 0,238% / 0,056%. Błąd czasu względem pochodnej malał wraz ze
zmniejszaniem odstępu próbek. Są to wyniki konkretnego pola i położenia
względem siatki. Wydrukowany czas i RSS opisują wyłącznie tę kontrolę.

## Pozostałe bramki N i E

Bramka N w [planie](../../superpowers/plans/2026-12-25-magnetic-textures-plan.md)
wymaga również niezależnych przypadków fizycznych, testów negatywnych,
porównania na identycznych próbkach i oceny niepewności. Dla rzeczywistej
zbieżności solvera należy zagęścić siatkę i krok integratora niezależnie,
zachować parametry fizyczne oraz porównać obserwable w tych samych chwilach.
Wyniki GPU wymagają dowodu wykonania na urządzeniu.

Bramka E wymaga osobnego pomiaru przebiegów z monitorem wyłączonym,
podglądem i zapisem. Raportować przepustowość, opóźnienie p50/p95, CPU/GPU,
transfery, pamięć, utracone klatki i rozmiar danych. Cel p95 ≤ 250 ms oraz
narzut podglądu ≤ 5% jest celem planu, a nie wynikiem tej kontroli.
Pełna bramka E pozostaje `NOT VERIFIED`.

## Implementacja

Generator, cięcie i pomiary są w
`scripts/analysis/verify_magnetic_texture_convergence.py` w funkcjach
`analytic_field`, `tet_mesh`, `make_frames`, `spatial_row` i
`temporal_row`. Rekonstrukcję P1 realizuje
`packages/fullmag-py/src/fullmag/analysis/textures/support.py:cut_fem_p1_plane`.
Detekcję i prędkość wyznaczają odpowiednio
`packages/fullmag-py/src/fullmag/analysis/textures/detectors.py:detect_textures`
oraz `packages/fullmag-py/src/fullmag/analysis/textures/pipeline.py:track_textures`.
Regresje są w `scripts/test_verify_magnetic_texture_convergence.py`.

## Dwa rdzenie w obliczeniach FDM CPU z 29 grudnia 2026

W czterech dodatkowych biegach rozwiązaliśmy równanie LLG algorytmem RK4
z podwójną precyzją. Wszystkie użyły tej samej wersji solvera
`6443287da50fb923be1ef5f5baf439b8d4e7dd74`. Dla każdego sprawdzono skrypt,
identyfikator biegu i potwierdzenie zakończenia. Poniżej zestawiamy
11 wspólnych czasów od 0 do 20 ps co 2 ps. Nie interpolujemy położeń.

| Parametr zmieniany | Parametr stały | RMS odległości [nm] | Maks. odległość [nm] | Maks. różnica lokalnego Q | Maks. różnica całkowitego Q |
|---|---|---:|---:|---:|---:|
| Komórka 4 → 2 nm | Krok 25 fs | 0,31425 | 0,40454 | 0,009227 | 0,018454 |
| Komórka 2 → 1 nm | Krok 25 fs | 0,21723 | 0,26870 | 0,005896 | 0,011792 |
| Krok 50 → 25 fs | Komórka 2 nm | 0,00000186 | 0,00000454 | 8,36 × 10⁻⁸ | 1,67 × 10⁻⁷ |

Największą zmianę położeń powoduje rozdzielczość przestrzenna. Przy zmianie
siatki zmienia się też maska obszarów napędu. Pole części wspólnej podzielone
przez pole sumy rośnie z 0,8919 do 0,9547. Dla tej serii pozorny rząd
zbieżności RMS wynosi 0,53. Dwa kroki czasowe nie pozwalają ocenić rzędu
czasowego. Wcześniejszy bieg z krokiem 100 fs ma tylko dwa wspólne czasy,
więc nie uwzględniamy go w tabeli. Wynik dotyczy krótkiego ruchu przejściowego
i nie wyznacza błędu bezwzględnego ani prędkości ustalonej.

| Wariant | Identyfikator biegu |
|---|---|
| 4 nm, 25 fs | `run-live-29f1dbb67d81ad45f3119f99b3e192020d9a9f07a997e8ab28dd947d32152b5e` |
| 2 nm, 25 fs | `run-live-602cd92af64e2d7074ccaa84f92ac303f268f1f24e3cd732033289ae63b53ed6` |
| 1 nm, 25 fs | `run-live-287b73bc1cc3965379bafe4c1abfcf90343108d70cf2a1d4b9d8a83bbad946f5` |
| 2 nm, 50 fs | `run-live-75db9fd2a93bdd8f33ee1a5bc265000e43a9051d788258c4a531763cac3719cc` |

Do odtworzenia służą [generator serii](../../../scripts/analysis/prepare_magnetic_two_core_convergence.py)
i [porównanie zapisanych pól](../../../scripts/analysis/measure_magnetic_two_core_convergence.py).
Po wykonaniu każdego skryptu przez zarządzany launcher należy zachować jego
końcowe potwierdzenie w `activations/<wariant>.json`. Dla katalogu serii
w zmiennej `Q` pełną kontrolę uruchamia poniższe polecenie.

```bash
PYTHONPATH=packages/fullmag-py/src python3 -B scripts/analysis/measure_magnetic_two_core_convergence.py \
  --series-dir "$Q" --results-dir "$Q" --activation-dir "$Q/activations" \
  --output "$Q/convergence-measurement.json"
```
