fn asteroid_tick_end(game: &mut crate::game::Game<'_>) {
    crate::game::asteroid_movement::sent_state(game);
    crate::game::asteroid_core::after_tick(game);
    crate::game::asteroid_baritone::spoof_end(game);
}
