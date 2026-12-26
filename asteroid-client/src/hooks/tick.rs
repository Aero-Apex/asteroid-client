fn asteroid_tick(game: &mut crate::game::Game<'_>) {
    // The start of the client's tick, before it takes the clicks and moves the player: what the
    // modules press and aim at is acted on in this same tick, and `tick_end` puts the rest back.
    if !crate::game::remote::asteroid_tab::in_level(game) {
        return;
    }
    // The chat-open spoof comes first, so Baritone's own tick below sees a playing screen.
    crate::game::asteroid_baritone::spoof_begin(game);
    // Before the game's own check for losing focus: Baritone keeps the pause menu from opening.
    crate::game::asteroid_baritone::pause_guard(game);
    crate::game::asteroid_core::on_tick(game);
}
