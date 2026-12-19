const canvas = document.querySelector("#field");
const ctx = FullMagDevice.available && canvas.getContext("2d");
const tour = document.querySelector("#tour");
const motionButton = document.querySelector("#motion");
const reducedMotion = window.matchMedia("(prefers-reduced-motion: reduce)");
const textureLabels = {
  skyrmion: "Skyrmion",
  vortex: "Vortex",
  wave: "Spin wave",
};
const initialView = { rotation: -0.65, tilt: 0.62 };
let { rotation, tilt } = initialView;
let texture = "vortex";
let moving = !reducedMotion.matches;
// Wait for the first intersection observation before starting playback.
let visible = false;
let dragging = null;
let frame = 0;
let previousTime = null;
let phase = 0;
let width = 0;
let height = 0;

function render() {
  if (!ctx || !width || !height) return;
  FullMagDevice.draw(ctx, width, height, texture, rotation, tilt, phase);
}

function canAnimate() {
  return moving && visible && !document.hidden && !tour.open && ctx;
}

function tick(time) {
  frame = 0;
  if (!canAnimate()) {
    previousTime = null;
    return;
  }
  const elapsed = previousTime === null ? 0 : Math.min(40, time - previousTime);
  previousTime = time;
  phase = FullMagFieldModel.advancePhase(texture, phase, elapsed);
  render();
  frame = requestAnimationFrame(tick);
}
function updateMotion() {
  motionButton.title = moving ? "Pause motion" : "Play motion";
  motionButton.setAttribute("aria-label", motionButton.title);
  if (canAnimate() && !frame) frame = requestAnimationFrame(tick);
  if (!canAnimate() && frame) {
    cancelAnimationFrame(frame);
    frame = 0;
    previousTime = null;
  }
}
function resize() {
  if (!ctx) return;
  const dimensions = canvas.getBoundingClientRect();
  width = dimensions.width;
  height = dimensions.height;
  const ratio = Math.min(window.devicePixelRatio || 1, 2);
  canvas.width = Math.round(width * ratio);
  canvas.height = Math.round(height * ratio);
  ctx.setTransform(ratio, 0, 0, ratio, 0, 0);
  render();
}

function changeView(turn, pitch) {
  rotation += turn;
  tilt = Math.max(0.25, Math.min(1.12, tilt + pitch));
  render();
}

if (ctx) {
  canvas.tabIndex = 0;
  canvas.addEventListener("keydown", (event) => {
    const changes = {
      ArrowLeft: [-0.12, 0],
      ArrowRight: [0.12, 0],
      ArrowUp: [0, -0.08],
      ArrowDown: [0, 0.08],
    };
    if (!Object.hasOwn(changes, event.key)) return;
    event.preventDefault();
    changeView(...changes[event.key]);
  });
  canvas.addEventListener("pointerdown", (event) => {
    if (event.button !== 0) return;
    dragging = { id: event.pointerId, x: event.clientX, y: event.clientY };
    canvas.setPointerCapture(event.pointerId);
  });
  canvas.addEventListener("pointermove", (event) => {
    if (!dragging || dragging.id !== event.pointerId) return;
    changeView(
      (event.clientX - dragging.x) * 0.007,
      (event.clientY - dragging.y) * 0.004,
    );
    dragging.x = event.clientX;
    dragging.y = event.clientY;
  });
  function releasePointer(event) {
    if (dragging?.id === event.pointerId) dragging = null;
  }
  canvas.addEventListener("pointerup", releasePointer);
  canvas.addEventListener("pointercancel", releasePointer);
  canvas.addEventListener("lostpointercapture", releasePointer);
  new ResizeObserver(resize).observe(canvas);
  document.fonts.ready.then(render);
  new IntersectionObserver(([entry]) => {
    visible = entry.isIntersecting;
    updateMotion();
  }).observe(canvas);
  document.addEventListener("visibilitychange", updateMotion);
  reducedMotion.addEventListener("change", (event) => {
    if (event.matches) {
      moving = false;
      updateMotion();
    }
  });
  document.querySelectorAll("[data-texture]").forEach((button) => {
    button.addEventListener("click", () => {
      texture = button.dataset.texture;
      phase = 0;
      document
        .querySelectorAll("[data-texture]")
        .forEach((item) =>
          item.setAttribute("aria-pressed", String(item === button)),
        );
      document.querySelector("#field-title").textContent =
        textureLabels[texture];
      document.querySelector("#field-mode").textContent =
        texture === "wave" ? "Traveling wave" : "Gyrotropic mode";
      document.querySelector("#sample").hidden = texture !== "vortex";
      canvas.setAttribute(
        "aria-label",
        (texture === "vortex"
          ? "Vortex in a magnetic tunnel junction"
          : textureLabels[texture] + " in a disk") +
          ". Drag or use left and right arrows to rotate, up and down to tilt.",
      );
      render();
    });
  });
  motionButton.addEventListener("click", () => {
    moving = !moving;
    updateMotion();
  });
  document.querySelector("#reset-view").addEventListener("click", () => {
    ({ rotation, tilt } = initialView);
    phase = 0;
    render();
  });
  updateMotion();
} else {
  document.querySelectorAll(".field-controls button").forEach((button) => {
    button.disabled = true;
  });
  canvas.replaceWith("Visualization unavailable");
}

