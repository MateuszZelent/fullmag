# Plan połączenia Fullmaga z kolejką MicroLaba

Zakres i kontrakt opisuje [projekt trzech trybów](../specs/2026-12-14-microlab-remote-modes.md).

1. Zweryfikować źródła obrazu i odróżnić kontrakt WebUI od jednorazowego CLI. Sprawdzić sumy przez `pcss.py check`. Użytkownik ręcznie zleca kompilację i weryfikację.
2. Rozszerzyć `handlers/platform/microlab` i OpenAPI o operacje kolejki z zamkniętą listą adresów oraz binarne pobieranie. Przetestować odmowę bez sesji, zakres uchwytu, brak przekierowań i odpowiedzi niezgodne z kontraktem.
3. Dodać do MicroLaba walidację, przypięcie wydania i szablon. Sprawdzić w pytest oraz node:test trzy uruchomienia, ponowną kontrolę projektu i pliku po oczekiwaniu oraz obsługę starego obrazu.
4. Sprawdzić tunel workera z HTTP, WebSocket i odwołaniem uprawnień. Dodać bezpieczny odczyt wyłącznie zakończonych wyników z konkretnego zadania, testy podmiany plików i granic fragmentów.
5. Podłączyć klienta poprzez `ControlRoomApi`, `useMicroLabSession` i rejestr kart Remote. Sprawdzić kolejkowanie, brak drugiej karty przy odświeżeniu i wznowienie kopiowania. Dodać wybór trybu w MicroLabie i sprawdzić dotychczasowe formularze.
6. Sprawdzić wygenerowane typy, testy, integrację i przygotować instrukcję wdrożenia. Osobno potwierdzić na PCSS nowy obraz, działanie solvera, zapis i pobranie przerwanego transferu. Nie zatrzymywać aktywnych zadań.
