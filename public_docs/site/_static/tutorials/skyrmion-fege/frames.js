// The static figures and report stay available if this optional viewer cannot load.
(() => {
  const panel = document.getElementById("fege-frames");
  if (!panel) return;
  const base = document.currentScript.src;
  const atlas = new Image();
  atlas.src = new URL("frames.png", base).href;
  const report = fetch(new URL("fig3_5.skyrmion.json", base)).then(response => {
    if (!response.ok) throw new Error("Missing FeGe report");
    return response.json();
  });

  Promise.all([report, atlas.decode()]).then(([{ samples }]) => {
    const canvas = panel.querySelector("canvas");
    const context = canvas.getContext("2d");
    const slider = panel.querySelector("input");
    const output = panel.querySelector("output");
    const stage = panel.querySelector("[data-stage]");
    const buttons = panel.querySelectorAll("button");
    const { width, height } = canvas;
    if (!context || width !== atlas.naturalWidth || samples.length * height !== atlas.naturalHeight) return;
    const switchIndex = samples.findIndex(row => Math.abs(row.time_s - 5e-9) < 1e-18);
    if (switchIndex < 0 || !samples.every(row => row.status === "ok")) return;

    function display(index) {
      const row = samples[index];
      const time = (row.time_s * 1e9).toFixed(3) + " ns";
      slider.value = String(index);
      slider.setAttribute("aria-valuetext", time);
      stage.textContent = index < switchIndex ? "Current on" :
        index === switchIndex ? "Switch-off" : "Free motion";
      const dx = (row.x_m - samples[0].x_m) * 1e9;
      const dy = (row.y_m - samples[0].y_m) * 1e9;
      const de = (row.energy_J - samples[0].energy_J) * 1e21;
      const values = [time, "Δx " + dx.toFixed(2) + " nm", "Δy " + dy.toFixed(2) + " nm",
        "Q " + row.q.toFixed(7), "ΔE " + de.toFixed(2) + " zJ"];
      output.replaceChildren(...values.map(value => {
        const span = document.createElement("span");
        span.textContent = value;
        return span;
      }));
      context.drawImage(atlas, 0, index * height, width, height, 0, 0, width, height);
    }

    slider.max = String(samples.length - 1);
    slider.addEventListener("input", () => display(slider.valueAsNumber));
    [0, switchIndex, samples.length - 1].forEach((index, i) => {
      buttons[i].addEventListener("click", () => display(index));
    });
    display(switchIndex);
    panel.hidden = false;
  }).catch(() => {
    panel.hidden = true;
  });
})();
