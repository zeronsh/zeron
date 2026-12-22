"""Paint a board's shapes and words in the order they were drawn.

`Canvas::layers` joins neighbours until 8 are left, which a window needs where
each layer is a node of its own. A board paints them all into one picture, so
there it only put covered words over the dialog that covers them, on any board
with more than 8 such overlaps. In drawing order what a part paints hangs on
nothing after it, so a change repaints where the changed parts are alone.
"""
from pathlib import Path

HERE = Path(__file__).resolve().parent

CANVAS = [
    ("            layers: canvas.layers(|_| sizes.next().unwrap_or_default()),\n",
     """            layers: match canvas.has_layers() {
                // (A blended group is painted whole: cut as the canvas says.)
                true => canvas.layers(|_| sizes.next().unwrap_or_default()),
                false => in_order(canvas),
            },
"""),
    ("struct PaintPlan {", """/// `canvas` as runs of commands, each with the texts drawn next: joined end to
/// end they are its drawing order.
fn in_order(canvas: &Canvas) -> Vec<CanvasLayer> {
    let (commands, texts) = (canvas.commands().len(), canvas.texts().len());
    let mut runs = Vec::new();
    let (mut from, mut text) = (0, 0);
    while text < texts {
        let after = canvas.text_after(text);
        let first = text;
        while text < texts && canvas.text_after(text) == after {
            text += 1;
        }
        runs.push(CanvasLayer { commands: from..after, texts: first..text });
        from = after;
    }
    if from < commands || runs.is_empty() {
        runs.push(CanvasLayer { commands: from..commands, texts: texts..texts });
    }
    runs
}
/// The first of `layers` that draws anything in view: `command` and `text` are
/// the next visible ones. (A big board has thousands, a tile sees a few.)
fn next_layer(layers: &[CanvasLayer], command: Option<usize>, text: Option<usize>) -> Option<usize> {
    let command = command.map(|c| layers.partition_point(|l| l.commands.end <= c));
    let text = text.map(|t| layers.partition_point(|l| l.texts.end <= t));
    command.into_iter().chain(text).min()
}
struct PaintPlan {"""),
    ("    for layer in &plan.layers {\n        let end=ci+", """    while let Some(at_layer) =
        next_layer(&plan.layers, commands.get(ci).copied(), labels.get(ti).copied())
    {
        let layer = &plan.layers[at_layer];
        let end=ci+"""),
    # A picture for a file or an agent, in the same order.
    ("""    let layers = canvas.layers(|_| sizes.next().unwrap_or_default());
    let clips = canvas.text_clips();
    for layer in &layers {
        pixmap = match layers.len() {
            1 => paint_into(canvas, pixmap, transform)?,
            _ => paint_into(&canvas.layer(layer), pixmap, transform)?,
        };""", """    let ordered = !canvas.has_layers();
    let layers = match ordered {
        true => in_order(canvas),
        false => canvas.layers(|_| sizes.next().unwrap_or_default()),
    };
    let clips = canvas.text_clips();
    let mut masks = Vec::new();
    for layer in &layers {
        pixmap = match layers.len() {
            1 => paint_into(canvas, pixmap, transform)?,
            _ if ordered => paint_commands(
                canvas.commands()[layer.commands.clone()].iter(),
                layer.commands.end == canvas.commands().len(),
                pixmap,
                transform,
                &mut masks,
            )?,
            _ => paint_into(&canvas.layer(layer), pixmap, transform)?,
        };"""),
]

TILES = [
    ("""    if first + last < a.len().max(b.len()) && new.rasters_text()
        && (!old""", """    // (Blended groups alone: any other drawing is painted in its order.)
    if first + last < a.len().max(b.len()) && new.rasters_text()
        && (old.has_layers() || new.has_layers())
        && (!old"""),
]

_AT = "/// A drawing whose every tile takes long to make: blurred shadows all over."
TESTS = [(_AT, (HERE / "tests/order.rs").read_text() + _AT)]
