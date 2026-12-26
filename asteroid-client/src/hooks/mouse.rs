fn asteroid_mouse(game: &mut crate::game::Game<'_>, button: MouseButton, pressed: bool) {
    let name = horizon_client::keybinds::mouse_name(button);
    crate::game::asteroid_core::on_key(game, &name, pressed);
}
