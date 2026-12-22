/**
 * @schema 2.11
 * @input values: string = "40, 25, 20, 15"
 * @input donut: number(min=0, max=0.9) = 0.55
 * @input palette: enum("cool", "warm") = "cool"
 */
const palettes = { cool: ["#0EA5E9", "#6366F1", "#14B8A6", "#A855F7"], warm: ["#F97316", "#EF4444", "#F59E0B", "#EC4899"] };
const vals = pencil.input.values.split(/\s*,\s*/).map(parseFloat).filter(Number.isFinite);
const total = vals.reduce((a, b) => a + b, 0) || 1;
const size = Math.min(pencil.width, pencil.height);
const r = size / 2, cx = pencil.width / 2, cy = pencil.height / 2;
let start = -90;
const out = [];
vals.forEach((v, i) => {
  const sweep = (v / total) * 360;
  out.push({
    type: "ellipse", name: `Slice ${i + 1} (${Math.round((v / total) * 100)}%)`,
    x: cx - r, y: cy - r, width: size, height: size,
    startAngle: start, sweepAngle: sweep, innerRadius: pencil.input.donut,
    fill: palettes[pencil.input.palette][i % 4],
  });
  start += sweep;
});
const pct = (vals[0] / total * 100).toFixed(1).replace(/\.0$/, "");
out.push({ type: "text", content: `${pct}%`, x: cx - 40, y: cy - 12, width: 80, textAlign: "center", fontSize: 18, fontWeight: "700", textGrowth: "fixed-width" });
return out;