const menu = document.querySelector(".menu-toggle");
const navigation = document.querySelector("#navigation");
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

for (const button of document.querySelectorAll("[data-copy]")) {
  const original = button.textContent;
  let reset;
  button.addEventListener("click", async () => {
    const source = document.getElementById(button.dataset.copy);
    clearTimeout(reset);
    try {
      await navigator.clipboard.writeText(source.textContent);
      button.textContent = "Copied!";
    } catch {
      const selection = window.getSelection();
      if (selection) {
        const range = document.createRange();
        range.selectNodeContents(source);
        selection.removeAllRanges();
        selection.addRange(range);
      }
      button.textContent = "Text selected";
    }
    reset = setTimeout(() => {
      button.textContent = original;
    }, 1800);
  });
}

const steps = [...document.querySelectorAll("[data-step]")];
const views = steps.map((step) =>
  document.getElementById(step.getAttribute("aria-controls")),
);
const tourShot = document.querySelector("#tour-shot");
const previous = document.querySelector("#prev");
const next = document.querySelector("#next");
let current = 0;

function showStep(index) {
  current = index;
  steps.forEach((step, n) => {
    step.setAttribute("aria-pressed", String(n === index));
    views[n].hidden = n !== index;
  });
  const image = views[index].querySelector("img");
  tourShot.src = image.src;
  document.querySelector("#open-shot").href = image.src;
  tourShot.alt = image.alt;
  document.querySelector("#tour-title").textContent =
    steps[index].textContent.trim();
  document.querySelector("#tour-text").textContent =
    views[index].querySelector("figcaption").textContent;
  document.querySelector("#tour-index").textContent =
    `${index + 1} / ${steps.length}`;
  previous.disabled = index === 0;
  next.firstChild.textContent =
    index === steps.length - 1 ? "Finish " : "Next ";
}
function openTour(index) {
  showStep(index);
  tour.showModal();
  updateMotion();
}

steps.forEach((step, index) => {
  step.addEventListener("click", () => showStep(index));
  const enlarge = views[index].querySelector(".enlarge-view");
  enlarge.disabled = false;
  enlarge.addEventListener("click", () => openTour(index));
});
document.querySelector("#tour-launch").addEventListener("click", (event) => {
  if (event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return;
  event.preventDefault();
  openTour(0);
});
tour
  .querySelector(".tour-head button")
  .addEventListener("click", () => tour.close());
previous.addEventListener("click", () => showStep(current - 1));
next.addEventListener("click", () => {
  if (current === steps.length - 1) tour.close();
  else showStep(current + 1);
});
tour.addEventListener("keydown", (event) => {
  if (event.key === "ArrowRight" && current < steps.length - 1)
    showStep(current + 1);
  if (event.key === "ArrowLeft" && current > 0) showStep(current - 1);
});
tour.addEventListener("click", (event) => {
  if (event.target === tour) tour.close();
});
tour.addEventListener("close", updateMotion);
