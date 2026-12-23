# Walidacja ilościowa ruchu skyrmionu w FeGe

## Cel i kryteria przed nowymi obliczeniami

[Song i in., 2024](https://doi.org/10.1038/s41467-024-49976-6), [suplement](https://pmc.ncbi.nlm.nih.gov/articles/PMC11224351/). Sprawdzić przyczyny rozbieżności z [pierwszą serią](2026-12-23-skyrmion-fege.md). Baza `4fbdcd791943ca561ca65bcae2b906cb4727afb7`. Archiwum wejściowe `results/skyrmion-fege-20261223`, identyfikatory i sumy raportów w `public_docs/site/_static/tutorials/skyrmion-fege/runs.json`.

1. Rozdzielić doświadczenie (rys. 2, głównie 234 mT, 95 K, prędkość z wielu impulsów) od symulacji autorów (rys. 3, 150 mT, defekty). Odczytać pełny artykuł, załączniki oraz dostępne dane, w tym definicję prądu, odległości i czasu. Przed porównaniem liczbowym ustalić jednostki, znak, niepewność odczytu i zakres aproksymacji.
2. Prześledzić Python → IR → plan → C ABI → CUDA FP64. Sprawdzić pole B i H, współczynniki momentu, periodyczność, pole i energię wymiany oraz objętościowego DMI. Zweryfikować niezależnie na zapisanych polach położenie, bilans ruchu i stan równowagi. Potwierdzony błąd solvera wymaga noty i testu odtwarzającego przed poprawką.
3. Uruchomić kontrolowane warianty na zarządzanym GPU. Zachować identyczną geometrię, czasy i parametry w parze porównawczej z wyjątkiem badanej zmiennej. Pierwszeństwo mają obserwable ilościowe dostępne w pracy i kontrola czasu, zagęszczenia siatki oraz defektów. Budżet dysku ogranicza zapis pełnych pól. Nie zmieniać stałych materiału w celu trafienia w punkt pomiarowy. Rejestrować odstępstwa i wyniki negatywne.
4. Odległość mierzyć w kierunku elektronów. Osobno raportować ruch w 5 ns i po impulsie. Poprzedni warunek ostatniej ns ≤2 nm uzupełnić o kontrolę pozostałego przemieszczenia na podstawie dłuższych okien. Wymagać względnej zmiany dystansu <5% po wydłużeniu okna lub oznaczyć wartość jako przejściową. Nie ekstrapolować do plateau bez walidacji na odłożonym przedziale. Testować stabilność Q, wpływ warstwy oraz różnicę między siatkami ≤10%. Wykazać dryf bez prądu ≤2 nm. Dla prędkości wymagać błędu ≤20% wobec danych przy tych samych warunkach i odróżniać wynik pojedynczego impulsu od regresji wieloimpulsowej. Osobno porównać nachylenie w ruchu przepływowym. To tolerancje projektu, nie błędy eksperymentalne.
5. Udostępnić powtarzalne porównanie, testy i wnioski. Zachować wejścia, Zarr i dowody na WSL. Sprawdzić dokumentację, PR, wymagane kontrole, publikację i retencję własnego środowiska. W razie braku danych wskazać niewyznaczalne parametry i nie przedstawiać kalibracji jako niezależnej reprodukcji.

## Dziennik
