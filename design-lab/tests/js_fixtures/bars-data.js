/**
 * @schema 2.11
 * @input data: string = "Jan:12,Feb:19,Mar:7,Apr:23,May:15,Jun:28"
 * @input barColor: color = #10B981
 * @input showValues: boolean = true
 * @input sort: enum("none", "asc", "desc") = "none"
 */
const { data, barColor, showValues, sort } = pencil.input;
const rows = data.split(",").map((pair) => pair.trim().split(":")).filter(([k, v]) => k && !isNaN(Number(v)))
  .map(([label, value]) => ({ label, value: Number(value) }));
if (sort !== "none") rows.sort((a, b) => (sort === "asc" ? a.value - b.value : b.value - a.value));
const max = Math.max(...rows.map((r) => r.value), 1);
const pad = { top: 16, right: 12, bottom: 28, left: 36 };
const W = pencil.width - pad.left - pad.right, H = pencil.height - pad.top - pad.bottom;
const step = W / rows.length, bw = step * 0.64;
const nice = (m) => { const p = 10 ** Math.floor(Math.log10(m)); return Math.ceil(m / p) * p; };
const top = nice(max);
const ticks = Array.from({ length: 5 }, (_, i) => (top / 4) * i);
const nodes = ticks.flatMap((t) => {
  const y = pad.top + H - (t / top) * H;
  return [
    { type: "line", x: pad.left, y, width: W, height: 0, stroke: { thickness: 1, fill: "#E5E7EB" } },
    { type: "text", content: t.toLocaleString("en-US"), x: 0, y: y - 7, width: pad.left - 6, textAlign: "right", fontSize: 10, fill: "#6B7280", textGrowth: "fixed-width" },
  ];
});
rows.forEach(({ label, value }, i) => {
  const h = (value / top) * H, x = pad.left + i * step + (step - bw) / 2;
  nodes.push({ type: "rectangle", name: label, x, y: pad.top + H - h, width: bw, height: h, fill: barColor, cornerRadius: [4, 4, 0, 0] });
  nodes.push({ type: "text", content: label, x: x - 8, y: pad.top + H + 8, width: bw + 16, textAlign: "center", fontSize: 10, textGrowth: "fixed-width" });
  if (showValues) nodes.push({ type: "text", content: String(value), x, y: pad.top + H - h - 14, width: bw, textAlign: "center", fontSize: 10, textGrowth: "fixed-width" });
});
return nodes;
