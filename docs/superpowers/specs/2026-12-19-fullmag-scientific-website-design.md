# FullMag dla badaczy mikromagnetyzmu

Projekt treści i układu strony głównej, 19 grudnia 2026 r. Wariant C z prezentacją produktu w stylu Tidy3D i COMSOL.
Podstawą przeglądu jest rewizja `52db27b1d7dbb65be6ca7bf0ecf750a5b166fc8c`.

## Cel i odbiorcy

Fizyk oceniający FullMag do własnej pracy powinien w kilka minut znaleźć
analogiczny problem, wybrać metodę, obejrzeć wynik i dotrzeć do ustawień
potrzebnych do jego powtórzenia. Strona ma też pokazać programiście, gdzie
w kodzie model fizyczny przechodzi w obliczenia. Tekst publiczny pozostaje
angielski. Każdy akapit pomaga podjąć decyzję lub zinterpretować obserwablę.

## Rozważane podejścia

- **A. Struktura artykułu metodycznego.** Ułatwia sprawdzenie algorytmów
  i cytowań. Do konkretnego zastosowania trzeba dotrzeć przez opis metod.
- **B. Atlas zastosowań.** Ułatwia znalezienie własnego układu fizycznego.
  Rozprasza informacje o implementacji i porównaniach pomiędzy przykładami.
- **C. Pytania badawcze połączone z metodami i walidacją.** Użytkownik wybrał
  ten wariant. Przykład prowadzi do wyniku, ograniczeń i źródła. Wspólna
  sekcja metod pozwala porównać obie dyskretyzacje bez powielania opisu.

## Treść i kolejność proponowane przez autora projektu

### 1. Pierwszy ekran

Pierwszy ekran pokazuje, jakie urządzenia badacz może modelować oraz jak
uruchomić FullMag lub obejrzeć program w działaniu. Prezentację otwiera
rozłożony stos złącza tunelowego na podstawie modelu VPW34-TJ8562.
Rdzeń wiru zatacza orbitę, kamera i warstwy pozostają nieruchome. To
ilustracja analityczna z umowną skalą czasu i odstępami między warstwami.
Pozostają automatyczny start, pauza, sterowanie klawiaturą oraz ograniczenie ruchu.
Pokaz Control Room prowadzi przez rzeczywiste widoki jednego przykładu.
Niżej czytelnik wybiera zastosowanie, porównuje metody i sprawdza dowody.

### 2. Pytania, metody i obserwable

