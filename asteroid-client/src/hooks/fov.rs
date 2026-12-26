fn asteroid_fov(modifier: &mut f32) {
    // With Freecam out the body's sprinting does not zoom the camera.
    if crate::game::asteroid_core::with(|s| s.on("Freecam")).unwrap_or(false) {
        *modifier = 1.0;
    }
}
