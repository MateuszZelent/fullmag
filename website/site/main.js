const canvas = document.querySelector("#field");
const ctx = canvas.getContext("2d");
const motionButton = document.querySelector("#motion");
const reducedMotion = window.matchMedia("(prefers-reduced-motion: reduce)");
const textureLabels = {
  skyrmion: "Skyrmion",
  vortex: "Vortex",
  wave: "Spin wave",
};
const initialView = { rotation: -0.65, tilt: 0.62 };
let { rotation, tilt } = initialView;
let texture = "skyrmion";
let moving = !reducedMotion.matches;
let visible = true;
let dragging = null;
let frame = 0;
let previousTime = null;
let phase = 0;
let width = 0;
let height = 0;

// Illustrative analytic unit-vector fields, not time-integrated solver data.
// A radial polar angle interpolates between opposite out-of-plane orientations.
function magnetization(x, y) {
  const radius = Math.hypot(x, y);
  const azimuth = Math.atan2(y, x);
  if (texture === "wave") {
    const angle = 6.7 * x - phase;
    const transverse = 0.84 * Math.sin(angle);
    const vertical = 0.84 * Math.cos(angle);
    return [Math.sqrt(1 - 0.84 ** 2), transverse, vertical];
  }
  if (texture === "vortex") {
    const vertical = Math.exp(-((radius / 0.18) ** 2));
    const planar = Math.sqrt(Math.max(0, 1 - vertical * vertical));
    return [-Math.sin(azimuth) * planar, Math.cos(azimuth) * planar, vertical];
  }
  const polar = Math.PI * Math.max(0, 1 - radius / 0.85);
  const planar = Math.sin(polar);
  return [
    Math.cos(azimuth) * planar,
    Math.sin(azimuth) * planar,
    Math.cos(polar),
  ];
}

const colorStops = [
  [0, [244, 151, 117]],
  [0.35, [248, 210, 156]],
  [0.5, [233, 243, 212]],
  [0.72, [112, 218, 204]],
  [1, [72, 152, 187]],
];

function fieldColor(value, opacity = 1) {
  const normalized = (Math.max(-1, Math.min(1, value)) + 1) / 2;
  const rightIndex = colorStops.findIndex(([stop]) => stop >= normalized);
  const left = colorStops[Math.max(0, rightIndex - 1)];
  const right = colorStops[rightIndex];
  const fraction =
    left === right ? 0 : (normalized - left[0]) / (right[0] - left[0]);
  const rgb = left[1].map((component, index) =>
    Math.round(component + (right[1][index] - component) * fraction),
  );
  return `rgba(${rgb.join(",")},${opacity})`;
}

