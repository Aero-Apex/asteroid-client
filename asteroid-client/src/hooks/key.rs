fn asteroid_key(game: &mut crate::game::Game<'_>, key: &str, action: mod_api::KeyAction) {
    // The system repeats a held key: that is not another press.
    match action {
        mod_api::KeyAction::Press => crate::game::asteroid_core::on_key(game, key, true),
        mod_api::KeyAction::Release => crate::game::asteroid_core::on_key(game, key, false),
        mod_api::KeyAction::Repeat => crate::game::asteroid_core::on_key_repeat(game, key),
    }
}
