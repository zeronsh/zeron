    /// Begin an isolated group (see [`Layer`]), ended by [`Canvas::end_layer`].
    /// Texts recorded inside belong to it.
    pub fn begin_layer(&mut self, layer: Layer) -> &mut Self {
        self.push(Draw::Layer(Box::new(layer)));
        self
    }
    /// Make what follows in the innermost layer, until it ends, that layer's
    /// alpha mask. The clips opened inside the layer close first (they cut
    /// its content, not its mask). False, recording nothing, outside a layer
    /// or in one that already has its mask.
    pub fn layer_mask(&mut self) -> bool {
        match self.open_layer() {
            Some(open) if !open.masked => {
                self.restores(open.clips);
                self.push(Draw::Mask);
                true
            }
            _ => false,
        }
    }
    /// End the innermost layer, closing the clips opened in it first. False,
    /// recording nothing, when none is open.
    pub fn end_layer(&mut self) -> bool {
        let Some(open) = self.open_layer() else {
            return false;
        };
        self.restores(open.clips);
        self.push(Draw::EndLayer);
        true
    }
    /// End every layer still open (a recorder does at the end of a drawing).
    pub fn close_layers(&mut self) {
        while self.end_layer() {}
    }
    /// Whether it has layers ([`Draw::Layer`]): what the renderers' layer
    /// paths look at first.
    pub fn has_layers(&self) -> bool {
        self.order.as_ref().is_some_and(|order| order.layered)
    }
    /// How many layers are open where the next command would go.
    pub fn layer_depth(&self) -> usize {
        self.order.as_ref().map_or(0, |order| order.open_layers)
    }
    /// The innermost open layer: the clips still open since
    /// it began (or since its mask), and whether it has its mask.
    /// (It scans back over the innermost layer only, and layers nest at
    /// most [`MAX_LAYER_DEPTH`] deep: ending them all stays linear.)
    fn open_layer(&self) -> Option<OpenLayer> {
        if self.layer_depth() == 0 {
            return None;
        }
        let (mut nested, mut clips, mut masked) = (0usize, 0isize, false);
        let mut segment: Option<isize> = None;
        for command in self.commands.iter().rev() {
            match command {
                Draw::EndLayer => nested += 1,
                Draw::Layer(_) if nested == 0 => {
                    let clips = segment.unwrap_or(clips).max(0) as usize;
                    return Some(OpenLayer {
                        clips,
                        masked,
                    });
                }
                Draw::Layer(_) => nested -= 1,
                Draw::Mask if nested == 0 && !masked => {
                    masked = true;
                    segment = Some(clips);
                }
                Draw::Clip { .. } if nested == 0 => clips += 1,
                Draw::Restore if nested == 0 => clips -= 1,
                _ => {}
            }
        }
        None
    }
    fn restores(&mut self, count: usize) {
        for _ in 0..count {
            self.push(Draw::Restore);
        }
    }
    /// Each layer's reach by the index of its [`Draw::Layer`] (see
    /// [`Layer::reach`]): empty without layers.
    fn layer_reaches(&self) -> Vec<Option<Rect>> {
        if !self.has_layers() {
            return Vec::new();
        }
        let mut reaches = vec![None; self.commands.len()];
        let mut open: Vec<(usize, Option<Rect>)> = Vec::new();
        let union = |a: Option<Rect>, b: Option<Rect>| match (a, b) {
            (Some(a), Some(b)) => Some(a.union(b)),
            (a, b) => a.or(b),
        };
        let close = |at: usize, content: Option<Rect>, reaches: &mut Vec<Option<Rect>>| {
            let Draw::Layer(layer) = &self.commands[at] else {
                return None;
            };
            let reach = layer.reach(content);
            reaches[at] = reach;
            reach
        };
        for (at, command) in self.commands.iter().enumerate() {
            match command {
                Draw::Layer(_) => open.push((at, None)),
                Draw::EndLayer => {
                    if let Some((start, content)) = open.pop() {
                        let reach = close(start, content, &mut reaches);
                        if let Some(parent) = open.last_mut() {
                            parent.1 = union(parent.1, reach);
                        }
                    }
                }
                _ => {
                    if let Some(top) = open.last_mut() {
                        top.1 = union(top.1, command_bounds(command));
                    }
                }
            }
        }
        while let Some((start, content)) = open.pop() {
            let reach = close(start, content, &mut reaches);
            if let Some(parent) = open.last_mut() {
                parent.1 = union(parent.1, reach);
            }
        }
        reaches
    }