function render() {
  if (!ctx || !width || !height) return;
  ctx.clearRect(0, 0, width, height);
  const scale = Math.min(width * 0.43, height * 0.39);
  const centerX = width * 0.51;
  const centerY = height * 0.56;
  const cosine = Math.cos(rotation);
  const sine = Math.sin(rotation);
  const tiltCosine = Math.cos(tilt);
  const tiltSine = Math.sin(tilt);

  function project(x, y, z = 0) {
    const u = x * cosine - y * sine;
    const v = x * sine + y * cosine;
    return {
      x: centerX + u * scale,
      y: centerY + (v * tiltSine - z * tiltCosine) * scale,
      depth: v * tiltCosine + z * tiltSine,
    };
  }
  function path(points) {
    ctx.beginPath();
    points.forEach((point, index) =>
      index ? ctx.lineTo(point.x, point.y) : ctx.moveTo(point.x, point.y),
    );
  }
  function ring(radius, elevation) {
    return Array.from({ length: 97 }, (_, i) => {
      const angle = (i * Math.PI * 2) / 96;
      return project(
        radius * Math.cos(angle),
        radius * Math.sin(angle),
        elevation,
      );
    });
  }
  // Coordinate plane and shallow film, with a perspective lattice below it.
  ctx.lineWidth = 0.55;
  for (let i = -10; i <= 10; i++) {
    const coordinate = i * 0.122;
    ctx.strokeStyle = i === 0 ? "#81b8ba60" : "#81c0bf22";
    path([project(-1.22, coordinate, -0.16), project(1.22, coordinate, -0.16)]);
    ctx.stroke();
    path([project(coordinate, -1.22, -0.16), project(coordinate, 1.22, -0.16)]);
    ctx.stroke();
  }
  const top = ring(1.07, -0.02);
  const bottom = ring(1.07, -0.11);
  path([...top.slice(0, 96), ...bottom.slice(0, 96).reverse()]);
  ctx.closePath();
  const edge = ctx.createLinearGradient(
    0,
    centerY - scale * 0.3,
    0,
    centerY + scale * 0.5,
  );
  edge.addColorStop(0, "#42686d");
  edge.addColorStop(1, "#1b373e");
  ctx.fillStyle = edge;
  ctx.fill();
  const plane = ctx.createRadialGradient(
    centerX,
    centerY,
    8,
    centerX,
    centerY,
    scale * 1.2,
  );
  plane.addColorStop(0, "#2b646a");
  plane.addColorStop(0.55, "#24484e");
  plane.addColorStop(1, "#17282f");
  path(top);
  ctx.closePath();
  ctx.fillStyle = plane;
  ctx.fill();
  ctx.strokeStyle = "#83c9c187";
  ctx.lineWidth = 0.95;
  ctx.stroke();
  for (const radius of [0.28, 0.55, 0.8]) {
    path(ring(radius, -0.011));
    ctx.strokeStyle = "#9ee5df31";
    ctx.lineWidth = 0.6;
    ctx.stroke();
  }
  // Draw arrows in projected depth order so nearer spins occlude distant ones.
  const spins = [];
  for (let row = -11; row <= 11; row++) {
    for (let column = -11; column <= 11; column++) {
      const x = column * 0.09;
      const y = row * 0.09;
      if (Math.hypot(x, y) > 1.025) continue;
      const [mx, my, mz] = magnetization(x, y);
      // Center the glyph on its lattice point; length and color show the vector.
      const start = project(x - mx * 0.045, y - my * 0.045, 0.12 - mz * 0.045);
      const end = project(x + mx * 0.085, y + my * 0.085, 0.12 + mz * 0.085);
      spins.push({ start, end, mz, base: project(x, y, -0.006) });
    }
  }
  spins.sort((a, b) => a.base.depth - b.base.depth);
  for (const { start, end, mz, base } of spins) {
    const vectorX = end.x - start.x,
      vectorY = end.y - start.y;
    const length = Math.hypot(vectorX, vectorY);
    const ux = length > 0.05 ? vectorX / length : 0;
    const uy = length > 0.05 ? vectorY / length : 0;
    const headLength = Math.max(2.5, Math.min(scale * 0.039, length * 0.5));
    const headWidth = headLength * 0.44;
    const shaftWidth = Math.max(1.1, scale * 0.0115);
    ctx.beginPath();
    ctx.arc(base.x, base.y, Math.max(1, shaftWidth * 0.63), 0, Math.PI * 2);
    ctx.fillStyle = fieldColor(mz, 0.26);
    ctx.fill();
    ctx.lineCap = "round";
    ctx.beginPath();
    ctx.moveTo(start.x, start.y);
    ctx.lineTo(end.x, end.y);
    ctx.strokeStyle = "#101b21a8";
    ctx.lineWidth = shaftWidth + 1.35;
    ctx.stroke();
    const gradient = ctx.createLinearGradient(start.x, start.y, end.x, end.y);
    gradient.addColorStop(0, fieldColor(mz, 0.53));
    gradient.addColorStop(0.58, fieldColor(mz));
    gradient.addColorStop(1, "#eaf6e9");
    ctx.strokeStyle = gradient;
    ctx.lineWidth = shaftWidth;
    ctx.stroke();
    if (length > 2.5) {
      ctx.beginPath();
      ctx.moveTo(end.x, end.y);
      ctx.lineTo(
        end.x - ux * headLength + uy * headWidth,
        end.y - uy * headLength - ux * headWidth,
      );
      ctx.lineTo(
        end.x - ux * headLength - uy * headWidth,
        end.y - uy * headLength + ux * headWidth,
      );
      ctx.closePath();
      ctx.fillStyle = fieldColor(mz);
      ctx.fill();
      ctx.strokeStyle = "#f0fbef75";
      ctx.lineWidth = 0.32;
      ctx.stroke();
    }
  }
  // Orientation indicator, projected with the same camera as the field.
  const origin = { x: width * 0.55, y: height - 52 };
  const projectedOrigin = project(0, 0, 0);
  for (const [label, dx, dy, dz, color] of [
    ["x", 0.23, 0, 0, "#f1a383"],
    ["y", 0, 0.23, 0, "#92e2d5"],
    ["z", 0, 0, 0.25, "#b3cde4"],
  ]) {
    const projectedEnd = project(dx, dy, dz);
    const end = {
      x: origin.x + (projectedEnd.x - projectedOrigin.x) * 0.65,
      y: origin.y + (projectedEnd.y - projectedOrigin.y) * 0.65,
    };
    path([origin, end]);
    ctx.strokeStyle = color;
    ctx.lineWidth = 1.15;
    ctx.stroke();
    ctx.fillStyle = color;
    ctx.font = "10px Inter, sans-serif";
    ctx.fillText(label, end.x + 5, end.y - 3);
  }
}

