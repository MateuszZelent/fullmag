// Orthographic view of the VPW34-TJ8562 stack. Layer spacing is exploded
// for legibility. Only the free-layer magnetization varies with phase.
const FullMagDevice = (() => {
  const tau = 2 * Math.PI;
  const radius = 218;
  const roll = -0.34;
  const { diskRadius, orbitRadius, magnetization } = FullMagFieldModel;
  const steel = [
    "#344154",
    "#abbcd0",
    "#f7fbff",
    "#93a5b8",
    "#506478",
    "#263447",
    "#9eb2c7",
    "#43566a",
  ];
  const dark = [
    "#132230",
    "#51677f",
    "#9eafbf",
    "#435670",
    "#162439",
    "#0a192d",
    "#647a8b",
    "#142031",
  ];
  const gold = [
    "#8b4617",
    "#e99a3f",
    "#fff4b1",
    "#f7b646",
    "#cb6513",
    "#9e4b10",
    "#ffcb69",
    "#ac5819",
  ];
  const stops = [0, 0.1, 0.24, 0.38, 0.63, 0.84, 0.96, 1];

  function ellipse(c, y, ry, inset = 0) {
    c.beginPath();
    c.ellipse(0, y, radius - inset, ry - inset, 0, 0, tau);
  }

  function disc(c, y, ry, thickness, colors) {
    const side = c.createLinearGradient(-radius, 0, radius, 0);
    stops.forEach((s, i) => side.addColorStop(s, colors[i]));
    c.beginPath();
    c.ellipse(0, y + thickness, radius, ry, 0, 0, Math.PI);
    c.ellipse(0, y, radius, ry, 0, Math.PI, 0, true);
    c.closePath();
    c.fillStyle = side;
    c.fill();
    c.strokeStyle = "#182d422f";
    c.lineWidth = 0.85;
    c.stroke();
    // A lower bevel and reflected light on the polished rim.
    for (const [dy, color] of [
      [thickness - 1.5, "#06102463"],
      [thickness - 3, "#ffffff66"],
      [2, "#f7fbffb0"],
    ]) {
      c.beginPath();
      c.ellipse(0, y + dy, radius, ry, 0, 0, Math.PI);
      c.strokeStyle = color;
      c.stroke();
    }
    const face = c.createLinearGradient(-200, y + ry, 180, y - ry);
    face.addColorStop(0, colors[2]);
    face.addColorStop(0.35, colors[3]);
    face.addColorStop(1, colors[1]);
    ellipse(c, y, ry);
    c.fillStyle = face;
    c.fill();
    c.strokeStyle = "#ffffffbd";
    c.lineWidth = 1.7;
    c.stroke();
  }

  function layer(c, y, ry, thickness, colors, gap) {
    disc(c, y, ry, thickness, colors);
    c.save();
    ellipse(c, y, ry);
    c.clip();
    const shade = c.createLinearGradient(0, y + ry - gap - 12, 0, y + ry + 5);
    shade.addColorStop(0, "#061328d4");
    shade.addColorStop(0.67, "#0b26424a");
    shade.addColorStop(1, "#ffffff4d");
    c.fillStyle = shade;
    c.fillRect(-radius, y - ry, radius * 2, ry * 2);
    c.restore();
  }

  // Label leaders are tied to the front of the projected cylinders.
  function leader(c, x, y, endX, endY, text, isDark) {
    const sx = x * Math.cos(roll) - y * Math.sin(roll);
    const sy = y * Math.cos(roll) + x * Math.sin(roll);
    c.beginPath();
    c.moveTo(sx, sy);
    c.lineTo(endX - 18, endY);
    c.lineTo(endX + 73, endY);
    c.strokeStyle = isDark ? "#a6bfebe0" : "#516989c9";
    c.lineWidth = 1;
    c.stroke();
    c.beginPath();
    c.arc(sx, sy, 3.2, 0, tau);
    c.fillStyle = isDark ? "#8ab8ff" : "#1a55db";
    c.fill();
    c.strokeStyle = "#fff";
    c.stroke();
    c.fillStyle = isDark ? "#d4e4fa" : "#3f526c";
    c.font = "540 14px Inter, Arial, sans-serif";
    c.fillText(text, endX - 12, endY - 7);
  }

  function stack(c, ry, top, exploded, labels, isDark) {
    c.save();
    c.rotate(roll);
    const bottom = exploded ? top + 231 : top + 26;
    c.save();
    c.translate(-25, bottom + 30);
    c.scale(1.13, 0.52);
    const shadow = c.createRadialGradient(0, 0, 60, 0, 0, 262);
    shadow.addColorStop(0, isDark ? "#02060db0" : "#183d6a50");
    shadow.addColorStop(0.62, isDark ? "#050b1640" : "#3155782a");
    shadow.addColorStop(1, "#49688900");
    c.fillStyle = shadow;
    c.fillRect(-262, -262, 524, 524);
    c.restore();
    if (exploded) {
      // Bottom to top: pinned layer, Ru, reference layer, MgO, CoFeB, Ta, CoFeSiB.
      layer(c, top + 223, ry, 16, steel, 26);
      layer(c, top + 200, ry, 6, dark, 18);
      layer(c, top + 167, ry, 15, steel, 38);
      layer(c, top + 120, ry, 10, gold, 38);
      layer(c, top + 74, ry, 12, steel, 30);
      layer(c, top + 62, ry, 6, dark, 8);
    }
    disc(c, top, ry, exploded ? 53 : 26, steel);
    c.restore();
    if (labels && exploded) {
      const px = 193;
      const py = top + Math.sqrt(1 - (px / radius) ** 2) * ry;
      leader(c, px, py + 28, 271, -126, "Free layer", isDark);
      leader(c, px, py + 125, 271, -29, "MgO barrier", isDark);
      leader(
        c,
        159,
        top + 175 + ry * Math.sqrt(1 - (159 / radius) ** 2),
        271,
        109,
        "Reference",
        isDark,
      );
    }
  }

  // Cyclic in-plane hue. At the two poles the colour tends to white or black.
  const palette = [
    [19, 51, 166],
    [1, 119, 234],
    [14, 194, 224],
    [180, 236, 234],
    [255, 202, 97],
    [251, 94, 40],
    [198, 29, 61],
    [101, 42, 121],
    [19, 51, 166],
  ];
  const size = 136;
  const surface = document.createElement("canvas");
  surface.width = surface.height = size;
  const paint = surface.getContext("2d");
  const map = paint?.createImageData(size, size);
  const samples = [];
  for (let j = 0; j < size; j++) {
    for (let i = 0; i < size; i++) {
      const x = (2 * i + 1) / size - 1;
      const y = 1 - (2 * j + 1) / size;
      const r2 = x * x + y * y;
      if (r2 > 1.04) continue;
      samples.push([
        x * diskRadius,
        y * diskRadius,
        (j * size + i) * 4,
        1.07 - 0.17 * r2 + 0.09 * y,
      ]);
    }
  }

  function colourField(texture, phase, rotation) {
    const cos = Math.cos(rotation);
    const sin = Math.sin(rotation);
    const { data } = map;
    for (const [x, y, index, light] of samples) {
      const [mx, my, mz] = magnetization(
        texture,
        x * cos + y * sin,
        y * cos - x * sin,
        phase,
      );
      const hue = ((Math.atan2(my, mx) + Math.PI) * 8) / tau;
      const k = Math.min(7, Math.floor(hue));
      for (let n = 0; n < 3; n++) {
        const channel =
          palette[k][n] + (palette[k + 1][n] - palette[k][n]) * (hue - k);
        data[index + n] =
          channel * light * (1 - Math.abs(mz)) + 255 * Math.max(0, mz);
      }
      data[index + 3] = 255;
    }
    paint.putImageData(map, 0, 0);
  }

  function arrow(c, x, y, dx, dy) {
    const length = Math.hypot(dx, dy);
    if (length < 0.25) return;
    const u = dx / length,
      v = dy / length;
    const head = Math.min(6.7, length * 0.48);
    c.moveTo(x - dx * 0.48 - v * 1.05, y - dy * 0.48 + u * 1.05);
    for (const [along, side] of [
      [-head, 1.05],
      [-head, 3.4],
      [0, 0],
      [-head, -3.4],
      [-head, -1.05],
      [-length, -1.05],
    ]) {
      c.lineTo(
        x + dx * 0.52 + u * along - v * side,
        y + dy * 0.52 + v * along + u * side,
      );
    }
    c.closePath();
  }

  // Keep the stationary layers in a separate buffer while the spins move.
  const base = document.createElement("canvas");
  const underlay = base.getContext("2d");
  let previous;
  function draw(c, width, height, texture, rotation, tilt, phase, scheme) {
    const exploded = texture === "vortex";
    const labels = width > 545;
    const ry = radius * Math.sin(tilt);
    const top = exploded ? -115 : -6;
    const scale = Math.min(
      width / (labels ? 660 : 562),
      height / (2 * ry + (exploded ? 316 : 148)),
    );
    const ox = width * (labels && exploded ? 0.433 : 0.5);
    const oy = height * 0.48;
    const key = [
      c.canvas.width,
      c.canvas.height,
      width,
      height,
      texture,
      tilt,
      document.fonts.status,
      scheme,
    ].join("/");
    if (key !== previous) {
      base.width = c.canvas.width;
      base.height = c.canvas.height;
      underlay.setTransform(c.getTransform());
      underlay.translate(ox, oy);
      underlay.scale(scale, scale);
      stack(underlay, ry, top, exploded, labels, scheme === "dark");
      previous = key;
    }
    c.clearRect(0, 0, width, height);
    c.drawImage(base, 0, 0, width, height);
    c.save();
    c.translate(ox, oy);
    c.scale(scale, scale);
    c.rotate(roll);
    c.translate(0, top);
    ellipse(c, 0, ry, 2);
    c.clip();
    colourField(texture, phase, rotation);
    c.drawImage(surface, -radius, -ry, 2 * radius, 2 * ry);
    const cos = Math.cos(rotation),
      sin = Math.sin(rotation);
    const pitch = Math.sin(tilt);
    const tiltCos = Math.cos(tilt);
    c.beginPath();
    for (let j = -11; j <= 11; j++) {
      for (let i = -10; i <= 10; i++) {
        const x = (i + (j % 2) * 0.5) * 0.097;
        const y = j * 0.088;
        if (x * x + y * y > 0.92) continue;
        const [mx, my, mz] = magnetization(texture, x, y, phase);
        arrow(
          c,
          ((x * cos - y * sin) * radius) / diskRadius,
          (-(y * cos + x * sin) * ry) / diskRadius,
          (mx * cos - my * sin) * 16,
          -((my * cos + mx * sin) * pitch + mz * tiltCos) * 16,
        );
      }
    }
    c.lineJoin = "round";
    c.lineWidth = 1.15;
    c.strokeStyle = "#09264885";
    c.stroke();
    c.fillStyle = "#fffffff2";
    c.fill();
    if (texture !== "wave") {
      const orbit = (orbitRadius * radius) / diskRadius;
      c.beginPath();
      c.ellipse(0, 0, orbit, orbit * pitch, 0, 0, tau);
      c.setLineDash([3, 4]);
      c.strokeStyle = "#10294d99";
      c.stroke();
    }
    c.restore();
  }
  return { draw, available: Boolean(map && underlay) };
})();
