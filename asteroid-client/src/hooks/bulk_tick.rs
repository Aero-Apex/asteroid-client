fn asteroid_bulk_tick(game: &mut crate::game::Game<'_>, level: LevelRef) {
    crate::game::asteroid_baritone::bulk_level_tick(game, level);
}
