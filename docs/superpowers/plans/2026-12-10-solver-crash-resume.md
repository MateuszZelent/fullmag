# Wznowienie Study po utracie procesu solvera

## Cel i granice

Po awarii procesu użytkownik wybiera wznowienie od zapisanego kroku, ponowienie etapu od początku albo pozostawienie Study w pauzie. Zgodnie z [ADR 0025](../../adr/0025-persistent-runtime-and-observation-sources.md) wznowienie wymaga pełnego stanu algorytmu i zgodności wykonania. Ramka widoku i niezweryfikowane pliki próby nie spełniają tego warunku.

## Plan implementacji i odbioru

1. W nadzorcy procesu i schedulerze sprawdzić utratę workera w trakcie obliczeń, trwały dowód wyjścia, zakończenie procesów potomnych i zwolnienie właściwego przydziału. Niejednoznaczna własność blokuje ponowienie.
2. W runnerze zapisywać stan zaakceptowanych kroków do rotowanych plików prywatnej próby. Testy mają obejmować przerwanie zapisu, uszkodzenie najnowszej generacji, obcy plan, brak miejsca i śmierć osobnego procesu.
3. W adapterach FDM i FEM podłączyć pełny stan, czas fizyczny, kontroler kroku i wymagane nośniki. Dla każdej dopuszczonej konfiguracji porównać kontynuację z przebiegiem bez awarii. Jeżeli nie da się odtworzyć pełnego stanu i zegarów wyjść, dostępne pozostaje ponowienie etapu.
4. W API sesji powiązać wybór użytkownika z rewizją katalogu, niezmienną decyzją i skrótem konkretnego zapisu. Potwierdzić odmowę po zmianie stanu oraz idempotencję. Nowa próba dostaje własny katalog i nie modyfikuje wyników poprzednika.
5. W Control Room udostępnić wybór kroku w bieżącym dialogu. Sprawdzić kontrakt OpenAPI, wygenerowany klient, klawiaturę, obsługę nieaktualnej decyzji, integralność wyników i widoczność przyczyny błędu. Weryfikację odróżnić od samej kompilacji.

Zachować wymuszenie GPU, historię poprzednich prób i wyniki ukończonych etapów. Obliczenia mogą ruszyć dopiero po decyzji użytkownika. Nie przywracać niezweryfikowanego stanu iteracji bibliotek natywnych.
