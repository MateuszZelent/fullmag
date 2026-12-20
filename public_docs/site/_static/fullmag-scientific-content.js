/* Make only genuinely overflowing scientific content keyboard-scrollable.
 * Tables and equations retain their native document semantics. */
(() => {
  "use strict";

  const selector = ".table-wrapper, div.math > mjx-container[display='true'], span.math > mjx-container, .fm-doc-fig__stage";
  const observed = new WeakSet();
  const managed = new WeakMap();
  const pending = new Set();
  let frame = 0;

  function accessibleName(el) {
    if (el.classList.contains("table-wrapper")) {
      const caption = el.querySelector("caption")?.textContent.trim();
      const columns = [...el.querySelectorAll("thead tr:first-child th")]
        .map((cell) => cell.textContent.trim()).filter(Boolean).join(", ");
      return caption || (columns ? "Table: " + columns : "Scientific table");
    }
    if (el.matches("mjx-container")) {
      const number = el.parentElement.querySelector(".eqno")?.textContent
        .replace("¶", "").trim();
      return number ? "Equation " + number : "Display equation";
    }
    return el.querySelector("canvas")?.getAttribute("aria-label") || "Scientific figure";
  }

  function update(el) {
    if (!el.isConnected) return;
    if (el.scrollWidth > el.clientWidth + 1) {
      el.dataset.fmScrollable = "";
      if (!el.hasAttribute("tabindex")) {
        el.tabIndex = 0;
        const added = ["tabindex"];
        if (!el.hasAttribute("role")) {
          el.setAttribute("role", "region");
          added.push("role");
        }
        if (!el.hasAttribute("aria-label")) {
          el.setAttribute("aria-label", accessibleName(el) + " (scroll horizontally)");
          added.push("aria-label");
        }
        managed.set(el, added);
      }
    } else {
      delete el.dataset.fmScrollable;
      if (managed.has(el)) {
        for (const attr of managed.get(el)) el.removeAttribute(attr);
        managed.delete(el);
      }
    }
  }

  function schedule(el) {
    if (!el) return;
    pending.add(el);
    if (!frame) {
      frame = requestAnimationFrame(() => {
        frame = 0;
        for (const item of pending) update(item);
        pending.clear();
      });
    }
  }

  const resizeObserver = new ResizeObserver((entries) => {
    for (const {target} of entries) schedule(target.closest(selector));
  });

  function observe(el) {
    if (!observed.has(el)) {
      observed.add(el);
      resizeObserver.observe(el);
      for (const child of el.children) resizeObserver.observe(child);
    }
    schedule(el);
  }

  function discover(scope) {
    if (!(scope instanceof Element)) return;
    if (scope.matches(selector)) observe(scope);
    for (const el of scope.querySelectorAll(selector)) observe(el);
  }

  function start() {
    const main = document.querySelector(".fm-doc-article > main");
    if (!main) return;
    discover(main);
    // MathJax and the interactive figure builders create scrollports after
    // load; observe just the new subtrees rather than rescanning the article.
    new MutationObserver((records) => {
      for (const record of records) {
        for (const node of record.addedNodes) discover(node);
      }
    }).observe(main, {childList: true, subtree: true});
    document.fonts?.ready.then(() => discover(main));
  }

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", start, {once: true});
  } else {
    start();
  }
})();
