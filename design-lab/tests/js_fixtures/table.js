/**
 * @schema 2.11
 * @input title: string = "Quarterly revenue"
 * @input currency: enum("USD", "EUR") = "USD"
 * @input striped: boolean = true
 */
const rows = [
  { region: "North", q1: 128400.5, q2: 133900, q3: 98000.25, q4: 151230 },
  { region: "South", q1: 88200, q2: 91000.75, q3: 102500, q4: 99900 },
  { region: "East", q1: 143000, q2: 128700, q3: 149950.5, q4: 162000 },
  { region: "West", q1: 76000, q2: 81200, q3: 79999.99, q4: 90500 },
];
const cols = ["region", "q1", "q2", "q3", "q4", "total"];
const sym = { USD: "$", EUR: "€" }[pencil.input.currency];
const fmt = (n) => sym + Math.round(n).toString().replace(/\B(?=(\d{3})+(?!\d))/g, ",");
const data = rows.map((r) => ({ ...r, total: ["q1", "q2", "q3", "q4"].reduce((s, k) => s + r[k], 0) }));
const totals = Object.fromEntries(cols.slice(1).map((k) => [k, data.reduce((s, r) => s + r[k], 0)]));
const cw = pencil.width / cols.length, rh = 28;
const out = [{ type: "text", content: pencil.input.title, x: 0, y: 0, fontSize: 16, fontWeight: "700" }];
const all = [Object.fromEntries(cols.map((c) => [c, c === "region" ? "Region" : c.toUpperCase()])), ...data, { region: "Total", ...totals }];
all.forEach((row, i) => {
  const y = 32 + i * rh;
  if (pencil.input.striped && i % 2 === 1) out.push({ type: "rectangle", x: 0, y, width: pencil.width, height: rh, fill: "#F8FAFC" });
  cols.forEach((c, j) => {
    const v = row[c];
    out.push({ type: "text", x: j * cw + 8, y: y + 7, width: cw - 16, textGrowth: "fixed-width", textAlign: j ? "right" : "left",
      content: typeof v === "number" ? fmt(v) : v, fontSize: 12, fontWeight: i === 0 || i === all.length - 1 ? "600" : "400" });
  });
});
return out;
