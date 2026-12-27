// The text, results table and original data downloads also work without this reader.
(() => {
  const panel = document.getElementById("fege-pair");
  if (!panel) return;
  const source = new URL("fields/open-planes.json", document.currentScript.src);
  const slider = panel.querySelector("input");
  const buttons = panel.querySelectorAll("button");
  const methods = Array.from(panel.querySelectorAll("[data-solver]"));
  const grid = document.createElement("canvas");
  grid.width = 100;
  grid.height = 50;
  const pixels = grid.getContext("2d");
  if (!pixels) return;

  function draw(canvas, frame, origin, region) {
    const context = canvas.getContext("2d");
    const signed = atob(frame.mz);
    if (!context || signed.length !== 5000) throw new Error("Missing midplane data");
    const image = pixels.createImageData(100, 50);
    const zero = [255, 244, 216];
    const down = [207, 75, 39];
    const up = [18, 57, 82];
    for (let i = 0; i < signed.length; i++) {
      const byte = signed.charCodeAt(i);
      const mz = (byte > 127 ? byte - 256 : byte) / 127;
      const end = mz < 0 ? down : up;
      const out = 4 * (100 * (49 - Math.floor(i / 100)) + i % 100);
      for (let c = 0; c < 3; c++) {
        image.data[out + c] = zero[c] + Math.abs(mz) * (end[c] - zero[c]);
      }
      image.data[out + 3] = 255;
    }
    pixels.putImageData(image, 0, 0);
    context.imageSmoothingEnabled = false;
    context.drawImage(grid, 0, 0, canvas.width, canvas.height);
    const scale = canvas.width / 200;
    context.save();
    context.translate(0, canvas.height);
    context.scale(scale, -scale);
    context.strokeStyle = "#ffffff";
    context.lineWidth = 0.9;
    context.setLineDash([2.4, 2]);
    context.beginPath();
    context.moveTo(origin[0], 0);
    context.lineTo(origin[0], 100);
    context.stroke();
    context.setLineDash([]);
    if (region === "local") {
      context.beginPath();
      context.arc(frame.core[0], frame.core[1], 32, 0, 2 * Math.PI);
      context.stroke();
    }
    const [x, y] = frame[region];
    context.beginPath();
    context.moveTo(x - 5, y);
    context.lineTo(x + 5, y);
    context.moveTo(x, y - 5);
    context.lineTo(x, y + 5);
    context.strokeStyle = "#162437";
    context.lineWidth = 2.8;
    context.stroke();
    context.strokeStyle = "#ffe978";
    context.lineWidth = 1.3;
    context.stroke();
    context.restore();
  }

  fetch(source).then(response => {
    if (!response.ok) throw new Error("Missing FeGe fields");
    return response.json();
  }).then(data => {
    if (!methods.every(el => {
      const frames = data[el.dataset.solver];
      return frames.length === 7 && frames.every((frame, i) =>
        Math.abs(frame.time_ns - i * 2.5) < 0.001 && atob(frame.mz).length === 5000);
    })) return;
    let region = "local";
    function display() {
      const i = slider.valueAsNumber;
      const time = i * 2.5 + " ns";
      slider.setAttribute("aria-valuetext", time);
      panel.querySelector("[data-time]").textContent = time;
      panel.querySelector("[data-stage]").textContent =
        i < 2 ? "Current on" : i === 2 ? "Switch-off" : "Current off";
      buttons.forEach(b => b.setAttribute("aria-pressed", String(b.dataset.region === region)));
      const distances = methods.map(el => {
        const key = el.dataset.solver;
        const frame = data[key][i];
        const origin = data[key][0][region];
        const [x, y, q] = frame[region];
        const dx = origin[0] - x;
        const canvas = el.querySelector("canvas");
        draw(canvas, frame, origin, region);
        canvas.setAttribute("aria-label", key.toUpperCase() + " at " + time +
          ", centre at x " + x.toFixed(2) + " nm and y " + y.toFixed(2) + " nm");
        el.querySelector("[data-distance]").textContent = "d = " + dx.toFixed(3) + " nm";
        el.querySelector("[data-charge]").textContent = "Q = " + q.toFixed(5);
        el.querySelector("[data-energy]").textContent = "ΔE = " + frame.dE_zJ.toFixed(2) + " zJ";
        return dx;
      });
      const gap = Math.abs(distances[0] - distances[1]);
      panel.querySelector("output").textContent = "Distance difference " + gap.toFixed(3) + " nm";
    }
    slider.addEventListener("input", display);
    buttons.forEach(b => b.addEventListener("click", () => {
      region = b.dataset.region;
      display();
    }));
    display();
    panel.hidden = false;
  }).catch(() => { panel.hidden = true; });
})();
