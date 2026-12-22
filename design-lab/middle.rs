    // A middle drag must capture even when it starts over a child layer.
    // Leave other auxiliary buttons and normal click handlers unchanged.
    if rare.aux_press.is_some() || rare.aux_release.is_some() {
        let press = rare.aux_press.clone();
        let release = rare.aux_release.clone();
        let vm = vm.clone();
        let actions = low.actions.clone();
        let node = handle.clone();
        let mut held = false;
        view = view.on_event(move |event| {
            if event.phase == EventPhase::Capture {
                return;
            }
            let (callback, x, y) = match event.event {
                InputEvent::PointerDown { x, y, button: PointerButton::Middle } => {
                    held = true;
                    event.capture_pointer();
                    (&press, x, y)
                }
                InputEvent::PointerUp { x, y, button: PointerButton::Middle } if held => {
                    held = false;
                    (&release, x, y)
                }
                InputEvent::PointerCancel if held => {
                    held = false;
                    (&release, 0., 0.)
                }
                _ => return,
            };
            let Some(handler) = callback else { return };
            let (lx, ly) = node.get().and_then(|h| {
                h.scene().map(|s| s.borrow().local_point(h.node(), x, y))
            }).unwrap_or((x, y));
            let m = event.pointer_modifiers();
            if let Ok(p) = vm.point_table((x, y, lx, ly),
                (m.shift, m.control, m.alt, m.meta, m.primary_shortcut()), None)
            {
                let _ = p.set("button", "middle");
                event.stop_propagation();
                run(handler, &vm, &actions, p);
            }
        });
    }