Jeden z przykładów z magnoniki odpowiada na pytanie *Why can a spin-wave mode
be absent from an FMR spectrum?* W periodycznej warstwie permaloju
z otworami przy polu 100 mT zestawiamy profil własny przy k = 0 z widmem
po impulsie. Wyjaśniamy rolę symetrii wymuszenia oraz uśrednienia sygnału.
W przykładzie bazowym rozciągły mod FEM ma częstotliwość około 8,86 GHz.
Amplituda wektora własnego zależy od normalizacji. Intensywność sygnału
zależy od wzbudzenia i detekcji. Podpis identyfikuje konkretny mod i próbkę,
a odsyłacz prowadzi do [porównania trzech metod](https://docs.fullmag.mzelent.pl/tutorials/control-room-magnonic-crystal-fmr.html)
z analizą wrażliwości modów brzegowych na siatkę.

Kolejne krótkie opisy prowadzą do odpowiednich przykładów. Każdy zawiera
układ fizyczny, sposób obliczenia i wielkość do odczytania.

| Problem | Co sprawdza czytelnik | Rozdział w public_docs/site |
|---|---|---|
| Równowaga i przełączanie | Jak relaksacja po kolejnych krokach pola wyznacza gałęzie pętli M(H) i gdzie zachodzi odwrócenie namagnesowania | `python-api/studies/hysteresis.md` |
| Propagacja fal spinowych | Jak z mapy m(x,t) po impulsie uzyskać widmo w przestrzeni (k,f) i porównać je z modami Blocha w komórce periodycznej | `tutorials/control-room-spin-wave-dispersion.md`, `tutorials/eigensolve.md` |
| Nieliniowy rezonans | Jak odróżnić swobodną precesję od wymuszonej odpowiedzi RF i sprawdzić stabilność orbity mnożnikami Floqueta | `python-api/studies/nonlinear-orbits.md` |
| Transport spinowy | Jak zmienia się odpowiedź elektryczna złącza tunelowego z wirem w warstwie swobodnej pod wpływem pola i prądu | `tutorials/vortex-mtj-inl-vpw34.md` |
| Magnetoelastyczność | Jak sprzężenie fali spinowej z poprzeczną falą akustyczną w YIG otwiera przerwę w widmie | `examples/magnetoelastic/coupled-magnon-polarons/index.md` |

Krótki opis dynamiki Landaua–Lifshitza–Gilberta rozróżnia wkłady do pola
efektywnego (wymiana, magnetostatyka, anizotropia, DMI, pole zewnętrzne)
i bezpośrednie momenty sił STT/SOT. Fluktuacje termiczne wymagają
stochastycznego równania i jawnych ustawień próbkowania. Linki do
`physics/index.md` i `validation/qualification-status.md` pozwalają sprawdzić
zakres obsługi każdego badania. Szczegółowe równania i parametry pozostają
w dokumentacji naukowej.

### 3. Wybór metody i implementacja

Uzasadniamy wybór na przykładzie magnetostatyki. FDM na regularnej
siatce wykorzystuje splot obliczany przez FFT. W FEM można zagęścić siatkę
przy krzywiźnie brzegu i rozwiązać równanie Poissona dla potencjału.
W przykładzie z otaczającym powietrzem sprawdza się też zasięg domeny
i rząd aproksymacji potencjału. Na GPU dla obsługiwanych układów dostępne
są m.in. bezpośrednie rozwiązanie cuDSS i iteracyjne CG z AMG. Wybór zależy
od konfiguracji i dostępnej pamięci.

Pokazujemy drogę jednego badania od skryptu Python lub Control Room do
danych Zarr. `StudyBuilder.to_ir` przekazuje geometrię, parametry SI,
oddziaływania i opis etapu do `ProblemIR`. W Rust funkcja `fullmag_plan::plan`
sprawdza zgodność żądania i przygotowuje plan. Rozróżniamy FDM CPU, FDM GPU,
FEM CPU i FEM GPU. Pokazujemy związek C++/MFEM i CUDA z obliczeniami FEM
oraz cuFFT z FDM GPU. Zapisane ustawienia żądane i wybrane pozwalają
odtworzyć wybór. Wymuszenie niedostępnego GPU kończy się błędem.
Wskazujemy jeden konkretny wyjątek od pełnej dostępności metod na każdym
urządzeniu. Dyspersyjne zagadnienie własne z pasywną warstwą sprężystą
wymaga FEM CPU w podwójnej precyzji. Wybrane orbity nieliniowe i analiza
Floqueta mają realizacje GPU w FP64, z ograniczeniami opisanymi w macierzy.

Źródła implementacji i miejsca kontroli:

- `packages/fullmag-py/src/fullmag/world.py` — `StudyBuilder.to_ir`.
- `crates/fullmag-plan/src/lib.rs` — `plan`.
- `crates/fullmag-ir/src/study.rs` — `nonlinear_fem_gpu_stage`.
- `crates/fullmag-runner/src/solver_runtime/registry.rs` — `resolve_fem_nonlinear_orbit_runtime`.
- `backends/fdm/gpu/cuda/runtime/context.cu` — `context_preflight_single_grid_workspace`.
- `backends/fem/gpu/cuda/demag_poisson/cudss_direct_solver.cpp` — `resolve_demag_gpu_solver_strategy`.
- `crates/fullmag-runner/src/artifact_pipeline.rs` — `ZarrFieldMetadataBatch`.

### 4. Wynik, który można sprawdzić

[µMAG Standard Problem #4](https://www.ctcms.nist.gov/~rdm/std4/spec4.html)
opisuje przemagnesowanie paska 500 × 125 × 3 nm³. Po relaksacji do stanu S
mierzymy pierwszy moment, w którym średnia objętościowa zredukowanej
składowej mₓ przechodzi przez zero. Wyniki w ps pochodzą z
[opublikowanego porównania FullMaga](https://docs.fullmag.mzelent.pl/validation/mumag-sp4-fem-fdm-study.html)
i [danych Donahue i Portera](https://www.ctcms.nist.gov/~rdm/std4/Donahue.html).

| Realizacja | Pole 1 | Pole 2 |
|---|---:|---:|
| FullMag FDM GPU, 2,5 nm w płaszczyźnie | 138,50 | 136,85 |
| FullMag FEM GPU, tetraedry do 3 nm, potencjał P₂ | 138,18 | 136,10 |
| OOMMF, sześciany 1 nm | 138,42 | 136,68 |

Obie symulacje FullMaga wykorzystały ścisły tryb FP64 na RTX 4080 SUPER.
Dla pola 1 różnica między nimi wynosi 0,32 ps. Dla pola 2 wynik FEM
wyprzedza zakres 136,22–138,24 ps wyznaczony przez
[dwie siatki Albuquerque i współautorów](https://www.ctcms.nist.gov/~rdm/std4/Albuquerque.html).
Ten zakres opisuje dwie symulacje. Nie przypisujemy mu znaczenia przedziału
ufności ani oficjalnej tolerancji NIST. Odsyłamy do pełnych przebiegów
oraz map. Czas fizyczny przełączenia nie jest czasem wykonania programu.
Liczby dotyczą opublikowanych obliczeń. Projekt strony nie obejmuje nowych
uruchomień solverów ani uogólnienia trafności wyniku na inne geometrie.

### 5. Powtórzenie i cytowanie

Pozostają Control Room i kopiowalny przykład Python z opisem, który krok
tylko tworzy definicję badania, a który wymaga środowiska uruchomieniowego.
Podajemy odsyłacze do instalacji, skryptów, danych walidacyjnych, DOI
[oprogramowania](https://doi.org/10.5281/zenodo.24697660) i plików
`CITATION.cff` oraz `CITATION.bib`. Przy publikacji wyniku podajemy wersję
lub commit, siatkę, precyzję, warunki brzegowe i faktycznie wybrany solver.
Zachowujemy autorów, afiliacje, licencję i pełną informację o finansowaniu UE.

## Kontekst innych programów i granice twierdzeń

Wzorem [MuMax³](https://mumax.github.io/) i [magnum.np](https://arxiv.org/abs/2302.08843)
zestawiamy opis metody ze skryptem. Za przykładem [BORIS](https://arxiv.org/abs/2008.02478)
pokazujemy modele urządzeń. [TetraX](https://tetrax.readthedocs.io/en/latest/)
łączy dyspersję z profilami modów, a [OOMMF](https://math.nist.gov/oommf/)
prowadzi do danych i publikacji. Publicznie wymieniamy inne programy przy
konkretnych porównaniach i w podziękowaniach. Nie publikujemy rankingu.
FEM na GPU wykorzystują też [tetmag](https://tetmag.readthedocs.io/en/latest/)
i [CuPyMag](https://doi.org/10.1016/j.cpc.2026.110093). Podkreślamy możliwość
porównania FDM i FEM na GPU przy wspólnym opisie fizyki. Pomijamy deklaracje
pierwszeństwa, liczby konkurentów i przyspieszenia bez wspólnego protokołu.

## Forma i odbiór

To rozbudowa istniejącej statycznej strony `website/`. Sphinx na GitHub Pages,
domeny i bezpłatny hosting pozostają bez zmian. Nie dodajemy tuneli, płatnych
usług, backendu, analityki ani osobnego systemu budowania. Zachowujemy jasne
szkło w nawigacji, neutralną typografię oraz kolor pochodzący z danych.
Przykłady i porównanie czasów przełączania prowadzą do pełnych rycin w dokumentacji. Autor implementacji dobiera kadrowanie,
odstępy, dokładne nagłówki i progi responsywności. Liczby, legendy i opis
ograniczeń muszą pozostać czytelne bez powiększania grafiki.

Przed publikacją należy potwierdzić zgodność tabeli z obiema seriami, odnośniki
do dokumentacji i kodu, zgodność cytowania z metadanymi oraz działanie
przykładu na poziomie definicji badania. Testy strony mają obejmować
dotychczasowe kotwice, przekierowania, menu, kopiowanie, animację i pauzę.
Kontrola w przeglądarce obejmuje komputer, telefon od 320 px, klawiaturę,
ograniczony ruch i czytelność tabeli. Po publikacji sprawdzamy stronę pod
właściwą domeną i przejście do dokumentacji. Makieta lokalna służy wyłącznie
do oceny projektu.
