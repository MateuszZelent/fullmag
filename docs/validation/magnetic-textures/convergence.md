# Zbieżność analizy tekstur na polu analitycznym

## Zakres

Kontrola dotyczy próbkowania, detekcji i przyczynowego pomiaru prędkości.
Porównuje pole analityczne na środkach komórek FDM z polem zapisanym w
węzłach Tet4 i przeciętym płaszczyzną P1. Oba warianty mają ten sam obszar
fizyczny i te same parametry tekstury. Test nie uruchamia solvera LLG ani
GPU. Zbieżność rozwiązania solvera i wydajność pełnej ścieżki pozostają
`NOT VERIFIED`.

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
