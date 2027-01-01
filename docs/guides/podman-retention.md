# Retencja i obserwacja na głównym Podmanie

## Pomiar zajętych bloków

Z głównego checkoutu lub przypiętej kopii skryptów wykonaj
`python3 -B scripts/podman_storage_watch.py start --allocations --store SHA --run NAZWA`.
Użyj odrębnej nazwy serii i identyfikatora fizycznego magazynu z resolvera.
W kolejnych 14 dobach wywołuj `sample` z tymi samymi argumentami.
`status` odczytuje wyniki bez skanowania. Przy kopii poza repozytorium
podaj też `--main-checkout`. Na WSL działanie zegara wymaga działającego
środowiska z dostępnym gniazdem i usługą użytkownika systemd.

Pojedynczy przebieg GNU du w przestrzeni użytkownika rootless Podmana
liczy przydzielone bloki lokalnych wolumenów, także wyłączonych grup.
Nie podąża za dowiązaniami symbolicznymi. Blokada serii i niezmienne
próbki wykluczają powtórzenie udanego pomiaru tego samego dnia.
Stabilność oznacza zgodną listę wolumenów przed i po pomiarze.
Dane działającej aplikacji mogą się zmieniać w trakcie.
Bajty weryfikacji zawierają się w sumie wolumenu. Nie sumuj
ich ponownie i nie interpretuj wyniku jako zgody na usunięcie.
