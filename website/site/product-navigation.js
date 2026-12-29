(() => {
  const header = document.querySelector(".fm-product-header");
  if (!header) return;
  const menu = header.querySelector(".menu-toggle");
  const navigation = header.querySelector("#navigation");
  function closeMenu() {
    navigation.removeAttribute("data-open");
    menu.setAttribute("aria-expanded", "false");
  }
  menu.addEventListener("click", () => {
    if (navigation.hasAttribute("data-open")) closeMenu();
    else {
      navigation.setAttribute("data-open", "");
      menu.setAttribute("aria-expanded", "true");
    }
  });
  navigation
    .querySelectorAll("a")
    .forEach((link) => link.addEventListener("click", closeMenu));
  document.addEventListener("keydown", (event) => {
    if (event.key === "Escape" && navigation.hasAttribute("data-open")) {
      closeMenu();
      menu.focus();
    }
  });
})();
