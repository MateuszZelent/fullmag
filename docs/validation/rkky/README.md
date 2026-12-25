# Fullmag • RKKY • pakiet weryfikacyjny

**Stan na 25 grudnia 2026 r.** Dokumentacja i wzorce dla rewizji `63a6e201ceef94d136b14bcde331691c1bfe5803`. Raport PDF można czytać samodzielnie.

## Od czego zacząć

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
