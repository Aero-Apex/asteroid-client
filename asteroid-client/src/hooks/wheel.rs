fn asteroid_wheel(game: &crate::game::Game<'_>, accumulated: [i32; 2], canceled: &mut bool) {
    crate::game::asteroid_core::on_wheel(game, accumulated[1] as f32, canceled);
}
