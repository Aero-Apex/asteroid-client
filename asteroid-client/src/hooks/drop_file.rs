fn asteroid_drop_file(game: &mut crate::game::Game<'_>, path: &std::path::Path) -> std::ops::ControlFlow<()> {
    // A schematic dropped on the window goes to schematics/, ready for #build.
    if crate::game::asteroid_baritone::dropped_file(game, path) {
        std::ops::ControlFlow::Break(())
    } else {
        std::ops::ControlFlow::Continue(())
    }
}
