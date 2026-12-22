/**
 * @schema 2.11
 * @input cols: number(min=1, max=12) = 6
 * @input rows: number(min=1, max=12) = 5
 * @input base: color = #6366F1
 */
const { cols, rows, base } = pencil.input;
const hex = (c) => [1, 3, 5].map((i) => parseInt(c.slice(i, i + 2), 16));
const toHex = (rgb) => "#" + rgb.map((v) => Math.max(0, Math.min(255, Math.round(v))).toString(16).padStart(2, "0")).join("").toUpperCase();
const shade = (c, k) => toHex(hex(c).map((v) => v * k));
const tile = Math.min(pencil.width / (cols + rows), pencil.height / ((cols + rows) * 0.5 + 2));
const ox = pencil.width / 2, oy = tile;
const out = [];
for (let r = 0; r < rows; r++) {
  for (let c = 0; c < cols; c++) {
    const h = tile * (0.3 + Math.random() * 1.2);
    const x = ox + (c - r) * tile / 2, y = oy + (c + r) * tile / 4;
    const pts = (arr) => "M" + arr.map(([a, b]) => `${a.toFixed(2)} ${b.toFixed(2)}`).join(" L") + " Z";
    out.push({ type: "path", name: `Top ${r}-${c}`, x: 0, y: 0, width: pencil.width, height: pencil.height,
      geometry: pts([[x, y - h], [x + tile / 2, y + tile / 4 - h], [x, y + tile / 2 - h], [x - tile / 2, y + tile / 4 - h]]), fill: shade(base, 1.15) });
    out.push({ type: "path", name: `Left ${r}-${c}`, x: 0, y: 0, width: pencil.width, height: pencil.height,
      geometry: pts([[x - tile / 2, y + tile / 4 - h], [x, y + tile / 2 - h], [x, y + tile / 2], [x - tile / 2, y + tile / 4]]), fill: shade(base, 0.8) });
    out.push({ type: "path", name: `Right ${r}-${c}`, x: 0, y: 0, width: pencil.width, height: pencil.height,
      geometry: pts([[x + tile / 2, y + tile / 4 - h], [x, y + tile / 2 - h], [x, y + tile / 2], [x + tile / 2, y + tile / 4]]), fill: shade(base, 0.6) });
  }
}
return out;
