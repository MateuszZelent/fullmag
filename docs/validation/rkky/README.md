# Fullmag • RKKY • pakiet weryfikacyjny

**Stan na 25 grudnia 2026 r.** Dokumentacja i wzorce dla rewizji `63a6e201ceef94d136b14bcde331691c1bfe5803`. Raport PDF można czytać samodzielnie.

## Od czego zacząć

**Po wdrożeniu** zobacz [instrukcję dla A i B](#wdrożenie-a-i-b) oraz [wyniki pomiarów](#wyniki-czterech-ścieżek). Pozostałe materiały poniżej są archiwalnym punktem odniesienia.

1. **RKKY-Fullmag.pdf** zawiera skrót wyników, wykresy i kolejność prac.
2. [Fullmag-RKKY.md](../Fullmag-RKKY.md) zawiera pełną analizę, równania MyST, przykład, kontrakt API, tabelę testów, źródła i kryteria odbioru. Obok jest mapa źródeł dla walidatora Fullmag. Jej ścieżki są względne wobec głównego katalogu repozytorium z dołączonym dokumentem. Dokument i mapa są w katalogu nadrzędnym.
3. **Macierz-RKKY.csv** zawiera 30 przypadków. Kodowanie UTF-8 z BOM, separator średnik. Ostatnie kolumny są przeznaczone na dane z przyszłych pomiarów. „Wzorzec” wyznacza wartość oczekiwaną.
4. **wzorce/** zawiera sześć tabel liczbowych i podsumowanie JSON. Pliki liczbowe używają przecinka jako separatora pól i kropki jako separatora dziesiętnego. Wiersze dla wielu podziałów NM w przekladka.csv definiują warunek niezmienniczości. Nie pochodzą z natywnego solvera.
5. **blob_diff.json** porównuje identyfikatory ośmiu plików Git z rewizją kwalifikowaną. **fem_mesh_check.json** zawiera pomiar geometrii ze scenariusza stożkowego, zaś **problem_iec.json** pełny zapis przykładu z dwiema warstwami FM.

## Powtarzanie obliczeń

Z katalogu paczki uruchom `python referencje.py nowe_wyniki`. Nazwa katalogu wynikowego musi być nowa. Potrzebne są NumPy i SciPy. Sprawdzono na Pythonie 3.12.2, NumPy 2.1.3 i SciPy 1.14.1 z włączonymi asercjami. Skrypt nie korzysta z Fullmag. Odtwarza testy kątowe, dwa przypadki nasycenia, oczekiwane zachowanie odstępu, tablicę syntetyczną i elektrony w jednowymiarowym łańcuchu.

Dwie kolejne próby wymagają źródeł Fullmag z badanej rewizji i działającego środowiska Pythona projektu. W miejsce SCIEZKA_DO_REPO wstaw katalog główny tej kopii. Nie używaj opcji `-O`.

- `python sprawdz_deklaracje.py SCIEZKA_DO_REPO` przechwytuje jeden etap ze study_iec.py i porównuje pola fizyczne oraz wybór wykonania z problem_iec.json.
- `python sprawdz_siatke.py SCIEZKA_DO_REPO` tworzy i ponownie odczytuje testową siatkę w katalogu tymczasowym. Korzysta z przykładu w packages/fullmag-py/tests i wymaga Gmsh. W pomiarze użyto wersji 4.15.2. Liczba elementów i powierzchnia aproksymowanej bryły mogą zmienić się między wersjami. Odbiór dotyczy topologii, ciągłości zapisu i odczytu, grubości oraz ról NM.

Wymienione próby nie wykonują obliczeń LLG na CPU lub GPU. Procedurę ich przyszłej kwalifikacji podano w rozdziale 10 dokumentacji. Dane łańcucha oraz przykładowa tabela zależności od grubości są syntetyczne. Nie należy przenosić ich do badanej próbki jako parametrów Ru, Ta ani innego metalu.

## Wdrożenie A i B

Przegląd literatury i PDF w tym katalogu opisują stan przed wdrożeniem. Poniżej podano wykonywalny interfejs. [Wyniki czterech ścieżek](#wyniki-czterech-ścieżek) odnoszą się do późniejszej rewizji obliczeniowej. [Zapis głównego przebiegu](wyniki-ab.json) zawiera dokładne wartości i sumy kontrolne bibliotek. [Porównanie pełnych stanów](wyniki-przebiegow.json) zawiera pomiary wykonane przez publiczny program CLI. [Uzupełniona macierz](Macierz-AB.csv) rozróżnia pomiary i granice poszczególnych prób.

### A. Stałe sprzężenie dwóch powierzchni

Przy magnesach `a` i `b` o stykających się rozdzielonych śladach lub z określonym odstępem wybierz jedną deklarację. Dla sprzężenia biliniowego i bikwadratowego służy wywołanie

```python
study.couplings.interlayer_exchange(
    a, b, J1=-5e-4, J2=-1e-4, surface_selector="auto_facing",
    coupling_id="iec12",
)
```

Skrócona postać biliniowa wymaga jawnego wyboru wersji wykonania

```python
study.couplings.rkky(
    a.surface("top"), b.surface("bottom"),
    J1=-5e-4, execution="iec_v1", coupling_id="iec12",
)
```

W obu wywołaniach stałe są w J/m². Pierwsze dopuszcza niezerowe `J2`. Drugie tworzy jeden operator `interlayer_exchange` z `J2 = 0` i zachowuje pierwotną nazwę w `binding.requested_kind`. Wczytanie starszego aktywnego `rkky` bez `execution` pozostaje błędem planowania. Do tej samej pary nie dopisuj drugiego sprzężenia.

### B. Przewodząca przekładka

Dla dwóch pudełek FM o powierzchni 20 × 20 nm² i zakresach z od 0 do 2 nm oraz od 3 do 5 nm zadeklaruj dodatkową objętość. Zastąp poprzednią deklarację sprzężenia poniższą.

```python
study.geometry_object(
    fm.Box(20e-9, 20e-9, 1e-9).translate((0, 0, 2.5e-9)),
    name="Ru", geometry_name="ru_volume", object_id="nm_id", type="conductor",
)
study.couplings.interlayer_exchange(
    a, b, J1=-5e-4, J2=0.0, surface_selector="auto_facing",
    spacer="nm_id", spacer_material="Ru", spacer_thickness_m=1e-9,
    coupling_id="iec12",
)
```

Wersjonowane `rkky` przyjmuje te same trzy argumenty przekładki. Podaj identyfikator obiektu przewodzącego. Pole `spacer_material` identyfikuje materiał. Opcjonalne `spacer_thickness_m` porównuje wymiar nominalny z geometrią z tolerancją 10⁻¹⁵ m. Objętość musi wypełniać wspólny obszar przeciwległych ścian. Obsługiwane są pudełka i współosiowe walce lub ścięte stożki z osią +z i dopasowanymi promieniami na stykach. Do testów FDM użyto pudełek. W FEM potrzebny jest zaakceptowany certyfikat v3 z parą powierzchni i osobnym obszarem `metallic_ohmic`. Do powiązania znacznika FEM służy `marker:<nazwa>`.

Przykład pełnego stosu z parametrem `ru_layers` znajduje się w [teście skryptu FEM](../../../packages/fullmag-py/tests/test_mtj_m21_public_script_e2e.py). [Testy interfejsu Python](../../../packages/fullmag-py/tests/test_rkky_ab.py) dokumentują zapis, ponowne wczytanie i nieprawidłowe deklaracje. [Procedura kwalifikacji](../../../scripts/run_rkky_qualification.py) wykonuje testy w osobnych procesach, aby zachować rozdział stanu CPU i CUDA.


**Rewizja obliczeniowa** [`5b100efbefecacd36af1b9e212c8dbb4d13ccb97`](https://github.com/MateuszZelent/fullmag/commit/5b100efbefecacd36af1b9e212c8dbb4d13ccb97) · FP64 · NVIDIA GeForce RTX 4080 SUPER, 617.42 · 25.12.2026.

Weryfikacja dotyczy stałych `J1` i `J2` na jednej parze powierzchni. W etapie A operator łączy dwie warstwy ferromagnetyczne. W etapie B sprawdza dodatkowo tożsamość i rzeczywistą geometrię przewodzącej przekładki. W obu przypadkach użytkownik zadaje stałe w J/m². Sam wybór Ru nie wyznacza wartości ani znaku sprzężenia.

## Wyniki czterech ścieżek

W każdej ścieżce wykonano 54 konfiguracje. Odejmowano energię układu z wyłączonym IEC przy takim samym kierunku magnetyzacji. W kolumnie błędu gęstość energii odniesiono do skali 1 mJ/m². Ostatnia kolumna podaje bezwzględną sumę przeciwnych momentów powierzchniowych z centralnej różnicy energii przy kroku 0,0001 rad.

| Metoda | Urządzenie | Potwierdzony silnik | Maks. błąd energii | Suma momentów [J/m²] |
|---|---|---|---:|---:|
| FDM | CPU | `cpu_reference_multilayer` | 8,13e-17 | 3,39e-17 |
| FDM | GPU | `cuda_native_multilayer_convolution` | 1,76e-16 | 0 |
| FEM | CPU | `fem_cpu_native` | 4,34e-16 | 2,54e-15 |
| FEM | GPU | `fem_native_gpu` | 1,76e-16 | 3,39e-17 |

Wszystkie cztery ścieżki odtworzyły `J1` i `J2` z trzech kątów. Przy `J1 = −0,5 mJ/m²` i `J2 = 0` różnica energii AP − P wyniosła −1 mJ/m² dla odstępów 0,6, 0,825 i 1,2 nm. Utrzymanie tej samej wartości jest oczekiwane przy stałym sprzężeniu. Nie jest to prognoza materiałowa zależności od grubości.

## Które własności sprawdzono

| Próba | Zakres i kryterium | Wynik |
|---|---|---|
| A01–A03 | Zapis i odczyt skryptu, scena, walidacja IR, odwrócone pary, niedozwolone ściany, duplikaty i selektory markerów | Aktywne stare `rkky` zostaje odrzucone. `execution="iec_v1"` wybiera dokładnie jedno sprzężenie biliniowe. |
| A04–A06 | Energia, pochodna po obu kątach dla kroków od 10⁻³ do 10⁻⁷ rad, momenty, podwojenie grubości pierwszej FM | Maksymalny błąd znormalizowany energii 4,34e-16. Wartości analityczne pól w FM przy 90° to −0,25 i −0,15625 T. Zmierzone maksimum modułu pola zgadza się z przewidywaniem dla obu grubości. Przy jednym pryzmacie P1 w grubości węzeł powierzchniowy skupia połowę masy kolumny. |
| A07 | Dokładne przecięcie siatek FDM i maska | 300 i 280 nm². W FEM użyto wag par trójkątów z certyfikatu v3. |
| A08 | Relaksacja FDM i FEM na CPU i GPU bez odmagnesowania ze stanów 0,6 i 2,1 rad | Uzyskano 60° i 90°. Maksymalny błąd na dziewięciu parach węzłów FEM wyniósł 1,33e-05°. Energia nie rosła ponad tolerancję. |
| A09 | Cienkie FM na CPU i GPU w FDM | Próg 500 mT przy 1 i 0,05 A/m. Skok pola wokół progu wynosił 1 mT. |
| A10 | FDM, krzywizna energii wokół nasycenia, zaburzenie antysymetryczne, amplitudy 0,002 i 0,001, grubość 400 i 800 nm | Błąd poniżej 2% od kroku 0,125 nm. Zmiana grubości i amplitudy wpływała osobno na wynik o mniej niż 0,2%. |
| A11 | FDM, faza dwóch modów po 7 ps przy krokach 0,1 i 0,05 ps, CPU i GPU | 2,8 i 16,8 GHz w granicach 0,5%. Dla FEM odrębna próba analityczna modów SAF w C++. |
| A12 i R01 | Oryginalne testy SAF B1, w tym histereza, parytet CPU/GPU, gradient, wariacja FEM, anulowanie nieudanego kroku i transfery GPU | Wszystkie wymagane testy wybranego zestawu zakończyły się powodzeniem. |
| B01–B03 | Geometria Gmsh, ponowny odczyt, kontrola izolacji objętości i niezależny pomiar na pryzmatach FEM | Dla 1, 2, 4 i 8 podwarstw NM uzyskano 0,336 mJ/m² oraz 394704,26 A/m na obu urządzeniach. FDM zachowuje dwie warstwy magnetyczne i dokładny odstęp. |
| B04–B06 | Przekładka ze stałym J, pole dipolowe i wyzerowane IEC | Zmiana d nie zmienia wkładu IEC. W FDM największe odchylenie pola środkowej komórki od wzorca punktowego na siatce 15 × 15 wynosi 0,158%. W FEM oddzielnie sprawdzono ciągłość potencjału i zgodność CPU/GPU. Przy zerowym IEC zmiana kierunku i sztywności drugiej FM nie wywołała sprzężenia. |
| B07 | Dodatkowe regresje transportu w metalach | Sprawdzono osobno istniejące testy transportu NM/FM i zgodności FDM z FEM. Pomiar oporu przy odwróceniu prądu w konkretnym układzie Ru nie należy do tej kwalifikacji. |
| R02–R03 | Eksport, parametry operatora, odtworzenie stanu po błędzie kroku i identyfikacja źródeł | Potwierdzono konwersje oraz obsługę błędu kroku FEM. Nie badano przeładowania tabeli J(d) ani wszystkich nieudanych zmian konfiguracji sesji. |

## Pomiary ze skryptów użytkownika

Przez `fullmag-bin --headless` uruchomiono osiem przebiegów RK4 z krokiem 10⁻¹⁴ s. W FDM użyto dwóch pudełek FM i aliasu `rkky` z przekładką Ru. W FEM użyto trzech FM, przekładki Ru podzielonej na dwa elementy w grubości, bariery i otoczenia powietrznego. W FEM oba urządzenia wczytały tę samą siatkę. Dla każdej pary sprawdzono identyczny stan początkowy, skończoność wszystkich składowych, zmianę stanu i końcowy czas. Kryterium dotyczy największej normy różnicy wektorów w odpowiadających sobie miejscach i wynosi 10⁻⁸.

| Metoda | Liczba kroków | Liczba wektorów w zapisie | Maks. ‖m CPU − m GPU‖₂ |
|---|---:|---:|---:|
| FDM | 1 | 200 | 5,59e-20 |
| FDM | 2 | 200 | 1,09e-19 |
| FEM | 1 | 6424 | 2,05e-13 |
| FEM | 2 | 6424 | 4,39e-13 |

Dla `study_iec.py` obie ścieżki FDM zakończyły osiem punktów pola od 0 do 600 mT bez flagi braku zbieżności. Pierwsze trzy punkty mają status `Torque`, pozostałe pięć ma status `completed`. Największy błąd bezwzględny składowej x liczony osobno dla obu FM poza pasmem ±2 mT wokół 500 mT wyniósł 0,00057950 przy limicie 0,002. Dwa testy publicznego przepływu od relaksacji do modów własnych FEM również przeszły na CPU i GPU.

**Środowisko.** Procesor AMD Ryzen Threadripper 3960X 24-Core Processor. Pakiet CLI i biblioteki natywne powstały z `cdc4b92083c44cf59ebfff5e322b372015758dbc`. Testy Rust skompilowano z rewizji obliczeniowej podanej powyżej. Procedura sprawdziła brak różnic w `backends/` i odnotowała sumy bibliotek. Dla prób siatki w procesie Pythona podstawiono Gmsh 4.15.2. Domyślna wersja 5.0.0 w zastanym obrazie nie spełniała warunku generatora. Oba przepisy obrazu FEM zawierają już jawne przypięcie 4.15.2. Następnie zbudowano zarządzany obraz narzędziowy GPU z Gmsh 4.15.2. Próby obliczeniowe powyżej wykonano na opisanym pakiecie. Nie powtarzano osobnej budowy obrazu przeznaczonego wyłącznie dla CPU.

## Dobór rozdzielczości FDM

Poniższy próg bezwymiarowy wyznaczono z krzywizny energii dla domeny 800 nm i amplitudy 0,001. Ostatnia kolumna odnosi wynik CPU do granicy ciągłej h = 5. Krok 2 nm daje zbyt duży błąd dla tego przypadku.

| Δz [nm] | h CPU | h GPU | Błąd względem 5 |
|---:|---:|---:|---:|
| 4,0 | 3,2222208 | 3,2222208 | 35,556% |
| 2,0 | 3,8571410 | 3,8571410 | 22,857% |
| 1,0 | 4,3333311 | 4,3333311 | 13,333% |
| 0,5 | 4,6363611 | 4,6363611 | 7,273% |
| 0,25 | 4,8095212 | 4,8095212 | 3,810% |
| 0,125 | 4,9024363 | 4,9024363 | 1,951% |
| 0,0625 | 4,9506145 | 4,9506145 | 0,988% |

## Odtworzenie

W zarejestrowanym worktree z gotowym backendem Docker DEV z dostępem do CUDA uruchom `just verify-rkky-ab 5b100efbefecacd36af1b9e212c8dbb4d13ccb97` na tej samej czystej rewizji. Dla innego commita podaj jego pełny SHA. Po wykonaniu powstanie plik `artifacts/qualification/rkky/all-*.json` z nazwami prób, czasami, wersją sterownika, tożsamością źródeł i sumami bibliotek.

Pełny przebieg obejmował **60 testów**, w tym 7 prób integracyjnych. Można je powtórzyć oddzielnie przez `just verify-rkky-ab 5b100efbefecacd36af1b9e212c8dbb4d13ccb97 integration`. Przypadki A09–A11 są wyspecjalizowanymi próbami FDM. W FEM wykorzystano wariację energii, porównanie histerezy z FDM, analityczne mody i regresje magnetostatyki FEM. Kwalifikacja dotyczy zakresu A/B, bez automatycznego rozszerzania na całą macierz wydawniczą MTJ.

**Zakres fizyczny.** NM ma względną przenikalność 1 i nie ma własnej magnetyzacji ani dynamiki LLG. FDM uwzględnia rzeczywistą odległość w przesuniętym jądrze magnetostatyki. FEM ma certyfikowaną objętość NM. Etapy C i D, czyli kalibracja zależności od grubości i opis elektronowy, pozostają oddzielnymi zadaniami. Nie kwalifikowano importu dowolnej siatki JSON bez certyfikatu v3. Próba takiego importu została odrzucona przez planer.

Dokładne porównanie wektorów można powtórzyć w usłudze `backend` zarządzanego środowiska DEV. Ustaw ścieżkę importu pakietu Python Fullmag tej samej wersji i użyj Gmsh 4.15.2. Uruchom `python3 -B /opt/fullmag/source/docs/validation/rkky/sprawdz_parytet.py` z włączonymi asercjami. Skrypt tworzy tymczasowe pliki, używa jednej siatki FEM dla czterech przebiegów, wymaga GPU i na końcu wypisuje tabelę JSON. Liczba wektorów w pliku może obejmować węzły poza obszarem magnetycznym.
