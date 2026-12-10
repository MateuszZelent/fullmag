# Odzyskiwanie obliczeń po awarii procesu

## Decyzja w Control Room

Po utracie procesu obliczeniowego w aktywnym Study otwórz **Review failure**, jeśli okno błędu zostało wcześniej zamknięte. Odczytaj nazwę etapu, przyczynę i ostatni zakończony etap. Sekcja **Technical details** pokazuje identyfikatory i szczegóły zgłoszone przez solver.

- **Leave paused** pozostawia obliczenia zatrzymane. Ta opcja ma początkowo fokus. Zamknięcie okna nie uruchamia Solve.
- **Change settings** umożliwia korektę limitów zasobów. Po powrocie do okna trzeba osobno wybrać działanie. Zmiana modelu, siatki lub parametrów metody może wykluczyć kontynuację dotychczasowego Study.
- **Resume from step N** uruchamia nowy proces dla bieżącego etapu. Stan kroku N został już zaakceptowany. Kolejna aktualizacja zaczyna się od tego stanu i jego czasu fizycznego. Sprawdź czas symulacji podany w sekundach w wierszu **Last saved state**.
- **Restart stage** uruchamia bieżący etap od początku. Gdy nie ma zgodnego zapisu, odpowiednikiem tej opcji jest **Retry failed stage**. Wyniki poprzednich ukończonych etapów pozostają przypisane do Study.

## Kiedy wznowienie jest dostępne

Backend musi potwierdzić zakończenie poprzedniej próby i zwolnienie jej przydziału. Wygaśnięcie sygnału aktywności samo w sobie nie dowodzi śmierci procesu. Przy niejednoznacznym stanie procesu opcja ponowienia pozostaje zablokowana. Ręczne zatrzymanie przez operatora nie jest awarią.

Wznowienie zachowuje rodzaj urządzenia poprzedniej próby. Przebieg GPU czeka na ten sam GPU. **Restart stage** wybiera zasoby ponownie zgodnie z żądaniem etapu.

Wznowienie wewnątrz etapu wymaga adaptera obsługującego kompletny stan konkretnej konfiguracji. Obejmuje wybrane przebiegi LLG w FDM CPU, FDM CUDA i natywnym FEM. Ograniczenia są sprawdzane w kodzie każdej realizacji. Między innymi zewnętrzny automatyczny zapis tabeli lub całego etapu, śledzenie rdzenia wiru i przebiegi wymagające dodatkowej historii mogą wykluczyć wznowienie. Dla Eigensolve surowy wynik pojedynczego punktu nie pozwala wznowić przerwanej iteracji. W takich przypadkach dostępne pozostaje ponowienie etapu, jeśli pozwala na to stan zadania.

## Trwałość i pochodzenie

W prywatnym katalogu próby worker zapisuje naprzemiennie dwa pliki. Zapis tymczasowy otrzymuje nagłówek, stan algorytmu oraz sumę SHA-256. Dopiero po synchronizacji pliku następuje atomowa podmiana jednej generacji. Na systemach Unix worker synchronizuje też katalog. W limicie przestrzeni na zapis trzeba uwzględnić obie generacje oraz plik tymczasowy. Duże stany i częste synchronizacje mogą wydłużyć obliczenia.

Po awarii backend sprawdza obie generacje i wybiera najnowszą poprawną. Jeżeli awaria przerwała zapis, po wznowieniu może być potrzebne powtórzenie pracy wykonanej od poprzedniego pełnego zapisu. W ścisłym FEM GPU wybór może wskazywać wcześniejszy krok, z którego nowa próba wykona i potwierdzi co najmniej jeden krok na urządzeniu. Wybór operatora wskazuje dokładny skrót. Późniejsza utrata lub podmiana wybranych danych blokuje odtworzenie. Każda próba ma osobny katalog. Zapis solvera nie scala automatycznie częściowych plików wyjściowych obu prób ani nie odzyskuje danych po utracie dysku.

Wynik wznowionego obliczenia zawiera w `metadata.json` sekcję `solver_resume`. Pola `step` i `time_s` wskazują stan początkowy kontynuacji, a `previous_attempt_id`, `previous_ownership_epoch` i `checkpoint_sha256` identyfikują źródło. Wartość `earlier_samples_included: false` oznacza, że seria próbek obejmuje tylko nową próbę. Przy analizie wymagającej pełnej serii czasowej wybierz **Restart stage**.

Na Linuksie po utracie nadzorcy scheduler sprawdza tożsamość obu procesów oraz grupy zasobów. Dopiero potwierdzenie, że poprzednie procesy zakończyły pracę i ich własna grupa jest pusta, pozwala zamknąć próbę. Przy braku dowodu Fullmag zachowuje przydział i blokuje równoległe uruchomienie. Jeśli system nie zachował kodu zakończenia, zapis awarii wskazuje ten brak.

Izolacja procesu chroni sesję przed awarią solvera. Zakłada zaufany kod obliczeniowy i zachowaną kontrolę nad przypisaną grupą procesów. Nie chroni przed celowym opuszczeniem grupy przez złośliwy program. Po utracie całego środowiska wykonawczego, na przykład po ponownym uruchomieniu systemu, może zabraknąć dowodów potrzebnych do bezpiecznego wznowienia.

## Powiązane kontrakty

- [Rozróżnienie stanu solvera i ramki obserwacji](../adr/0025-persistent-runtime-and-observation-sources.md)
- [Decyzja o wznowieniu w API sesji](../specs/resource-first-control-room-api-v2.md)
- [Zakres diagnostyczny pojedynczego punktu Eigensolve](eigensolve-single-k-checkpoints.md)

Dokument opisuje obsługę funkcji. Kwalifikacja numeryczna wymaga oddzielnego porównania przerwanego i nieprzerwanego przebiegu dla każdej realizacji.
