/**
 * @schema 2.11
 * @input year: number = 2026
 * @input month: number(min=1, max=12) = 3
 * @input accent: color = #2563EB
 * @input startMonday: boolean = true
 */
const { year, month, accent, startMonday } = pencil.input;
const days = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const labels = startMonday ? days : [days[6], ...days.slice(0, 6)];
// day of week by Zeller-like arithmetic (no Date in scripts)
function weekday(y, m, d) {
  const t = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
  if (m < 3) y -= 1;
  return (y + Math.floor(y / 4) - Math.floor(y / 100) + Math.floor(y / 400) + t[m - 1] + d) % 7; // 0 = Sunday
}
const isLeap = (y) => (y % 4 === 0 && y % 100 !== 0) || y % 400 === 0;
const lengths = [31, isLeap(year) ? 29 : 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
const first = weekday(year, month, 1);
const offset = startMonday ? (first + 6) % 7 : first;
const cols = 7, header = 28;
const cw = pencil.width / cols;
const rows = Math.ceil((offset + lengths[month - 1]) / cols);
const ch = (pencil.height - header) / rows;
const out = labels.map((name, i) => ({
  type: "text", name: `Label ${name}`, x: i * cw, y: 4, width: cw, content: name.toUpperCase(),
  fontSize: 11, fontWeight: "600", textAlign: "center", fill: "#64748B", textGrowth: "fixed-width",
}));
for (let d = 1; d <= lengths[month - 1]; d++) {
  const cell = offset + d - 1;
  const [r, c] = [Math.floor(cell / cols), cell % cols];
  const weekend = startMonday ? c >= 5 : c === 0 || c === 6;
  out.push({
    type: "frame", name: `Day ${String(d).padStart(2, "0")}`,
    x: c * cw + 2, y: header + r * ch + 2, width: cw - 4, height: ch - 4, cornerRadius: 6,
    fill: d === 1 ? accent : weekend ? "#F1F5F9" : "#FFFFFF",
    stroke: { thickness: 1, fill: "#E2E8F0" },
    children: [{ type: "text", content: `${d}`, x: 6, y: 4, fontSize: 12, fill: d === 1 ? "#FFFFFF" : "#0F172A" }],
  });
}
return out;
