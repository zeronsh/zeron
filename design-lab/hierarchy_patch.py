"""Index immutable drawing clusters and refine the visible region by error."""

from pathlib import Path

HERE = Path(__file__).parent

CANVAS = [
    (
        "struct PaintPlan {",
        (HERE / "detail.rs").read_text()
        + """
struct PaintPlan {
    geometry: DetailTree,
    labels: DetailTree,""",
    ),
    (
        "let plan = Arc::new(PaintPlan {",
        """let plan = Arc::new(PaintPlan {
            geometry: DetailTree::commands(canvas),
            labels: DetailTree::labels(canvas, true, boxes),""",
    ),
    (
        """    for layer in &plan.layers {
        let drawn = layer.commands.clone().filter(|&i| !within(&skip, i))
            .map(|i| &canvas.commands()[i]);""",
        """    // Convert this tile to scene coordinates including the AA fringe.
    let x = at.origin.0 as f32 - view.x*scale;
    let y = at.origin.1 as f32 - view.y*scale;
    let area = [(x-3.)/zoom,(y-3.)/zoom,(x+w+3.)/zoom,(y+h+3.)/zoom];
    let commands = plan.geometry.visible(area);
    let labels = plan.labels.visible(area);
    let (mut ci,mut ti)=(0,0);
    for layer in &plan.layers {
        let end=ci+commands[ci..].partition_point(|&i|i<layer.commands.end);
        let drawn=commands[ci..end].iter().copied().filter(|&i|!within(&skip,i))
            .map(|i| &canvas.commands()[i]);
        ci=end;""",
    ),
    (
        """        for index in layer.texts.clone() {
            if within(&skip_texts, index) {""",
        """        let end=ti+labels[ti..].partition_point(|&i|i<layer.texts.end);
        let local=&labels[ti..end];
        ti=end;
        for &index in local {
            if within(&skip_texts, index) {""",
    ),
]

TILES = [
    (
        "    viewport: [f32; 6],",
        """    viewport: [f32; 6],
    detail: Option<(DetailTree,DetailTree)>,""",
    ),
    (
        "            viewport: [0.; 6],",
        "            viewport: [0.; 6],\n            detail: None,",
    ),
    (
        "            p.failed.clear();",
        "            p.detail=None;\n            p.failed.clear();",
    ),
    (
        "    fn cancel_all(&mut self) {",
        (HERE / "refinement.rs").read_text() + "\n    fn cancel_all(&mut self) {",
    ),
    (
        "            let bits = view.scale.to_bits();\n            let level",
        """            let cut = if preview {
                p.refinement(at, &cells, &self.text, previous, camera, size)
            } else { Vec::new() };
            let bits = view.scale.to_bits();
            let level""",
    ),
    (
        "            for cell in cells.iter().chain(&ring) {",
        """            let mut visible=0;
            for (index,cell) in cells.iter().chain(&ring).enumerate() {
                if !cut.is_empty() && cut[index].1 != at { continue; }""",
    ),
    (
        "                wanted.push(task.clone());\n            }\n            let visible = wanted.len().min(cells.iter().filter(|c| !made(c)).count());",
        """                wanted.push(task.clone());
                visible+=usize::from(index<cells.len());
            }
            if !cut.is_empty() {
                let mut parents=std::collections::HashSet::new();
                let mut priority=HashMap::new();
                for (cell,&(rank,idx,parent)) in cells.iter().zip(&cut) {
                    if idx==usize::MAX { continue; }
                    let layer=&p.levels[idx];
                    let tile=if idx==at {*cell} else {parent};
                    let key=(layer.view.scale.to_bits(),tile.0,tile.1);
                    priority.entry(key).and_modify(|v:&mut i32|*v=(*v).max(rank)).or_insert(rank);
                    if idx==at || !parents.insert(key) || layer.tiles.get(&tile).is_some_and(|t|!t.stale)
                        || p.failed.contains(&key) {continue;}
                    let task=p.tasks.entry(key).or_insert_with(||Arc::new(Task{
                        key,canvas:canvas.clone(),view:layer.view,scale,region:region(tile),
                        fonts:fonts.clone(),claimed:AtomicBool::new(false),done:AtomicBool::new(false),
                        cancel: Arc::default(), landed:p.landed.clone(),
                    }));
                    wanted.push(task.clone());
                }
                visible=wanted.len();
                wanted.sort_by_key(|task| std::cmp::Reverse(priority[&task.key]));
            }""",
    ),
]

TILES += [
    (
        "const MAX_LEVELS: usize = 6;",
        """// Room for the current cut, both parents and the next focal tile.
const MAX_LEVELS: usize = 12;""",
    ),
    (
        "        if current.is_none() {\n                p.levels.insert(",
        """        // Keep a few slots available for the adaptive cut. Drop cold
        // levels only, preserving the current view and last presentation.
        if preview {
            while p.levels.len() > MAX_LEVELS - 4 {
                let Some((old, _)) = p.levels.iter().enumerate()
                    .filter(|(i,l)| Some(*i) != current && l.used.saturating_add(1) < clock)
                    .min_by_key(|(_,l)| (!l.tiles.is_empty(), l.used)) else { break };
                let level = p.levels.remove(old);
                p.bytes -= level.tiles.len() * TILE_BYTES;
                self.retired.extend(level.tiles.values().map(|t| t.image.id()));
                current = level_for(&p.levels, view, preview, scale);
            }
        }
        if current.is_none() {
                // Consistent world origin aligns all parent and child tiles.
                let view = if preview { grid_view(view, scale) } else { view };
                p.levels.insert(""",
    ),
    (
        "fn predicted_zoom(",
        """fn grid_view(v: View, scale: f32) -> View {
    if (v.x.abs()+v.y.abs())*scale < 8_000_000. {
        View { x: 0., y: 0., scale: v.scale }
    } else { v }
}

fn predicted_zoom(""",
    ),
]

TILES += [
    (
        """                let all = range.clone().all(|t| match level.tiles.get(&t) {
                    Some(tile) => ready(&p.textured, fresh, tile.image.id()),
                    None => is_empty(intersect(region(t), level.painted)),
                });
                if !all {
                    continue;
                }""",
        """                // Count uploads across the entire footprint. A projected
                // cell can overlap multiple children at the next level.
                let mut needed = 0;
                let mut any = false;
                let mut all = true;
                for t in range.clone() {
                    if let Some(tile) = level.tiles.get(&t) {
                        any |= ready(&p.textured, fresh, tile.image.id());
                        needed += usize::from(!p.textured.contains_key(&tile.image.id()));
                    } else if !is_empty(intersect(region(t), level.painted)) {
                        all = false;
                    }
                }
                if !all || fresh + needed > most {
                    // Composite available detail first. Only uncovered
                    // rectangles sample a coarser ancestor in fill_gaps.
                    if preview && any { break; }
                    continue;
                }""",
    ),
    (
        """                        fresh += usize::from(!p.textured.contains_key(&tile.image.id()));
                        p.shown.push(tile.image.id());""",
        """                        fresh += usize::from(p.textured.insert(tile.image.id(), 0).is_none());
                        p.shown.push(tile.image.id());""",
    ),
]
