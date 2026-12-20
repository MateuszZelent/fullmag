# Wdrożenie strony produktowej FullMag

**Cel** — pokazać pierwszy model, sposób pracy i dane, które da się sprawdzić.
**Zakres** — istniejąca strona statyczna w `website/`. Hosting, solver i Sphinx pozostają bez zmian.

1. Zmienić test `website/tests/browser.mjs`, aby uruchamiał stronę z wirem.
   W `site/index.html`, `site/styles.css` i rendererze Canvas pokazać
   przekrój warstwowy MTJ. Zachować pole analityczne w `field-model.js`.
   Sprawdzić ruch rdzenia, stałość kamery, zmianę tekstury, pauzę i klawiaturę.
2. W `build.py` skopiować wskazane ryciny z dokumentacji. W `site/main.js`
   udostępnić pokaz Control Room dla jednego modelu. Połączyć zastosowania,
   FDM i FEM, walidację, Python i instalację z ich źródłami w dokumentacji.
   Sprawdzić liczby z tabelami µMAG, skrypt na poziomie definicji, linki,
   zamykanie pokazu, nawigację, kopiowanie i ruch przy zmianie widoczności.
3. Uruchomić testy Python z `website/tests`, `node --test website/tests/*.test.mjs`
   i Playwright na spakowanym podglądzie. Ocenić zrzuty od 320 px po duży ekran.
   Po review i CI scalić PR, sprawdzić publikację statyczną, przekierowania
   i dokumentację. Zachować zrzuty w katalogu wizualizacji poza repozytorium.
