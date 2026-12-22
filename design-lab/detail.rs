// Ordered bounding volume hierarchy. Clusters stay in paint order. A tile
// visits only intersecting branches, including when its screen is enormous.
// Clip and restore instructions are retained even for offscreen shapes.
#[derive(Default)]
struct DetailTree {
    leaves: Vec<Detail>,
    branches: Vec<Cluster>,
}

#[derive(Clone, Copy)]
struct Detail {
    bounds: [f32; 4],
    kind: Feature,
}

#[derive(Clone, Copy)]
enum Feature {
    Flat(f32), // inset of the guaranteed rectangular interior
    Continuous,
    Edge,
    Label,
    Control,
}

struct Cluster {
    bounds: [f32; 4],
    control: bool,
    end: usize,
    span: std::ops::Range<usize>,
}

fn overlaps(a: [f32; 4], b: [f32; 4]) -> bool {
    !(a[2] < b[0] || a[3] < b[1] || a[0] > b[2] || a[1] > b[3])
}

impl DetailTree {
    fn build(leaves: Vec<Detail>) -> Self {
        let mut tree = Self {
            leaves,
            branches: Vec::new(),
        };
        if !tree.leaves.is_empty() {
            tree.split(0..tree.leaves.len());
        }
        tree
    }

    fn split(&mut self, span: std::ops::Range<usize>) -> usize {
        let id = self.branches.len();
        let mut bounds = [
            f32::INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NEG_INFINITY,
        ];
        let mut control = false;
        let mut add = |b: [f32; 4], state: bool| {
            control |= state;
            for k in 0..2 {
                bounds[k] = bounds[k].min(b[k]);
                bounds[k + 2] = bounds[k + 2].max(b[k + 2]);
            }
        };
        self.branches.push(Cluster {
            bounds: [0.; 4],
            control: false,
            end: 0,
            span: span.clone(),
        });
        if span.len() > 8 {
            let mid = span.start + span.len() / 2;
            for part in [span.start..mid, mid..span.end] {
                let child = self.split(part);
                let item = &self.branches[child];
                add(item.bounds, item.control);
            }
        } else {
            for leaf in &self.leaves[span] {
                add(leaf.bounds, matches!(leaf.kind, Feature::Control));
            }
        }
        self.branches[id].bounds = bounds;
        self.branches[id].control = control;
        self.branches[id].end = self.branches.len();
        id
    }

    fn commands(canvas: &Canvas) -> Self {
        Self::build(
            canvas
                .commands()
                .iter()
                .map(|cmd| {
                    let kind = match cmd {
                        Draw::Fill { path, .. } => match path.shape() {
                            Some(Shape::Rect { radius, .. }) => Feature::Flat(radius),
                            _ => Feature::Edge,
                        },
                        Draw::Shadow { .. } | Draw::Image { .. } => Feature::Continuous,
                        Draw::Clip { .. } | Draw::Restore => Feature::Control,
                        _ => Feature::Edge,
                    };
                    let bounds = commands_bounds(std::slice::from_ref(cmd)).unwrap_or([
                        f32::INFINITY,
                        f32::INFINITY,
                        f32::NEG_INFINITY,
                        f32::NEG_INFINITY,
                    ]);
                    Detail { bounds, kind }
                })
                .collect(),
        )
    }

    fn labels(canvas: &Canvas, conservative: bool, boxes: &[(f32, f32, (f32, f32))]) -> Self {
        Self::build(
            (0..boxes.len())
                .map(|i| Detail {
                    bounds: (if conservative
                        && canvas.text_transform(i) != zgx::affine::Affine::IDENTITY
                    {
                        None
                    } else {
                        texts_bounds(canvas, boxes, i..i + 1)
                    })
                    .unwrap_or([-f32::MAX, -f32::MAX, f32::MAX, f32::MAX]),
                    kind: Feature::Label,
                })
                .collect(),
        )
    }

    // Return indices in original order. Use a stackless traversal so the
    // query allocates only the resulting list of local paint operations.
    fn visit(&self, area: [f32; 4], controls: bool, mut hit: impl FnMut(usize, Detail) -> bool) {
        let mut at = 0;
        while at < self.branches.len() {
            let node = &self.branches[at];
            if !(controls && node.control) && !overlaps(node.bounds, area) {
                at = node.end;
                continue;
            }
            at += 1;
            if at != node.end {
                continue;
            }
            for i in node.span.clone() {
                let d = self.leaves[i];
                if (if matches!(d.kind, Feature::Control) {
                    controls
                } else {
                    overlaps(d.bounds, area)
                }) && hit(i, d)
                {
                    return;
                }
            }
        }
    }

    fn visible(&self, area: [f32; 4]) -> Vec<usize> {
        let mut ids = Vec::new();
        self.visit(area, true, |i, _| {
            ids.push(i);
            false
        });
        ids
    }

    fn importance(&self, area: [f32; 4], pixel: f32) -> u8 {
        let mut rank = 0;
        self.visit(area, false, |_, d| {
            let [x, y, r, b] = d.bounds;
            let size = (r - x).max(b - y);
            rank = rank.max(match d.kind {
                Feature::Flat(inset)
                    if x + inset <= area[0]
                        && y + inset <= area[1]
                        && r - inset >= area[2]
                        && b - inset >= area[3] =>
                {
                    1
                }
                Feature::Label if size >= pixel => 4,
                Feature::Continuous => 2,
                _ if size < pixel => 1,
                _ => 3,
            });
            rank == 4
        });
        rank
    }
}
