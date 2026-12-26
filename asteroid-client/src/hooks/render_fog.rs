fn asteroid_render_fog(fog: &mut mod_api::client::fog::FogData) {
    crate::game::asteroid_extra::apply_fog(fog);
}
