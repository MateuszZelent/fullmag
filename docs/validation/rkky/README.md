# Fullmag • RKKY • pakiet weryfikacyjny

**Aktualizacja z 27 grudnia 2026 r.** [Rozszerzenie C04 o magnetostatykę 3D](c04_3d/README.md)
zawiera 124 symulacje płytek Py/Ru/Py z płaskimi i schodkowymi powierzchniami.
[Wynik materiałowy C04](#wynik-obliczeń) oraz [ocena 19 uwag](#weryfikacja-uwag-z-przeglądu-rkky)
pozostają osobnymi punktami odniesienia. Pierwotne wzorce i raport PDF
odnoszą się do rewizji `63a6e201ceef94d136b14bcde331691c1bfe5803` z 25 grudnia.

**Aktualny zakres.** [Stałe sprzężenie i fizyczna przekładka](#wdrożenie-a-i-b), [zależność J₁ i J₂ od grubości Ru](#etap-c-zależność-j₁-i-j₂-od-grubości-ru), [lokalna mapa C03](#etap-c03-lokalna-grubość-ru) oraz [walidacja C04](#etap-c04-walidacja-na-odłożonych-grubościach) mają osobne procedury i wyniki poniżej. PDF i pierwotne wzorce opisują stan przed tymi wdrożeniami.

## Od czego zacząć

**Po wdrożeniu** zobacz [instrukcję dla A i B](#wdrożenie-a-i-b) oraz [wyniki pomiarów](#wyniki-czterech-ścieżek). Pozostałe materiały poniżej są archiwalnym punktem odniesienia.

1. **RKKY-Fullmag.pdf** zawiera skrót wyników, wykresy i kolejność prac.
2. [Fullmag-RKKY.md](../Fullmag-RKKY.md) zawiera pełną analizę, równania MyST, przykład, kontrakt API, tabelę testów, źródła i kryteria odbioru. Obok jest mapa źródeł dla walidatora Fullmag. Jej ścieżki są względne wobec głównego katalogu repozytorium z dołączonym dokumentem. Dokument i mapa są w katalogu nadrzędnym.
3. **Macierz-RKKY.csv** zawiera 30 przypadków. Kodowanie UTF-8 z BOM, separator średnik. Ostatnie kolumny są przeznaczone na dane z przyszłych pomiarów. „Wzorzec” wyznacza wartość oczekiwaną.
4. **wzorce/** zawiera sześć tabel liczbowych i podsumowanie JSON. Pliki liczbowe używają przecinka jako separatora pól i kropki jako separatora dziesiętnego. Wiersze dla wielu podziałów NM w przekladka.csv definiują warunek niezmienniczości. Nie pochodzą z natywnego solvera.
5. **blob_diff.json** zachowuje osiem porównań z pierwszego audytu. [Bieżąca mapa](review-source-map.json) wiąże definicje z rewizją próby oraz identyfikatorami plików sprzed i po poprawkach. **fem_mesh_check.json** zawiera pomiar geometrii ze scenariusza stożkowego, zaś **problem_iec.json** pełny zapis przykładu z dwiema warstwami FM.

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

## Etap C. Zależność J₁ i J₂ od grubości Ru

Wersja `iec_table.v1` obsługuje jedną nieruchomą, jednorodną przekładkę Ru na parę powierzchni. W [przykładzie](study_ru.py) dwie warstwy permaloju o grubości 30 nm rozdziela 0,49 nm Ru. Po wczytaniu [tabeli w SI](ru-py-2007.json) wystarczy przekazać ją jako jedyne źródło współczynników.

```python
study.couplings.interlayer_exchange(
    lo, hi, surface_selector="auto_facing", coupling_id="iec_ru",
    spacer="ru", spacer_material="Ru", spacer_thickness_m=d, law=table,
)
```

Przy skanowaniu grubości przesuń górny FM i odpowiednio zmień wysokość oraz położenie obiektu Ru. W FEM odtwórz też siatkę. Opcjonalne `spacer_thickness_m` sprawdza zgodność deklaracji z geometrią. Planer korzysta z rzeczywistej odległości między powierzchniami, a w FEM dodatkowo wymaga potwierdzonej objętości NM. Ru nie ma tu magnetyzacji ani równania LLG. Nie dodawaj jednocześnie stałych `J1`, `J2` ani drugiego sprzężenia na tej samej parze.

W Control Room otwórz [przykład dynamiki](../../../examples/rkky_ru.py) z katalogu `examples` pełnej kopii repozytorium. Skrypt odczytuje tę samą tabelę JSON i wykonuje 10 ps ewolucji dwóch makrospinów przy 1 nm Ru. W drzewie modelu wybierz `Couplings → iec_ru`. Status `planner managed` oznacza, że planer rozpatruje obie powierzchnie razem. Przed uruchomieniem sprawdza ich geometrię, przekładkę i zakres tabeli. Sam status w edytorze nie potwierdza jeszcze poprawnego wykonania obliczeń. Zmianę grubości wprowadzaj w zmiennej `d` na początku skryptu.

### Jak czytać serię Py/Ru/Py

![Dwa zakresy grubości Ru i odczytane współczynniki J₁, J₂ wraz z granicami odczytu](ru-py-2007.png)

[Skrypt odtwarzający wykres](plot_ru.py) wymaga Matplotlib. Wygeneruj wykres w katalogu roboczym z kopią tabeli JSON.

[Belmeguenai i in., Physical Review B 76, 104414 (2007)](https://doi.org/10.1103/PhysRevB.76.104414), [rys. 1(b), strona 3 PDF](https://epub.uni-regensburg.de/14927/1/Belmeguenai-PRB07.pdf#page=3). Badano stos Si/Ta/Ni₈₁Fe₁₉(30 nm)/Ru(d)/Ni₈₁Fe₁₉(30 nm)/Ta otrzymany przez rozpylanie magnetronowe DC. Opis pomiarów podaje temperaturę pokojową. W tej serii nie przypisujemy jej dokładnej wartości w kelwinach.

- [Odczyt wykresu](ru-fig1b.csv) zawiera środki 27 kwadratów J₁ i 27 kół J₂, współrzędne w PDF, indeksy operatorów rysowania i widoczne końce słupków. Użyto wartości z dopasowań VSM/MOKE. Gwiazdki oznaczające efektywne sprzężenie z FMR oraz parametry symulacji z innych rysunków pozostają poza tabelą.
- Po sparowaniu znaczników uśredniono ich odcięte, przeliczono Å na nm i zaokrąglono do 0,01 nm. Wartości J zaokrąglono do 1 µJ/m². Plik JSON zawiera metry oraz J/m². Dla 0,49 nm odczytano **−377 i −513 µJ/m²**. Drobne różnice względem parametrów podanych przy innych rysunkach są możliwe.
- Dla dwóch rozróżnialnych końców słupka przyjęto większą odległość od zaokrąglonego J, dodano 1 µJ/m² zapasu na odczyt i zaokrąglono w górę do całkowitej liczby µJ/m². Brak lub zlanie końców pozostawia niepewność nieznaną. ±0,005 nm uwzględnia wyłącznie zaokrąglenie odciętej. Są to robocze granice odczytu. Nie określają poziomu ufności, rozrzutu między próbkami ani tolerancji technologicznej.
- Zatwierdzony zakres wejścia to **0,43–2,79 nm**. Dla innego stosu, tekstury, procesu lub temperatury dostarcz własną serię. Identyfikator i opis stosu służą do kontroli pochodzenia. Solver nie rozpoznaje zgodności mikrostruktury próbki z publikacją.

### Rozwiązywanie tabeli i zapis w wynikach

Dla $c=\mathbf m_1\cdot\mathbf m_2$ energia na jednostkę pola powierzchni wynosi $-J_1(d)c-J_2(d)c^2$. Waga górnego węzła to $u=(d-d_k)/(d_{k+1}-d_k)$. Oba współczynniki są interpolowane osobno z wagami $1-u,u$. Znaki są zachowane. Pochodna po $c$ wynosi $-J_1-2J_2c$. Planer przekazuje jedną parę liczb do tego samego operatora, którego używają etapy A i B. Brak sortowania, automatycznego wyboru materiału i ekstrapolacji. Jedynie różnice w granicach błędu arytmetyki zmiennoprzecinkowej są utożsamiane z węzłem.

Pola identyfikujące serię to `version`, `series_id`, `material`, `stack`, `source`, `conditions`, `interpolation`, `thickness_unit` i `energy_unit`. Wymagane są co najmniej dwa punkty `d_m, j1, j2` uporządkowane według ściśle rosnącej dodatniej grubości. Opcjonalne `temperature_k` opisuje warunki serii. Prawo nie interpoluje w temperaturze. W metadanych etapu odczytaj `metadata.json → execution_provenance → iec_tables → <coupling_id> → table`. Znajdziesz tam m.in. `series_id`, `law_sha256`, `thickness_m`, `bracket_m`, `weights`, `j1_j_per_m2`, `j2_j_per_m2` i granice wraz ze znakami. Skrót pochodzi z serializacji całej zweryfikowanej struktury, w tym niewykorzystanych węzłów. Suma pliku JSON obejmuje również jego formatowanie.

Grubość zapytania i odcięte węzłów mają niezależne granice $\Delta d$.
Dla wagi $u$ błąd interpolowanej odciętej wynosi co najwyżej
$(1-u)\Delta d + u\Delta d$. Przesunięcie obu węzłów w tym samym
kierunku osiąga tę granicę. Wraz z błędem zapytania daje to przedział
$d\pm 2\Delta d$. Obwiednia obejmuje końce odcinka i wszystkie zawarte w nim
węzły z ich granicami $J_b\pm\Delta J_b$. Dla 0,445 nm w tabeli Py zakres
J₁ wynosi od −30,50 do +216,17 µJ/m². Znak jest nieokreślony
(`indeterminate`). Przycięcie do dziedziny oznaczamy
`clipped_at_domain_boundary`, zachowując obliczalną część obwiedni.
Znak ma wtedy status `unknown`, podobnie jak przy niepełnych granicach
niepewności. Nie ekstrapolujemy nominalnej grubości. Przy różnicy dwóch
współrzędnych z dopuszczamy na końcach tabeli błąd zaokrąglenia zależny
od skali tych współrzędnych, ograniczony tolerancją geometryczną.

### Sprawdzian danych C04

Wartości w pominiętych punktach obliczono wyłącznie z sąsiadów po obu stronach wyłączonego bloku. Próby powtórzono dla każdego położenia bloku wewnątrz tabeli. Błędy i trafność znaków dotyczą danych wejściowych. Osobno mierzymy błąd operatora numerycznego.

| Liczba wyłączonych punktów naraz | Składnik | Prognozy | Średni błąd bezwzględny [µJ/m²] | Maksimum [µJ/m²] | Trafne znaki rozstrzygniętych znaczników |
|---|---|---:|---:|---:|---:|
| 1 | J₁ | 25 | 23,23 | 94,00 | 23/23 |
| 1 | J₂ | 25 | 10,86 | 63,00 | 18/18 |
| 2 | J₁ | 48 | 38,51 | 149,67 | 45/45 |
| 2 | J₂ | 48 | 17,90 | 82,00 | 35/35 |

W drugim sprawdzianie 24 bloki zachodzą na siebie. Znak uznano za rozstrzygnięty, gdy znana granica odczytu obserwowanego znacznika była mniejsza od jego modułu. Wszystkie takie odłożone znaczniki są ujemne. Jedyny dodatni J₁ leży na lewym końcu serii. Nominalne zero interpolacji **około 0,456 nm** wypada między 0,43 a 0,46 nm. Niepewność prawego znacznika obejmuje zero. Te próby nie potwierdzają niezależnie położenia zera ani dodatniej gałęzi.

Dla dwóch równoważnych makrospinów bez anizotropii i pola rozmagnesowania w minimum niekolinearnym $c=-J_1/(2J_2)$ przy $J_2<0$ i $|c|<1$. Z tabeli dla 0,49 nm otrzymujemy $M_r/M_s=\sqrt{(1+c)/2}=0{,}562385$. Pozwala to odnieść skalę remanencji do zakresu 55–60% na rys. 1(a) tej samej pracy. Dane o sprzężeniu pochodzą z dopasowań do pętli. Wymagana do pełnej walidacji materiałowej niezależna seria z obiema gałęziami, pętlami i modami nadal pozostaje do pozyskania.

### Jak powtórzyć próby

1. Opcjonalnie zapisz lokalnie artykuł z podanego adresu. Uruchom `python verify_fig1b.py /ścieżka/Belmeguenai-PRB07.pdf` z pakietem `pypdf` 6.3.0. Skrypt sprawdza wersję dokumentu po SHA-256 i porównuje pozycje znaczników oraz słupki z CSV.
2. W katalogu tego pliku wykonaj `python check_ru.py` bez opcji `-O`. Skrypt odbudowuje węzły z CSV, porównuje je z JSON i wypisuje wszystkie prognozy pominiętych bloków. Wystarcza biblioteka standardowa.
3. W zarejestrowanym, czystym worktree z gotowym backendem Docker DEV oraz GPU uruchom `just verify-rkky-c "$(git rev-parse HEAD)"`. Polecenie obejmuje także regresje A/B i zapisuje raport w `artifacts/qualification/rkky/`. Wymagane jest rzeczywiste wykonanie CUDA.
4. W kontenerze tego samego backendu z aktualnym pakietem, z katalogu `/opt/fullmag/source`, uruchom `python3 -B docs/validation/rkky/check_cli_c.py` z `PYTHONPATH=/opt/fullmag/source/packages/fullmag-py/src:/opt/fullmag/package`. Dla FEM wszystkie próby korzystają z jednej siatki. W osobnym katalogu można uruchomić `study_ru.py` przez CLI Fullmag z sąsiednim plikiem JSON.

**Granice wydania.** C01 i C02 dotyczą stałej przestrzennie grubości. C03 wprowadza współczynniki dla każdej pary komórek lub punktu kwadratury. Wstępny sprawdzian C04 powyżej dotyczy jednej serii. Rozszerzenie na trzy stosy, pętlę i mody opisano w [wynikach C04](#etap-c04-walidacja-na-odłożonych-grubościach). Obliczanie sprzężenia ze struktury elektronowej należy do etapu D. Weryfikacja opisana tutaj nie zmienia rejestru kwalifikacji wydawniczej MTJ.

### Wyniki weryfikacji etapu C

Pakiet CLI, biblioteki natywne i testy pochodzą z [tej samej czystej rewizji `7aae224964579cd9486d9592ec3ee6bbfeff0aa9`](https://github.com/MateuszZelent/fullmag/commit/7aae224964579cd9486d9592ec3ee6bbfeff0aa9). Procesor AMD Ryzen Threadripper 3960X 24-Core Processor. Karta i wersja sterownika NVIDIA GeForce RTX 4080 SUPER, 617.42. Pełny przebieg obejmował **68 zaliczonych testów**, w tym regresje A/B i siedem prób integracyjnych. Wszystkie cztery ścieżki pracowały w FP64. Testy CUDA wymagały urządzenia i odrzucały przełączenie na CPU.

#### Energia, pole i moment

Dla każdej ścieżki sprawdzono 7 grubości syntetycznych (C01), zmianę tabeli przy ustalonej szczelinie (C02) oraz 27 grubości z publikacji i środek pierwszego przedziału (C04). Od wyniku z IEC odejmujemy energię identycznego układu bez IEC i dzielimy przez pole powierzchni. Z otrzymanej gęstości $e$ wyznaczamy $J_1=[e(180°)-e(0°)]/2$ i $J_2=e(90°)-[e(0°)+e(180°)]/2$. Przy 60° porównujemy maksimum pola i momentu z rozwiązaniem analitycznym i ze stałymi. W tym teście pojedynczy pryzmat P1 przez grubość warstwy daje węzłowi powierzchniowemu połowę masy. W tabeli korygujemy czynnik dwa wyłącznie przy porównaniu maksimum z modelem jednorodnym.

| Ścieżka | Maks. błąd energii na powierzchnię [J/m²] | Maks. błąd pola [A/m] | Maks. błąd momentu [A/m] | Maks. błąd odtworzenia J₁ lub J₂ [J/m²] | Mr/Ms przy 0,49 nm |
|---|---:|---:|---:|---:|---:|
| FDM CPU | 2,490e-18 | 9,913e-10 | 8,586e-10 | 1,491e-18 | 0,5623849243 |
| FDM GPU | 2,490e-18 | 9,895e-10 | 8,567e-10 | 1,491e-18 | 0,5623849243 |
| FEM CPU | 2,500e-18 | 1,579e-09 | 8,658e-10 | 1,465e-18 | 0,5623850409 |
| FEM GPU | 2,490e-18 | 9,968e-10 | 8,622e-10 | 1,491e-18 | 0,5623860099 |

Maksima obejmują C01, C02 i numeryczną część C04. Próg znormalizowany wynosił 10⁻⁸, przy skalach 10⁻³ J/m² i 10⁶ A/m. Dopuszczalna bezwzględna różnica remanencji względem 0,5623849243 wynosiła 0,001. Przykład CLI z dwiema warstwami Py zakończył relaksację po 7 krokach. Próg 0,1 A/m odpowiada wartości `tolT = 4e-7 * pi * 0.1` w teslach w publicznym API.

#### Dynamika i widma

Dla szczeliny 1 nm wyznaczono niezależnie J₁ = −57,421053 µJ/m² i J₂ = −33,263158 µJ/m² z punktów 0,93 i 1,12 nm. Wykonano 12 przebiegów RK4, po jednym i dwóch krokach z tabelą oraz po dwóch krokach ze stałymi na każdej ścieżce. Krok czasu wynosił 10⁻¹⁴ s. Porównano normy różnic całych wektorów magnetyzacji, po 200 w FDM i 6424 w FEM. Największa różnica CPU/GPU wyniosła **3,439e-13**, a tabela/stałe **2,221e-16**, przy progu 10⁻⁸. Stan początkowy był identyczny w obrębie każdego porównania. Wszystkie przebiegi z tą serią zachowały ten sam skrót tabeli.

| Urządzenie | FDM w fazie [GHz] | FDM w przeciwfazie [GHz] | FEM z tabelą [GHz] | FEM ze stałymi [GHz] |
|---|---:|---:|---:|---:|
| CPU | 8,400000000 | 4,929473698 | 1,696505146 | 1,696505145 |
| GPU | 8,400000000 | 4,929473698 | 1,696505153 | 1,696505080 |

Są to dwa różne wzorce numeryczne. W FDM użyto równych warstw 2 nm o $M_s=10^6$ A/m, pola 0,3 T, zerowego tłumienia i początkowej amplitudy 5 × 10⁻⁵. Częstotliwości z fazy po 128 krokach porównano z 28 GHz/T pomnożonymi przez $B$ lub $B+2(J_1+2J_2)/(M_s t)$. Maksymalny błąd względny wyniósł 2,769e-09 przy progu 0,005. W FEM użyto współosiowego stożka z dwiema warstwami pryzmatów w Ru, polem rozmagnesowania i wymianą z warstwą przypinającą. Po relaksacji wyszukano mod najbliższy 0,6 GHz. Różnica względna CPU/GPU z tabelą wyniosła 4,169e-09, a największa różnica tabela/stałe 4,308e-08 przy progu 10⁻⁴. Te geometrie służą sprawdzeniu przeniesienia współczynników i dynamiki. Nie są odtworzeniem próbki z publikacji.

- [Macierz pomiarów](Macierz-C.csv) zawiera osobne maksima dla C01, C02 i C04.
- [Raport testów natywnych](wyniki-c.json) zawiera kontrolę wersji, nazwy prób, czasy i obserwacje.
- [Wyniki CLI](wyniki-c-cli.json) zawierają skróty skryptów, wektorów, informacje o wykonaniu, wyniki widm i podsumowanie sprawdzianu danych. Widma można powtórzyć przez `python3 -B docs/validation/rkky/check_spectrum_c.py` w tym samym kontenerze co `check_cli_c.py`.

## Etap C03. Lokalna grubość Ru

W tej wersji przekładka wypełnia zadaną płaską szczelinę. Zmierzona odległość między ferromagnetykami pozostaje grubością geometryczną. Użytkownik może dodatkowo zadać statyczny profil efektywny $d(x,y)$ dla wymiany międzywarstwowej. Ta sama tabela zwraca dwa lokalne współczynniki. W szczególności nie należy uśredniać grubości przed obliczeniem energii. W przedziale przecinającym węzeł tabeli wynik dla średniej grubości może się różnić od średniej wartości sprzężenia.

### Wprowadzenie mapy

[Przykład przestrzenny Py/Ru/Py](../../../examples/rkky_ru_map.py) podaje mapę w wywołaniu `study.couplings.interlayer_exchange` razem z `law`, `spacer`, `spacer_material="Ru"` i grubością odniesienia `spacer_thickness_m`. Zestaw 27 punktów pochodzi z [rys. 1(b) pracy Belmeguenai i in.](https://doi.org/10.1103/PhysRevB.76.104414). Przykładowy gradient jest syntetyczny. Publikacja opisuje zależność od grubości dla Py(30 nm)/Ru/Py(30 nm). Nie dostarcza mapy lokalnej tej próbki.

```python
ru_map = {
    "version": "ru_thickness_map.v1",
    "interpolation": "piecewise_constant",
    "x_m": [-10e-9, 0.0, 10e-9],
    "y_m": [-10e-9, 10e-9],
    "values_m": [[0.65e-9, 1.20e-9]],
}
study.couplings.interlayer_exchange(
    bottom, top, surface_selector="auto_facing", coupling_id="iec_ru",
    spacer="ru", spacer_material="Ru", spacer_thickness_m=1e-9,
    law=law, spacer_thickness_map=ru_map,
)
```

Ten fragment zastępuje wywołanie w przykładzie. Ustala grubości 0,65 i 1,20 nm na dwóch połówkach interfejsu o wymiarach 20 × 20 nm. Każdy punkt mapy ma dwie współrzędne w globalnym układzie XY. Wszystkie długości są w metrach, oba współczynniki w J/m². Pierwszy indeks macierzy wybiera wiersz Y, drugi kolumnę X.

| Interpolacja | Interpretacja osi o długościach Nx i Ny | Rozmiar `values_m` |
|---|---|---|
| `piecewise_constant` | Granice przedziałów. Na granicy wewnętrznej obowiązuje przedział o większej współrzędnej. Ostatni zawiera także prawy koniec. | (Ny − 1) × (Nx − 1) |
| `bilinear` | Węzły. Najpierw interpoluje się grubość po X i Y. Następnie dla tej grubości wyznacza się oddzielnie J₁ i J₂, odcinkami liniowo. | Ny × Nx |

Każda oś musi rosnąć, zawierać co najmniej dwie skończone liczby i mieć odstępy powyżej 2 × 10⁻¹⁵ m. Mapa musi obejmować cały aktywny styk, także jego brzegi. Tolerancja brzegowa 10⁻¹⁵ m dotyczy błędów położenia. Każda zadana grubość, również poza użytym fragmentem mapy, musi należeć do zakresu kalibracji. Brak pokrycia, zły wymiar, wyjście poza zakres lub równoczesne podanie stałych i mapy kończy obliczenia błędem. Bez mapy działa jednorodny model C01.

### Obliczenia i zapis wyniku

Dla $c=\mathbf m_1\cdot\mathbf m_2$ lokalna energia powierzchniowa wynosi $e=-J_1(d)c-J_2(d)c^2$. Wkład do pola po obu stronach zawiera $J_1(d)+2J_2(d)c$. Solver wykorzystuje te same próbki w energii i polu. W operatorze modalnym FEM uwzględnia je również w drugiej pochodnej.

- **FDM** wyznacza prostokąt wspólny dla aktywnej pary komórek. Dla mapy biliniowej próbkuje środek prostokąta. Przy mapie stałej kawałkami oblicza przecięcia z pikselami i średnią J₁ i J₂ ważoną polami przecięć. Przy kilku pikselach zapisuje `fdm_overlap_area_weighted`. Średnia grubość służy wyłącznie do opisu próbki. Prawo stosuje się przed uśrednieniem współczynników. Maska wyłącza nieaktywne pary. Dwa kierunki odczytu pola korzystają z tych samych współczynników.
- **FEM** wymaga certyfikowanej pary trójkątów i jawnej, niemagnetycznej objętości Ru. Dla odpowiadających sobie punktów obu ścian odczytuje mapę w rzucie środka łączącego je odcinka na XY. Działa to także przy różnych promieniach przekładki stożkowej. Obie ściany muszą mieścić się w mapie. Waga powierzchniowa jest średnią pól obu trójkątów. Dla każdej pary solver stosuje sześć punktów [kwadratury Dunavanta stopnia czwartego](https://doi.org/10.1002/nme.1620210612). To skończone próbkowanie. Na nieciągłości należy dopasować krawędzie siatki do skoku lub sprawdzić zbieżność po zagęszczeniu.
- **CPU i GPU** dostają próbki z tego samego planu. Wersja v2 funkcji konfiguracji przenosi lokalne J₁ i J₂, a v1 zostaje dla przypadku skalarnego. W układzie mieszanym pary skalarne dostają powtórzone stałe. Po inicjalizacji wartości pozostają w pamięci urządzenia. Operator modalny używa bitu 7 i grup po sześć rekordów.

Pełne wejście jest w `parameters.binding.spacer.thickness_map` i `parameters.law`. Metadane etapu pod `execution_provenance.iec_tables[id].spatial` podają metodę, wymiary, serię, liczbę próbek i zakresy obliczonych wartości. `map_sha256` i `law_sha256` identyfikują typowane wejścia po serializacji w Rust. `samples_sha256` identyfikuje kolejne trójki liczb FP64 (d, J₁, J₂) w porządku little-endian. Kolejność zależy od par i kwadratury, więc porównujemy CPU z GPU przy tej samej dyskretyzacji. Minima i maksima opisują zróżnicowanie przestrzenne przed uśrednieniem pikseli. Odrębne granice niepewności obejmują cały wykorzystany zakres grubości, także wartości pośrednie. Dla stałej przekładki B rekord zawiera geometrię bez tabeli i mapy.

**Granice modelu.** Profil efektywny zmienia wyłącznie wymianę międzywarstwową. Geometria, demagnetyzacja i transport nadal korzystają z płaskiej szczeliny odniesienia. Metoda nie odtwarza ruchu granicy ani struktury elektronowej. Redukcja B-DMM zakłada jednorodność boczną i odrzuca tę mapę.

### Weryfikacja C03

![Lokalne wartości grubości i współczynników w środku komórek oraz osobny test znoszenia momentów](ru-c03.png)

Górny rząd pokazuje niezależne przeliczenie w środkach 16 komórek z [przykładu](../../../examples/rkky_ru_map.py). Grubość wynosi tam 0,615–1,200 nm. Wartości J₁ mieszczą się między −613,83 i −52,57 µJ/m², a J₂ między −344,00 i −27,89 µJ/m². Mniejsza wartość bezwzględna J₁ przy 0,865 nm niż przy 1,200 nm ilustruje, dlaczego proste przeskalowanie całej mapy nie wystarczy. Przykład zakończył 1000 kroków RK4 w czasie fizycznym 10 ps. Porównano wszystkie trzy zakresy z metadanymi planu i sprawdzono normy 32 wektorów końcowych.

**Znoszenie wypadkowe i odpowiedź lokalna.** Dolna część wykresu dotyczy oddzielnego wzorca syntetycznego. Na kwadracie 10 × 10 nm ustawiono kąt 60°, jednakowe ferromagnetyki i dwa przedziały o równej powierzchni. Przy J₁ = ±0,5 mJ/m² i J₂ = 0 przewidywane wkłady połówek po podzieleniu przez całe pole styku wynoszą ∓1,25 × 10⁻⁴ J/m². Dla J₁ = 0 i J₂ = ±0,25 mJ/m² wynoszą ∓3,125 × 10⁻⁵ J/m². Wkład każdej połowy zmierzono również osobno, zerując drugą.

Od wyniku odejmujemy przebieg o zerowym IEC. Po kroku RK4 o długości 10⁻¹⁷ s mierzymy znaki i maksimum |Δm_z| w wybranych punktach po dwóch stronach granicy. Osobno liczymy normę średniej zmiany wektora każdej warstwy, w FEM z wagami skupionej macierzy mas. Jest to test krótkoczasowej odpowiedzi na moment. Skończony krok pozostawia składnik drugiego rzędu. Kryterium wymaga, aby większa z obu norm była mniejsza niż 10⁻⁴ maksimum lokalnego. Dla obu składników wymagamy błędu energii poniżej 10⁻¹³ J/m² i lokalnego sygnału powyżej 10⁻⁹. Iloraz odpowiedzi dla osobnych prób J₂ i J₁ powinien wynieść 0,5 z tolerancją 0,001.

**Dynamika.** Oba urządzenia korzystają z identycznego stanu początkowego w ramach danej dyskretyzacji. Po dwóch krokach RK4 po 10⁻¹⁴ s porównujemy parami pełne wektory w 200 komórkach FDM albo 6424 węzłach FEM. Model FDM ma 100 par. Stożkowy model FEM używa 1272 próbek na 212 parach trójkątów i jawnej przekładki Ru o dwóch warstwach elementów. Jednorodna mapa 1 nm ma dać ten sam wynik co tabela i jawne stałe. Dla mapy biliniowej i schodkowej mierzymy przestrzenne zróżnicowanie różnicy względem przypadku jednorodnego po odjęciu średniej. Dodatkowo w FDM wybieramy kąt zerujący J₁ + 2J₂ cos θ i porównujemy go z wyłączeniem IEC.

**Częstotliwości.** W FDM wyznaczamy szybkość zmiany fazy średniej magnetyzacji po 128 krokach przy 0,3 T, dla zaburzeń zgodnych i przeciwnych. W przypadku niejednorodnym jest to krótki pomiar fazy, który może zawierać wiele modów. W FEM po minimalizacji rozwiązujemy problem własny i wybieramy jeden mod w pobliżu zadanej częstotliwości docelowej 0,6 GHz. GPU musi zgłosić `production_gpu`. Próg względnej różnicy CPU–GPU wynosi 10⁻⁶ w FDM i 10⁻⁴ w FEM. Dla zmiennej mapy wymagamy też zmiany powyżej 10⁻⁴ względem wyniku jednorodnego w serii przeciwfazowej FDM i w wybranym modzie FEM. Dwa modele mają inne geometrie i obserwable. Porównania CPU–GPU wykonujemy osobno dla każdej metody.

### Wyniki C03

Poniższe tabele i pomiar powtarzalności opisują pierwotną kwalifikację
C03 na wskazanej dalej rewizji. Bieżące testy obejmują także niecentryczne
cięcie komórek przez mapę schodkową. Na nowej rewizji pełne wyniki
kontroli pól i przykłady `Box` wchodzą do [raportu C04](c04/qualification.json).

| Metoda | Urządzenie | Maks. moduł energii netto dla J₁ lub J₂ [J/m²] | Maks. lokalne Δm_z (moduł) dla J₁ | Norma średniej Δm dla J₁ | Maks. norma różnicy wektorów CPU–GPU |
|---|---|---:|---:|---:|---:|
| FDM | CPU | 0 | 3,809 × 10⁻⁷ | 1,451 × 10⁻¹³ | 3,511 × 10⁻¹⁶ |
| FDM | GPU | 0 | 3,809 × 10⁻⁷ | 1,451 × 10⁻¹³ | 3,511 × 10⁻¹⁶ |
| FEM | CPU | 3,291 × 10⁻²¹ | 7,619 × 10⁻⁷ | 1,532 × 10⁻¹³ | 3,450 × 10⁻¹³ |
| FEM | GPU | 0 | 7,619 × 10⁻⁷ | 1,532 × 10⁻¹³ | 3,450 × 10⁻¹³ |

Kolumna CPU–GPU podaje wspólne maksimum dla obu urządzeń danej metody. Dwukrotnie większa odpowiedź węzła powierzchniowego FEM wynika z jego masy skupionej. Przy jednym pryzmacie P1 przez grubość warstwy przypada na ten węzeł połowa masy kolumny.

| Pomiar CPU | Jednorodne 1 nm [GHz] | Mapa biliniowa [GHz] | Mapa schodkowa [GHz] | Maks. względna różnica CPU–GPU |
|---|---:|---:|---:|---:|
| FDM, faza przeciwna | 4,929474 | 0,965310 | 1,230136 | 1,729 × 10⁻¹⁵ |
| FEM, mod po minimalizacji | 1,696505 | 1,692781 | 1,684459 | 8,686 × 10⁻⁸ |

Największa norma różnicy końcowych wektorów magnetyzacji CPU–GPU wyniosła 3,450 × 10⁻¹³ przy progu 10⁻⁸. Dla mapy jednorodnej porównanej z tabelą i stałymi maksimum wyniosło 2,221 × 10⁻¹⁶. Dla profili niejednorodnych odchylenie RMS lokalnej odpowiedzi wynosiło od 8,795 × 10⁻⁵ do 3,136 × 10⁻⁴.

**Kontrola pochodnej energii FEM.** Dla sześciu różnych par współczynników obliczono energię osobno z funkcji kształtu i sprawdzono jej zgodność z operatorem. Pochodną energii w kierunku stycznym porównano z polem. Pierwsze przybliżenie różnicą centralną przy kroku 10⁻⁶ dało błąd 2,81 × 10⁻³⁰ J, powyżej granicy 10⁻³⁰ J. Normalizacja wektorów poprzedza obliczenie różnicy i wnosi błąd zaokrąglenia. Dla kroków h = 10⁻⁴ i h/2 błąd zmalał około czterokrotnie. Ekstrapolacja (4D(h/2) − D(h))/3 usuwa wyraz rzędu h². Przy niezmienionym progu odchylenie wyniosło 1,386 × 10⁻³¹ J. Raport zapisuje oba przybliżenia, ekstrapolację i wartość z pola.

**Powtarzalność.** Dwa uruchomienia tego samego pakietu dały identyczne skróty uporządkowanych próbek. Identyczne bitowo wektory końcowe uzyskano w 17 z 22 prób. Rozbieżności dotyczyły wyłącznie FEM na GPU. Dla każdego z tych przypadków porównano obie serie z tym samym wynikiem CPU. Z nierówności trójkąta wynika górne ograniczenie 6,900 × 10⁻¹³ dla różnicy między przebiegami GPU. Jest to oszacowanie. Maksymalna względna różnica częstotliwości między uruchomieniami wyniosła 0 dla FDM i 1,058 × 10⁻⁷ dla FEM. Przykład dał identyczne wyniki. Pole `repeat_check` w raporcie CLI zawiera dane porównawcze.

Na obu urządzeniach dla zgodnej fazy FDM uzyskano 8,4 GHz. Dla stożka FEM przesunięcia względem mapy stałej wyniosły około 0,22% i 0,71%. Model stożkowy oraz wzorce dwuwarstwowe służą do kontroli numerycznej. Przeniesienie odczytanej serii Py/Ru/Py na inną geometrię w tych testach nie stanowi potwierdzenia materiałowego.

### Odtwarzanie i dane C03

Pakiet i testy pochodzą z czystej rewizji `15bcdaa1daca8451c7be52b375a597111db46562`. Urządzenia użyte do obliczeń to AMD Ryzen Threadripper 3960X 24-Core Processor i NVIDIA GeForce RTX 4080 SUPER, 617.42. Procedura `all` zaliczyła 77 prób w 45 grupach. Dodatkowo dwukrotnie uruchomiono 22 próby dynamiki, 30 pomiarów częstotliwości i przykład 4 × 4. Tabele zawierają drugą serię. W pierwszej serii największa względna różnica częstotliwości CPU–GPU wyniosła 1,729 × 10⁻¹⁵ dla FDM i 3,289 × 10⁻⁸ dla FEM. W próbach CLI sprawdzono FP64 oraz brak przełączenia na inny silnik.

1. W czystym, zarejestrowanym worktree z działającym GPU uruchom `just verify-rkky-c03 <pełny-SHA>` lub `python3 -B scripts/run_rkky_qualification.py --source <pełny-SHA> --suite all`. Narzędzie zapisuje raport w `artifacts/qualification/rkky`. Do diagnostyki służą `--suite operators --case rkky_c03`. Pełny przebieg obejmuje też próby A/B, C01, C02, testy natywne i integracyjne.
2. W zarządzanym kontenerze backendu, w katalogu `/opt/fullmag/source`, wykonaj poniższe polecenia dwukrotnie, zapisując osobno wyniki każdej serii. Potrzebne są moduły Python Fullmag, NumPy, Gmsh oraz binarka z obsługą CUDA i natywnego FEM. W danych użytkowych rozróżniaj `gpu` od etykiety wykonawczej `cuda` w teście Rust FDM.

```bash
export PYTHONPATH=/opt/fullmag/source/packages/fullmag-py/src:/opt/fullmag/package
export OMP_NUM_THREADS=1 FULLMAG_CPU_THREADS=1 RAYON_NUM_THREADS=1 OPENBLAS_NUM_THREADS=1
export CUDA_VISIBLE_DEVICES=0 FULLMAG_REQUIRE_CUDA_TESTS=1
python3 -B docs/validation/rkky/check_cli_c03.py
python3 -B docs/validation/rkky/check_spectrum_c03.py
python3 -B docs/validation/rkky/check_example_c03.py
```

3. [Raport testów natywnych](wyniki-c03.json) zawiera pomiary `C03` z prób składowych, identyfikatory źródeł i bibliotek. [Raport CLI](wyniki-c03-cli.json) zawiera tablice `parity`, `spectrum` i obiekt `example` z wierszy `PARITY_C03`, `SPECTRUM_C03` i `EXAMPLE_C03`. Aby odtworzyć [macierz CSV](Macierz-C03.csv) z dołączonych raportów, uruchom `python3 -B docs/validation/rkky/check_c03.py`. Wykres odtwarza `PYTHONPATH=packages/fullmag-py/src python3 -B docs/validation/rkky/plot_c03.py` z NumPy i Matplotlib. W katalogu raportu polecenie `sha256sum -c SHA256SUMS.txt` sprawdza pakiet.

## Etap C04. Walidacja na odłożonych grubościach

**Werdykt.** Weryfikacja numeryczna przeszła dla FDM i FEM na CPU oraz GPU. Kwalifikacja materiałowa pozostaje otwarta (`not_qualified`). Granice odczytu nie wystarczają do potwierdzenia położenia zera i znaków w całym zakresie niepewności. [Macierz czterech wykonań](c04/matrix.csv) podaje błędy względem doświadczenia obok różnic CPU–GPU. [Wynik oceny](c04/results.json) zawiera przedziały, każdy punkt i powody wstrzymania kwalifikacji. [Raport wykonania](c04/qualification.json) zachowuje surowe energie, składowe wektorów i odpowiedzi na zaburzenia.

### Rozdział danych

C04 sprawdza istniejące prawo `iec_table.v1` z energią powierzchniową −J₁c − J₂c² dla c = m₁·m₂. [Protokół](c04/protocol.json) ustala podział, założenia i progi. Z każdej serii usuwamy **razem** oba wiersze wraz z J₁ i J₂. Interpolujemy liniowo między pozostałymi sąsiadami bez ekstrapolacji. Do [wejścia solvera](c04/training.json) wchodzą tablice kalibracyjne, zadane grubości i pola, symetrie modów i parametry modelu. Odłożone wartości sprzężeń, M i f służą do oceny. To sprawdzian wewnątrz serii, bez niezależnej partii technologicznej. Grubości dobrano na podstawie dostępności obserwacji i zmiany znaku. Test nie jest ślepy.

| Stos i źródło | Kalibracja + kontrola | Odczyt i konwencja |
|---|---|---|
| Co(3)/Ru/Co(7), szkło i Pd, seria C, [Bloemen, 1993](https://pure.tue.nl/ws/files/2850078/399450.pdf#page=123), rys. 4.17, równ. 4.21 | 6 + 2, odłożono 0,87 i 1,02 nm | [Środki trójkątów](c04/co_bloemen.csv) ze skanu. Pominięto niejednoznaczny symbol koło 0,7 nm oraz inne serie. Rzędna to −J, energia zawiera −2Jc, stąd J₁ = 2J. J₂ = 0 jest założeniem modelu i nie jest punktowany. |
| Co(2)/Ru/Co(2), 298 K, [Nunn i in., 2020](https://doi.org/10.1126/sciadv.abd8861), rys. 3A i 3B | 6 + 2, odłożono 0,50 i 0,60 nm | [Czysty Ru, x = 0](c04/co_ru_fig3.csv). Zmiana znaków obu współczynników z konwencji +J₁c + J₂c². Brak podanych przedziałów. Seria nie dostarcza pary rozstrzygniętych przeciwnych znaków. |
| Py(30)/Ru/Py(30), temperatura pokojowa, [Belmeguenai i in., 2007](https://doi.org/10.1103/PhysRevB.76.104414), rys. 1b | 25 + 2, odłożono 0,49 i 1,48 nm | [Tabela C](ru-py-2007.json) zawiera współczynniki wyznaczone z dopasowania. [Pętla z rys. 1a](c04/fig1a_easy_axis.csv) i [VNA-FMR z rys. 2b](c04/fig2b_vna_fmr.csv) sprawdzają odpowiedź przy tych samych dwóch grubościach. |

Grubości w nazwach stosów podano w nm. Nie przenosimy dopasowania pomiędzy stosami. Dla skanu przyjęto po ±0,05 nm i ±0,05 mJ/m² dla J₁, co odpowiada około 20 pikselom przeliczonego obrazu. Dla Py zachowano dostępne słupki z tabeli i ±0,005 nm zaokrąglenia grubości. Brak słupka oznacza brak informacji. Przedziały odczytu nie stanowią przedziałów ufności pomiaru.

### Znak, amplituda i przejście przez zero

[Obliczenia kontrolne](c04/calibration.py) zmieniają położenia obu węzłów i zapytania w granicach odczytu oraz skrajne wartości współczynników. Dla zera zmieniają oba końce odcinka niezależnie. Gdy możliwa jest zamiana kolejności węzłów i zapytania lub brakuje granic, przedział prognozy jest nieznany. Znak jest rozstrzygnięty tylko dla przedziału w całości po jednej stronie zera.

| Stos | Ru [nm] | J₁ prognoza / odczyt [mJ/m²] | J₂ prognoza / odczyt [mJ/m²] |
|---|---:|---:|---:|
| Co(3, 7) | 0,87 | −0,1842 / −0,450 | — |
| Co(3, 7) | 1,02 | +0,1386 / +0,400 | — |
| Co(2, 2) | 0,50 | −2,280 / −1,750 | −0,056 / −0,090 |
| Co(2, 2) | 0,60 | −1,440 / −0,550 | −0,048 / −0,070 |
| Py(30, 30) | 0,49 | −0,283 / −0,377 | −0,450 / −0,513 |
| Py(30, 30) | 1,48 | −0,1072 / −0,113 | −0,0228 / −0,026 |

Dla **5 z 10** współczynników granice obserwacji pozwalają ocenić znak. Wszystkie pięć nominalnych prognoz ma właściwy znak. Po uwzględnieniu również granic prognozy zgodność da się potwierdzić dla **3 z 10** współczynników. W pięciu przypadkach brakuje granic odczytu. Dla J₂ w Py przy 0,49 nm odczyt −0,513 mJ/m² leży poza przedziałem prognozy od −0,47633 do −0,425 mJ/m². Bez granic obserwacji nie da się rozstrzygnąć, czy przedziały są rozłączne. Pięć dostępnych par przedziałów amplitud ma część wspólną. Samo nakładanie się przedziałów nie gwarantuje dobrej amplitudy. Na przykład dla Co(2, 2) przy 0,60 nm różnica J₁ wynosi 0,890 mJ/m².

W serii Co(3, 7) odcinek kalibracyjny 0,57–1,16 nm daje **d₀ = 0,95559 nm** w przedziale odłożonych punktów 0,87–1,02 nm. Obwiednia zera 0,88236–1,02882 nm wystaje poza ten przedział. Obie prognozy J₁ dla tego bloku dopuszczają oba znaki. Potrzeba dokładniejszej serii z niepewnościami grubości, J₁, J₂ i odpowiedzi dla tego samego stosu.

### Pętla i mody Py/Ru/Py

W obydwu warstwach Py używamy grubości 30 nm, $M_s=800$ kA/m i $A=13$ pJ/m.
Z [publikacji Belmeguenai i in.](https://epub.uni-regensburg.de/14927/1/Belmeguenai-PRB07.pdf#page=6)
przyjmujemy dla Py $\gamma/(2\pi)=29{,}5$ GHz/T. Pole anizotropii 5 Oe
odpowiada opisowi rys. 2b. To jawne założenia dla serii. Parametr
$\mu_0 M_\mathrm{eff}$ podany dla osobnego przykładu z rys. 5 nie zastępuje
$\mu_0 M_s$ w tym doświadczeniu numerycznym. Punkty z rys. 1b są wynikami
dopasowania. Brak niezależnych błędów pomiaru ogranicza siłę wniosku.

**Statyka.** Dla Ru 0,49 nm przykładamy pole wzdłuż osi łatwej. Zaczynamy
od +4000 Oe, schodzimy do −4000 Oe i wracamy. Poza pierwszym punktem wykorzystujemy
pełny wektor poprzedniej relaksacji. Po obrocie dolnej warstwy o 0,01 rad
przenosimy kąty na siatkę o 16 przedziałach na warstwę. Na tej siatce
szukamy malejącego energetycznie kroku Newtona z ograniczeniem 0,35 rad.
Do stanu wejściowego na pełnej siatce dodajemy interpolowane **przyrosty**
kątów. W ten sposób zachowujemy szczegóły profilu pominięte przez rzadszą
siatkę. Przybliżenie korzysta z tego samego prawa po usunięciu danych
walidacyjnych. Pomaga przejść przez utratę stabilności przy nasyceniu
i powolny wspólny obrót przy małym polu. Właściwą relaksację PG-BB
wykonuje Fullmag. W raporcie rozdzielamy magnetyzację przed i po korekcji.
Jest to kontynuacja równowag w modelu płaskim. Nie wyznacza czasu
przełączenia ani jednoznacznego przebiegu nukleacji w próbce rzeczywistej.
W obliczeniu występują wszystkie
42 współrzędne pola z [rys. 1a](c04/fig1a_easy_axis.csv) i punkty kontrolne
w zerze oraz na krańcach. Każdą gałąź porównujemy wyłącznie z odpowiadającymi
jej odczytami. Dla jednorodnej bocznie warstwy o magnetyzacji płaskiej
pole odmagnesowania w modelu nieskończonego filmu jest równe zeru.

Po relaksacji niezależnie od solvera odtwarzamy pochodną energii po kącie
każdej płaszczyzny. Sprawdzamy dodatnią określoność trójdiagonalnego hesjanu
kątowego przez rozkład $LDL^\mathsf{T}$. Para o różnicy kątów $\delta$
wnosi do krzywizny $J_1\cos\delta+2J_2\cos(2\delta)$.
Pomiędzy kolejnymi płaszczyznami tego samego ferromagnetyka stosujemy
$J_1=2A/\Delta z$ oraz $J_2=0$. Na brzegach obszaru P1 używamy połowy
masy wewnętrznej. Ten test wykrywa niestabilny wspólny obrót, choć moment
siły może być zerowy. Sprawdza zaburzenia kątowe w płaszczyźnie, przy
jednorodności w XY. Nie rozstrzyga o stabilności względem ścian domenowych.

**Dynamika.** Dla Ru 1,48 nm wzbudzamy najniższy profil o zadanej symetrii
zaburzeniem $10^{-5}$ w kierunku poprzecznym. Rozwiązujemy równanie
różnicowe od swobodnego brzegu do powierzchni IEC. Dla modu optycznego
sprzężenie na tej powierzchni zmienia profil wraz z głębokością.
Składowa rozmagnesowania $H_z=-M_s m_z$ jest dokładna dla
$k_{xy}=0$ w nieskończonym filmie. Wprowadzamy ją przez równoważny
lokalny człon łatwej płaszczyzny. Pole anizotropii osi łatwej
wchodzi do podłużnego pola liniowego.

Fullmag wykonuje całkowanie LLG metodą RK4 bez tłumienia.
Na obu urządzeniach i w obu metodach przyjmujemy $T=16$ ps
i $N=\max(128,2N_z^2)$ kroków na okno. Dla $N_z=32$ daje to
2048 kroków po 7,8125 fs. Wybór uwzględnia ograniczenie stabilności wymiany
w planerze FEM. Z amplitud $y$
otrzymanych przez zgodną lub przeciwną kombinację średnich warstwowych
dla chwil $0,T,2T$ obliczamy
$f=\arccos[y(T)/y(0)]/(2\pi T)$ i sprawdzamy
$y(2T)/y(0)=2[y(T)/y(0)]^2-1$. Oba końce obliczamy od tego samego
stanu początkowego. Niezależna kontrola wykorzystuje iloraz Rayleigha
macierzy wymiany i residuum wektora własnego na wszystkich poziomach.
Dodatkową kontrolą jest rozwiązanie ciągłe dla symetrycznej pary warstw.
Dla $J=J_1+2J_2<0$ i współrzędnej $z$ od powierzchni swobodnej do złącza
profil optyczny $u=\cosh(\kappa z)$ spełnia $Au'(t)+Ju(t)=0$.
Rozwiązujemy $x\tanh x=-Jt/A$, gdzie $x=\kappa t$. Przesunięcie pola
w teslach wynosi $-2A\kappa^2/M_s$. Dla pierwszego pola gałęzi optycznej
wymagamy malejącego błędu względem tej granicy dla 4, 8, 16 i 32 przedziałów.

Okno rozróżnienia częstotliwości kończy się przy $1/(2T)$. Ten pomiar
stosuje się do wyizolowanego modu w stabilnym stanie równoległym.
Pełne widmo, tłumienie, mody stanu skantowanego, niejednorodność boczna
i oddziaływanie brzegów skończonej próbki wymagają odrębnych obliczeń.

**Kryteria oceny.** [Protokół v2](c04/protocol.json) zamraża SHA-256 źródeł,
parametry i progi. Punkty odległe o mniej niż 0,005 nm nie mogą trafić
do różnych części podziału. Skrypt odrzuca m.in. obce wersje wejść, niepełne
serie, podwójnie policzony proces potomny i niespójny zapis urządzenia.
Pełna próba obejmuje także uruchomienia obu publicznych przykładów
z bryłami `Box` przez [CLI](check_cli_box.py). Zmieniamy wyłącznie wybór
silnika i urządzenia. Skrypt sprawdza typ modelu Ru, 1000 kroków RK4,
czas końcowy 10 ps, zgodność stanu początkowego i końcową różnicę
wektorów CPU–GPU do $10^{-8}$.

Dla wszystkich czterech kątów każdej grubości sprawdza wykonanie i odzysk
współczynników. W FDM CUDA weryfikuje miejsce przechowywania danych
i transfery wielowarstwowe. W FEM CUDA sprawdza natywne maski operatorów
i liczniki. Zerowa liczba kroków jest dopuszczalna tylko dla potwierdzonego
stanu początkowego spełniającego warunek zatrzymania.

Próg średniego błędu bezwzględnego odczytu wynosi 0,006 dla M/Mₛ i 0,09 GHz
osobno dla każdej gałęzi rezonansu. Wartości odpowiadają pionowym granicom
odczytu. Skrypt zachowuje także niepewność osi pola, lecz nie dopasowuje
przesunięcia pola. Te granice służą do wykrywania rozbieżności z rysunkiem.
Kwalifikacja materiałowa dodatkowo wymaga niezależnych niepewności
pomiarowych, potwierdzonych znaków, zgodnych amplitud i obwiedni miejsca
zerowego wewnątrz odłożonego przedziału. Opcja `--require-material`
zwraca kod błędu, jeżeli choć jedno z kryteriów materiałowych nie jest
spełnione. Błąd numeryczny lub błędny raport przerywa ocenę w obu trybach.

### Wynik obliczeń

[Rewizja źródeł i pakietu natywnego `ffe11edbfbdff3271e1a201092e35a15c0f51bae`](https://github.com/MateuszZelent/fullmag/commit/ffe11edbfbdff3271e1a201092e35a15c0f51bae)
przeszła **98 testów w 54 grupach**. Dwa testy CLI liczymy po jednym razie
niezależnie od liczby uruchomień w macierzy. Każda z czterech prób C04
zawiera 70 rekordów FP64. Grupa publicznego CLI C03 obejmuje 22 przypadki.
Sprzęt użyty do obliczeń to AMD Ryzen Threadripper 3960X 24-Core Processor i NVIDIA GeForce RTX 4080 SUPER, 617.42.
W ośmiu uruchomieniach testu obu przykładów z bryłami `Box`
największa norma różnicy końcowych wektorów CPU–GPU wyniosła
8,758·10⁻¹⁵.
Metadane wykonania dla obu ścieżek GPU potwierdzają pracę bez przełączenia
solverów na CPU.

**Zgodność energii.** W C03 całkujemy zapisane pola `eden_ex` i `eden_total`
po dwóch warstwach. Na każdą metodę i urządzenie przypada siedem układów
z dwoma polami. Wśród 56 porównań z odpowiednią kolumną tabeli największa
różnica wyniosła 6,019·10⁻³⁶ J. Próg 1,000·10⁻³¹ J
jest równy $10^{-12}$ skali $10^{-3}$ J/m² pomnożonej przez pole złącza
$10^{-16}$ m². Skala pozostaje dodatnia także przy znoszeniu się wkładów.
Wartości dla każdej próby zapisano w wierszach `C03 density` raportu.

![Odłożone sprzężenie Co, dwie gałęzie pętli Py i częstości modów](c04/comparison.png)

Pierwszy wykres pokazuje obwiednię położenia zera. Środkowy porównuje
obie gałęzie z obserwacjami z rys. 1a. Prawy zestawia odczyty z rys. 2b
z częstościami zmierzonymi w dynamice FDM CPU.

| Metoda | Urządzenie | Maks. błąd odzyskania J [J/m²] | Mᵣ/Mₛ przy zejściu z +H | MAE M/Mₛ | MAE akustyczny [GHz] | MAE optyczny [GHz] |
|---|---|---:|---:|---:|---:|---:|
| FDM | CPU | 4,228·10⁻¹⁸ | -2,733·10⁻¹¹ | 0,06781 | 0,03837 | 0,16587 |
| FDM | GPU | 4,228·10⁻¹⁸ | -2,729·10⁻¹¹ | 0,06781 | 0,03837 | 0,16587 |
| FEM | CPU | 4,174·10⁻¹⁸ | -2,745·10⁻¹¹ | 0,06724 | 0,03837 | 0,15751 |
| FEM | GPU | 4,283·10⁻¹⁸ | -2,745·10⁻¹¹ | 0,06724 | 0,03837 | 0,15751 |

**Co mierzymy w zerze pola.** W kolumnie Mᵣ/Mₛ podajemy rzut średniej
magnetyzacji na kierunek pola $x$. W obu kierunkach przemiatania jest on
bliski zeru. W ośmiu stanach przy $H=0$ wartość bezwzględna składowej
poprzecznej $|M_y|/M_s$ wynosi od 0,58085 do 0,58093. Znak jest dodatni
przy zmniejszaniu pola i ujemny przy jego zwiększaniu. Wynik można odtworzyć
z połowy sumy składowych wektorów `equilibrium.mean_a` i `equilibrium.mean_b`.
Osobna próba dwóch makrospinów w `table.rs` mierzy **moduł** wypadkowej
bez anizotropii i bez historii przemiatania, o wartości około 0,562385.
Porównanie tego modułu z podłużną remanencją pętli prowadziłoby
do błędnego wniosku o zgodności z doświadczeniem.

MAE oznacza średni błąd bezwzględny względem 42 odczytów M/Mₛ
i czterech częstości każdej gałęzi. Wartości obejmują wpływ modelu fizycznego,
dyskretyzacji i odczytu. We wszystkich czterech przebiegach błąd pętli przekracza 0,006, a błąd
gałęzi optycznej przekracza 0,09 GHz. Gałąź akustyczna spełnia próg.
Dla tych danych ocena materiałowa pozostaje ujemna. Kolejna tabela porównuje
wyłącznie wyniki numeryczne.

| Metoda | Maks. różnica wektorów warstw CPU–GPU | Maks. różnica względna częstości | Maks. niezależne residuum [A/m] | Najmniejszy współczynnik diagonalny D [J/m²] |
|---|---:|---:|---:|---:|
| FDM | 3,775·10⁻⁶ | 3,693·10⁻¹³ | 0,249886 | 3,475·10⁻⁷ |
| FEM | 3,803·10⁻⁸ | 4,219·10⁻¹⁵ | 0,248344 | 3,581·10⁻⁷ |

**Progi numeryczne.** Przy wcześniejszym warunku zakończenia relaksacji
1 A/m [próba wstępna](https://github.com/MateuszZelent/fullmag/commit/c067c5632fc7766d94831b0dd7e58b498d21faf4)
dała różnicę wektorów warstw FDM CPU–GPU $1{,}748\cdot10^{-5}$ na gałęzi
rosnącej przy $-8{,}1$ Oe. W całej serii końcowej, łącznie z zagęszczaniem
siatki, wymagamy momentu najwyżej 0,25 A/m. Na każdej siatce sprawdzamy
różnice CPU–GPU wektorów poniżej $10^{-5}$ i względne różnice częstości
poniżej $10^{-10}$. Dla kątowych prób IEC maksymalny błąd znormalizowany
względem wzorca ma nie przekraczać $10^{-10}$. Dla pętli na 32 przedziałach
w każdej warstwie porównujemy średnią (do 0,002) oraz maksimum różnic
FDM–FEM (poniżej 0,003) w tych samych punktach obu gałęzi. Dla modów
optycznych na tej siatce wymagamy różnicy poniżej 0,02 GHz.

| Urządzenie | Maks. różnica M/Mₛ FDM–FEM | Maks. różnica częstości optycznej FDM–FEM [GHz] |
|---|---:|---:|
| CPU | 0,00243262 | 0,01085732 |
| GPU | 0,00243292 | 0,01085732 |

**Wpływ podziału w z.** Na podstawowej siatce obie warstwy mają po 32
przedziały. Średnia różnica M/Mₛ pomiędzy FDM i FEM liczona dla tych samych
42 odczytów wynosi 0,001051 na CPU i 0,001051 na GPU.
Dla pierwszego pola gałęzi optycznej ciągły model filmu daje 3,609915 GHz.
Przy 32 przedziałach błąd względny na CPU wynosi 0,3028% dla FDM i 0,0020% dla FEM.
Poniżej podajemy niezależne serie zagęszczania na CPU. Kreska oznacza brak
próby dynamicznej dla 64 przedziałów.

| Przedziały na warstwę | FDM M/Mₛ przy 300 Oe | FEM M/Mₛ przy 300 Oe | FDM optyczny [GHz] | FEM optyczny [GHz] |
|---:|---:|---:|---:|---:|
| 4 | 0,818502 | 0,836206 | 3,686839 | 3,614537 |
| 8 | 0,827884 | 0,837251 | 3,651277 | 3,611078 |
| 16 | 0,832709 | 0,837513 | 3,631373 | 3,610206 |
| 32 | 0,835147 | 0,837579 | 3,620845 | 3,609988 |
| 64 | 0,836372 | 0,837595 | — | — |

Wyniki odnoszą się do konkretnego podziału tej serii i modelu filmu.
Nie stanowią kwalifikacji parametrów nowej próbki ani wydania całego modułu MTJ.
Pełna lista przyczyn decyzji materiałowej jest w polu
`material_blockers` w [raporcie](c04/results.json).

**Próby negatywne.** W [13 testach](c04/test_review_mutations.py) odtwarzamy
sześć klas błędów opisanych w przeglądzie. Każdy test musi wychwycić
zamierzoną niespójność. Stosujemy kopie danych, zapisanych wyników i osobne
wywołania funkcji oceniających. Próby M2 sprawdzają wrażliwość równania
na brak czynnika dwa przy $J_2$ przez podstawienie $J_2/2$ do niezależnego
wzorca dla już zmierzonego stanu. Kod solvera pozostaje niezmieniony.

| Identyfikatory | Sprawdzona reakcja |
|---|---|
| M1a, M1b | Odrzucono błędny znak członu z J₂ w energii i zmianę znaku J₂ w danych Co. |
| M2a, M2b | Zmiana sztywności naruszyła równanie profilu własnego i warunek równowagi obrotowej. |
| M3, M4a, M4b | Wykryto podwójne pole powierzchni, niezgodną jednostkę i przemnożenie energii przez 1000. |
| M5a, M5b, M5c | Wykryto brak FEM CUDA, przejście na CPU, błędne etykiety wykonania w 24 wierszach i brak skrótów bibliotek. |
| M6a, M6b, M6c | Wykryto domieszkę 0,49 nm, sąsiada 0,4901 nm i zmiany w odłożonych danych J₁ oraz FMR. |

### Odtwarzanie C04

W katalogu głównym zarejestrowanego worktree z gotowym backendem Docker DEV oraz wymaganą kartą CUDA uruchom poniższe polecenia. Podaj pełny identyfikator czystej rewizji. Tryb `snapshot` i wybór pojedynczego przypadku służą wyłącznie do diagnozy.

```bash
D=docs/validation/rkky/c04
python3 -B "$D/calibration.py"
just verify-rkky-c04 "$(git rev-parse HEAD)"
python3 -B -m unittest discover -s "$D"
```

Odpowiednikiem receptury bez `just` jest `python3 -B scripts/run_rkky_qualification.py --source "$(git rev-parse HEAD)" --suite all`. Świeży raport trafia do `artifacts/qualification/rkky/all-*.json`, ocena i CSV do sąsiedniego katalogu o rozszerzeniu `.c04`. Aby sprawdzić zapisane wyniki bez GPU i sieci, użyj biblioteki standardowej Pythona i pustego katalogu roboczego.

```bash
D=docs/validation/rkky/c04
OUT=$(mktemp -d)
python3 -B "$D/assess.py" "$D/qualification.json" --out "$OUT"
cmp "$D/results.json" "$OUT/results.json"
cmp "$D/matrix.csv" "$OUT/matrix.csv"
(cd "$D/.." && sha256sum --quiet -c SHA256SUMS.txt)
```

Dla tego zbioru polecenie `python3 -B "$D/assess.py" "$D/qualification.json" --out "$OUT" --require-material`
zwraca kod 1. Przyczyny można sprawdzić w polu `material_blockers`.

Skrypt [plot.py](c04/plot.py) wymaga Matplotlib. Weryfikacja odczytów jest opcjonalna i niezależna od uruchomienia solverów. [bloemen.py](c04/bloemen.py) z `--pdf plik.pdf --crop wykres.png` odtwarza wycinek skanu przez pypdfium2. Współrzędne trójkątów wskazano ręcznie. [digitize.py](c04/digitize.py) z `--check` sprawdza serię Co(2, 2), a [extract_c04.py](c04/extract_c04.py) z `--pdf plik.pdf` odtwarza dwa pliki CSV z [pracy o Py](https://epub.uni-regensburg.de/14927/1/Belmeguenai-PRB07.pdf). Oba skrypty korzystają z pypdf. Skrypty sprawdzają SHA-256 źródłowych PDF. Odtwarzanie wejścia `calibration.py --write` jest potrzebne wyłącznie po świadomej zmianie protokołu lub danych kalibracyjnych.

## C04 w trzech wymiarach

[Raport](c04_3d/README.md) i [protokół](c04_3d/Metoda.md) dotyczą
skończonego układu Py (30 nm) / Ru (1,48 nm) / Py (30 nm) z podstawą
20 × 20 nm². Badamy uskok o wysokości 1 nm i powierzchni 10 × 10 nm²,
wspólny dla obu warstw. Pionowy odstęp oraz J₁ i J₂ pozostają stałe.
Zmiana pola pochodzi z geometrii. Pole odmagnesowania obliczamy
splotem 3D w FDM i z równania Poissona na wspólnej domenie w FEM.
Dla stanów początkowych o kątach 73,74° i 106,26° śledzimy średnie
obu warstw oraz energię w ruchu LLG.

W [pełnej próbie](c04_3d/qualification.json) wykonaliśmy po 26 symulacji
FDM i po 36 FEM na CPU i GPU. Wszystkie cztery ścieżki spełniły
[progi numeryczne](c04_3d/results.json). Niezależna całka dała
zmianę efektywnego sprzężenia magnetostatycznego +3,8426 µJ/m².
Na gęstej siatce FDM wynik wyniósł +3,8426 µJ/m², a w FEM +4,1968 µJ/m².
[Poprawka tensora Newella](c04_3d/Newell.md) usuwa zbyt wczesne przejście
na pole dipolowe w otwartej trójwymiarowej siatce anizotropowej.
[Macierz](c04_3d/matrix.csv) rozdziela parytet urządzeń, błąd względem
całki, wpływ podziału, kroku czasu i rozmiaru domeny powietrza.

Jest to krótka próba ewolucji ze stanów wychylonych. Uskok utworzono
w planie testowym. Pozostają otwarte walidacja na zmierzonej topografii,
pełne widmo dynamiki i niezależna kwalifikacja materiałowa. Liczby testów
w rozdziale o przeglądzie odnoszą się do wcześniejszego raportu.

## Weryfikacja uwag z przeglądu RKKY

Punktem odniesienia jest [wersja po C04](https://github.com/MateuszZelent/fullmag/tree/2806259c827461ba869602ca4b2ad1c5158c87f2).
Na tej wersji z dopasowaną biblioteką natywną odtworzyliśmy błąd testu
`fem_mtj_interfaces_variational_fd_test`. PG-BB na CPU zwrócił
$5{,}406609\cdot 10^{-19}$ J, a na CUDA $8{,}048996\cdot 10^{-19}$ J.
Samo odtworzenie limitu obrotu z CPU zmniejszyło różnicę do
$6{,}227166\cdot 10^{-20}$ J. W trybie skupionej masy prawa strona układu
prekondycjonera również wymagała mnożenia przez węzłowe $M_s V$.
Wariant z macierzą spójną zachowuje działanie pełnej macierzy.
Test porównuje wynik obu implementacji przy oryginalnej tolerancji.
Przy rekonfiguracji NCG sama korekta bilansu energii również nie wystarczała.
Poprzedni kierunek sprzężony odpowiadał innym współczynnikom. W drugim
kroku tego samego obiektu różnica energii wynosiła
$1{,}601226\cdot10^{-19}$ J. Aktualizacja interfejsu po zatwierdzeniu nowych
parametrów unieważnia historię, zachowując magnetyzację.
[Zapis diagnostyczny](review-baseline.json) rozdziela pierwotną próbę
z czystej rewizji i dwie pośrednie wersje robocze. Ostateczny test
wariacyjny jest w [raporcie kwalifikacji](c04/qualification.json).

**Znoszenie pola IEC w FDM.** Przy $J_1=-J_2=0{,}2$ mJ/m² i kącie
$60^\circ$ pochodna $J_1+2J_2c$ powinna zniknąć. W teście $c$ jest jednak
najbliższą liczbą FP64 powyżej $1/2$. Przy $M_s=10^6$ A/m i $t=4$ nm
oddzielne zaokrąglenia mnożenia i dodawania dały
$-1{,}078476\cdot10^{-11}$ A/m. Jedno zaokrąglenie FMA dało
$-8{,}834874\cdot10^{-12}$ A/m, zgodnie z niezależnym obliczeniem
$-2J_1(c-1/2)/(\mu_0 M_s t)$. Dla iloczynu skalarnego i pochodnej
FDM stosuje tę samą kolejność działań na CPU i CUDA. Test obejmuje
$1/2$ i sąsiednie liczby FP64. Kontrola sumy pól zachowuje próg
64 epsilonów maszynowych pomnożonych przez skalę składników.

[Mapa zweryfikowanych źródeł](review-source-map.json) obejmuje bieżące
deklaracje, kod numeryczny, warstwę aplikacji i testy. Dawne
[odsyłacze do kodu](../Fullmag-RKKY.source-map.json) wskazują stan z dnia
przygotowania planu. Służą do odtworzenia tamtego audytu.

| Uwaga | Rozstrzygnięcie i zakres |
|---|---|
| P1-01 | Raport dla nazwanej rewizji wymaga czystego drzewa, zgodności pakietu z Git i odcisku źródeł. Próbne uruchomienia `snapshot` pozostają diagnostyczne. |
| P1-02 | C04 mierzy ewolucję LLG dla profilu wgłębnego. Osobno sprawdza dyskretny wektor własny, częstość, drugie okno czasowe i wpływ podziału w z. |
| P1-03 | Relaksacja przechodzi przez oba kierunki pola z pełną historią, zaburzeniem symetrii i kontrolą dodatniej krzywizny także w zerze. |
| P1-04 | Ocena oblicza oddzielne wyniki numeryczne i materiałowe. Zmiana danych wejściowych wymaga aktualizacji protokołu. |
| P1-05 | `CpuNativeHpc` odrzuca wielowarstwową mechanikę z nieobsłużonymi interfejsami. Referencyjna ścieżka CPU nadal wykonuje IEC. |
| P1-06 | Przy odejmowaniu przesuniętych współrzędnych na osi $z$ planer uwzględnia błąd zaokrąglenia na końcach serii. Grubości spoza zakresu, przekraczające tę granicę, są odrzucane. |
| P1-07 | Testy Gmsh obejmują certyfikat v3 dla `Box` z przekładką i regresję `Cone`. Jakość siatki otoczenia powietrznego nadal podlega kontroli. |
| P1-08 | Oba edytory tworzą powierzchnie magnetyczne i poprawną wersję wiązania RKKY. Zmiana typu podmienia kompletny wariant parametrów. Stare rekordy zachowują swój format. |
| P2-01 | NCG CUDA uwzględnia wariacyjny wkład MTJ, zmianę sygnatury interfejsów oraz niedozwolone momenty siły. Test natywny zmienia parametry na tym samym obiekcie. |
| P2-02 | Potwierdzono rozrzut $A_a/V_a$ na Tet4. Poniżej podajemy kryterium całkowe i ograniczenie użycia wyników punktowych. |
| P2-03 | Wspólna konwencja włącza IEC do `e_ex` i jednokrotnie do `e_total`. Pola `eden_ex` i `eden_total` dzielą energię powierzchniową po połowie między ślady, z wagami powierzchni i objętości. Dotyczy IEC. Inne człony MTJ mają własne kontrakty. |
| P2-04 | Przyjęto parametr żyromagnetyczny Py z publikacji, z zastrzeżeniem omówionym w C04. |
| P2-05 | Skala automatycznego pola uwzględnia $\lvert J_1\rvert+2\lvert J_2\rvert$ także dla stałego sprzężenia, w planerze i API. |
| P2-06 | Przedział uwzględnia niepewność grubości węzłów i zapytania. C03 publikuje obwiednię i informację o przycięciu do dziedziny. |
| P2-07 | FDM całkuje dokładnie mapy stałe kawałkami. Planer blokuje przewodzącą przekładkę w nieobsługiwanej części domeny transportu tunelowego. Oddzielny solver transportu spinowego zachowuje swój zakres. |
| P2-08 | Test C03 kontroluje znak lokalnej odpowiedzi na krótki krok LLG. C04 zachowuje informacje o faktycznej realizacji GPU również dla poszczególnych kątów. |
| P2-09 | Rozdzielono znak nominalny, znaki rozstrzygnięte po obu stronach, pokrycie punktu i przecięcie przedziałów. Obowiązuje odstęp kalibracji od odłożonego bloku. |
| P2-10 | Liczymy końcowe podsumowanie zewnętrznego testu Rust i sprawdzamy błędy podprocesu. Historyczne 81 obejmowało jeden powtórzony test, czyli 80 różnych testów, w tym 4 C04. W Pythonie pełny rekord tworzy `to_coupling()`. Zachowano dotychczasowe `to_ir()` ze względu na zgodność. |
| P3-01 | Obowiązkowy runtime, zapis stałej przekładki B i odczyt lokalnego $M_s$ w jądrze IEC są jawne. Bufor materiału jest typu FP64 również przy spinach FP32. Nie rozszerza to kwalifikacji przestrzennych materiałów na FP32. |

**Regresja pojedynczego filmu.** Na rewizji `3255d1eb48` odtworzyliśmy
w przykładzie µMAG SP4 błąd kwalifikowania pojedynczego `Box` jako stosu
warstw. Powodowało to odrzucenie lokalnych rozmiarów elementów. Jedna
bryła ponownie korzysta z siatkowania cienkiego filmu. Sprawdziliśmy
bryłę w położeniu wyjściowym i po przesunięciu, a także eksport
`relax_projected_gradient_bb.py` w oddzielnym katalogu bez zapisanej siatki.
Przeszło 65 testów Pythona dla RKKY, Box i Cone. Po poprawce powtórzono
całą serię 98 testów z nowym pakietem. Macierz CSV jest identyczna bajt
w bajt z wynikiem z rewizji `3e016c3194`. Zgodne są też cztery zestawy
wskaźników w polu `lanes` i wyniki porównań w polu `parity`.
W oddzielnym zestawie siatkowania
przeszło 359 testów. Jeden test złożonej powierzchni STL jest w repozytorium
oznaczony jako pomijany ze względu na problem triangulacji w Gmsh.

**Zakres kontroli interfejsu P1-08.** Dwa testy API potwierdziły wymianę
wariantu parametrów i usunięcie pominiętych pól opcjonalnych.
Kod interfejsu i API sprawdzono na rewizji `3e016c3194`. Oba fragmenty
pozostały bez zmian do końca kwalifikacji. W Chromium
z symulowanym API sprawdziliśmy jedno żądanie utworzenia sprzężenia z parą
magnetycznych powierzchni `auto_facing`, powiązaniem `constant_iec.v1`
oraz $J_2=0$. Lista i edytor zmieściły się w panelach o szerokości 280
i 440 px w obu motywach. Sprawdzenie Object i Airbox przeszło dwukrotnie
przy dwóch częstotliwościach w danych testowych i czasie na start do 180 s.
Dla 20 interakcji panel wysłał 12 żądań PATCH.

W pierwotnej próbie z jedną częstotliwością stopka wygenerowała dwa klucze
Reacta `12.500 GHz` dla punktu i zakresu, co wywołało pętlę aktualizacji.
Dodatkowe próby z działającym API na rewizji `4886c8f336` nie przeszły
w całości. Zapis i odtworzenie obiektu zwróciły HTTP 200 z zachowaniem
fokusu i przewinięcia. Test ACK odrzucił dodatkowe żądania modyfikujące
stan, a próba Airbox przekroczyła limit 120 s przy symulowanym ładowaniu
wskaźnika jakości. Próby interfejsu są poza liczbą 98 testów numerycznych.

**Siatki Tet4.** Dla sześcianu podzielonego na sześć czworościanów Kuhna
test `tet4_kuhn_trace_conserves_both_halves_despite_unequal_nodal_loads`
wyznacza $(A_a/V_a)h$ od $4/3$ do $4$. Obie całki objętościowe odtwarzają
po połowie energię powierzchni. Nierówność jest konsekwencją dyskretnego
rzutowania obciążenia brzegowego na skupioną masę. Ujednolicenie współczynników
węzłowych zmieniłoby pochodną energii. Dlatego nie wprowadziliśmy ogólnego
zakazu Tet4. Dla gładkiej warstwy porównujemy całki i zbieżność po zagęszczeniu.
Gdy istotne jest lokalne maksimum momentu, należy sprawdzić wrażliwość na
triangulację i porównać wynik z siatką warstwową. Próby C04 używają Prism6.

**Pozostałe uwagi P3.** W C03 próbki są indeksowane względem kolejności
węzłów ściany minus. Dopasowanie permutuje węzły po drugiej stronie.
Powtórne przestawienie sześciu próbek zmieniałoby całkę. W sprawdzonej wersji
`referencje.py` ma końce wierszy LF. W solverze modalnym FEM pozostawiliśmy
`interactions_extension->iec_pairs`. Standardowy planer Rust przekazuje
pusty wektor dawnych par węzłowych, a IEC liczy po ścianach. Osobny test
natywny [operatora A_qq](https://github.com/MateuszZelent/fullmag/blob/ffe11edbfbdff3271e1a201092e35a15c0f51bae/backends/fem/tests/frequency_domain/poisson_airbox_shared_domain_test.cpp#L5427)
ustawia parę przez starsze rozszerzenie i sprawdza zanikanie wkładu dla modu
akustycznego oraz $4 A (J_1+2J_2)$ dla optycznego. Usunięcie tej ścieżki
naruszyłoby istniejący kontrakt. Na rewizji kwalifikacji wykonaliśmy cały
test `poisson_airbox_shared_domain_test.cpp` z włączonym MFEM. Zakończył
się kodem 0.
