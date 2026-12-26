fn asteroid_movement_input(game: &crate::game::Game<'_>, keys: horizon_client::sprint::Keys) -> horizon_client::sprint::Keys {
    crate::game::asteroid_movement::movement_input(game, keys)
}
