/**
 * @schema 2.11
 * @input count: number(min=1, max=40) = 12
 * @input seed: number = 3
 */
class Vec {
  constructor(x = 0, y = 0) { this.x = x; this.y = y; }
  add(o) { return new Vec(this.x + o.x, this.y + o.y); }
  scale(k) { return new Vec(this.x * k, this.y * k); }
  get length() { return Math.hypot(this.x, this.y); }
  static polar(r, a) { return new Vec(r * Math.cos(a), r * Math.sin(a)); }
  toString() { return `(${this.x.toFixed(1)}, ${this.y.toFixed(1)})`; }
}
class Shape {
  #id;
  static count = 0;
  constructor(pos, size) { this.pos = pos; this.size = size; this.#id = ++Shape.count; }
  get id() { return this.#id; }
  node() { return { type: "rectangle", name: `${this.kind} ${this.id}`, x: this.pos.x, y: this.pos.y, width: this.size, height: this.size }; }
  get kind() { return "Shape"; }
}
class Dot extends Shape {
  constructor(pos, size, color) { super(pos, size); this.color = color; }
  get kind() { return "Dot"; }
  node() { return { ...super.node(), type: "ellipse", fill: this.color }; }
}
const centre = new Vec(pencil.width / 2, pencil.height / 2);
const R = Math.min(pencil.width, pencil.height) * 0.4;
const { count, seed } = pencil.input;
const shapes = [];
for (let i = 0; i < count; i++) {
  const p = centre.add(Vec.polar(R, (i / count) * Math.PI * 2 + seed));
  shapes.push(i % 3 === 0 ? new Shape(p, 10) : new Dot(p, 8 + (i % 4) * 2, `hsl(${(i * 37) % 360}, 70%, 50%)`));
}
const out = shapes.map((s) => s.node());
out.push({ type: "text", content: `${shapes.length} shapes, first at ${shapes[0].pos}, |c| = ${centre.length.toFixed(2)}`, x: 8, y: 8 });
return out;