function tick(time) {
  frame = 0;
  if (!moving || !visible || document.hidden) {
    previousTime = null;
    return;
  }
  const elapsed = previousTime === null ? 0 : Math.min(40, time - previousTime);
  previousTime = time;
  if (!dragging) {
    if (texture === "wave") phase += elapsed * 0.0025;
    else rotation += elapsed * 0.00012;
  }
  render();
  frame = requestAnimationFrame(tick);
}
function updateMotion() {
  motionButton.textContent = moving ? "Pause motion" : "Play motion";
  motionButton.setAttribute("aria-pressed", String(moving));
  if (moving && visible && !document.hidden && !frame && ctx)
    frame = requestAnimationFrame(tick);
  if ((!moving || !visible || document.hidden) && frame) {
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

if (ctx) {
  canvas.tabIndex = 0;
  canvas.addEventListener("keydown", (event) => {
    if (event.key === "ArrowLeft" || event.key === "ArrowRight") {
      event.preventDefault();
      rotation += event.key === "ArrowLeft" ? -0.12 : 0.12;
      render();
    }
  });
  canvas.addEventListener("pointerdown", (event) => {
    if (event.button !== 0) return;
    dragging = { id: event.pointerId, x: event.clientX, y: event.clientY };
    canvas.setPointerCapture(event.pointerId);
  });
  canvas.addEventListener("pointermove", (event) => {
    if (!dragging || dragging.id !== event.pointerId) return;
    rotation += (event.clientX - dragging.x) * 0.007;
    tilt = Math.max(
      0.25,
      Math.min(1.12, tilt + (event.clientY - dragging.y) * 0.004),
    );
    dragging.x = event.clientX;
    dragging.y = event.clientY;
    render();
  });
  function releasePointer(event) {
    if (dragging?.id === event.pointerId) dragging = null;
  }
  canvas.addEventListener("pointerup", releasePointer);
  canvas.addEventListener("pointercancel", releasePointer);
  canvas.addEventListener("lostpointercapture", releasePointer);
  new ResizeObserver(resize).observe(canvas);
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
  document.querySelector("#field-title").textContent =
    "Visualization unavailable";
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
