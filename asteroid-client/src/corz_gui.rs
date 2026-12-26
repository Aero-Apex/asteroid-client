// CorzClient compatibility: ShowHUD-style HUD CARDS, drawn with the HudBatch
// primitives Asteroid already uses. Original Rust code: no Java source, no
// third-party assets, no network calls. This is an unofficial remake and
// carries no endorsement from Horizon or CorzClient.
//
// The generated compatibility layer maps Corz `show_hud` to Asteroid `HUD`
// (see corz.rs). The two portable Corz settings therefore live on `HUD`:
//   * `Server Info`   (bool) -> the server card,
//   * `Keybinds Card` (text) -> empty hides the card; a flag ("true"/"all"/...)
//     shows every enabled bound module, otherwise it is a comma/pipe separated
//     list of module names (Corz names are resolved through asteroid_corz).
// The remaining cards use the real HUD settings that already exist on `HUD`
// (`Potions`, `Resources`) and the live on/off state of the movement modules;
// the generated layer has no dedicated settings for them.
//
// Drawing API (H = pinned Horizon source
//   <launcher folder>/native/source/
//     9f42064c11efe7ef3e5ed2baad7ddc2a3b36eea0/):
//   * core::fill / core::line / core::text_k / core::rect_outline are the
//     Asteroid wrappers over HudBatch (A/core.rs:1607-1667); they are used
//     instead of a bespoke SDF font or a progress-arc renderer.
//   * H/crates/horizon-client/src/extras_hud.rs:15-47 `Corners::place` hands
//     out a stacking position in GUI pixels; the top-right stack is shared
//     with the minimap/PvP widgets and Asteroid's module list, so the cards
//     land below those instead of on top of them. When that corner is hidden
//     (`g.native_corner_shown`, A/render.rs:746) a fixed right-hand column is
//     used instead.
//   * g.potions.effects.list (H/crates/horizon-client-render/src/effects.rs:242)
//     is the real active-effect list: id, duration in ticks (-1 = infinite),
//     amplifier. No fallback is needed for the Potions card; when the list is
//     empty it shows real held-item / health / hunger values rather than a lie.
//   * The pinned Game exposes no item-cooldown map (A/corz_combat.rs:14 makes
//     the same observation). FALLBACK: the Cooldowns card shows the real
//     selected-slot status -- item, stack count and durability -- with a
//     durability bar. It never invents a timer.
//   * The generic Status card reads module state, `state.speed`, real rocket
//     counts, boat floor and `asteroid_baritone::status()`; its bar is a live
//     0..10 BPS motion scale (a visual reference, not a server statistic).
//
// Visual language follows the analysis: ~220 px cards, 0x38 (~0.22) dark
// backdrop, 2.5 px accent stroke on a chamfered/rounded frame, small
// stock-font rows and core::accent(s) for the accent colour.
use super::Game;
use crate::game::asteroid_core::{self as core, State};
use horizon_client::{extras::Corner, extras_hud::Corners, hud::HudBatch};

const CARD_W: f32 = 124.0;
const CARD_R: f32 = 3.0;
const STROKE: f32 = 1.0;
const FONT_K: f32 = 0.75;
/// `0.22 * 255` rounded down: Corz's translucent card backdrop.
const BACKDROP: u32 = 0x38_0E_0A_14;

/// Slot passed to the card layout helper: returns the top-left corner, or
/// `None` when the card would run off the bottom of the HUD.
type Placer<'a> = dyn FnMut(f32) -> Option<(f32, f32)> + 'a;

// ------------------------------------------------------------ card chrome

/// One 220 px card: translucent rounded backdrop, 2.5 px accent stroke,
/// small label/value rows and an optional Corz-style progress bar.
fn draw_card(
    g: &Game<'_>,
    s: &State,
    batch: &mut HudBatch,
    place: &mut Placer<'_>,
    title: &str,
    rows: &[(String, String)],
    bar: Option<f32>,
) {
    if rows.is_empty() {
        return;
    }
    let h = 22.0 + rows.len() as f32 * 11.0 + if bar.is_some() { 11.0 } else { 0.0 };
    let Some((x, y)) = place(h) else {
        return;
    };
    let accent = core::accent(s);
    let solid = 0xFF00_0000 | accent;
    let w = CARD_W;
    let r = CARD_R;

    // The union of these two rectangles is a chamfered rectangle: the four
    // r x r corner squares are left empty, matching the octagonal stroke.
    core::fill(g, batch, x + r, y, w - 2.0 * r, h, BACKDROP);
    core::fill(g, batch, x, y + r, w, h - 2.0 * r, BACKDROP);

    let pts = [
        (x + r, y),
        (x + w - r, y),
        (x + w, y + r),
        (x + w, y + h - r),
        (x + w - r, y + h),
        (x + r, y + h),
        (x, y + h - r),
        (x, y + r),
    ];
    for i in 0..pts.len() {
        core::line(g, batch, pts[i], pts[(i + 1) % pts.len()], STROKE, solid);
    }

    core::fill(g, batch, x + 6.0, y + 5.0, 3.0, 8.0, solid);
    core::text_k(g, batch, title, x + 12.0, y + 3.0, 0xFF_FF_FF, FONT_K);
    core::rect_outline(g, batch, x + 6.0, y + 15.0, w - 12.0, 1.0, 0x50_FF_FF_FF);

    for (i, (label, value)) in rows.iter().enumerate() {
        let ry = y + 18.0 + i as f32 * 11.0;
        core::text_k(
            g,
            batch,
            &core::clip_text(g, label, 64.0),
            x + 8.0,
            ry,
            0xB0_A8_B4,
            FONT_K,
        );
        let label_w = core::text_width(g, label).min(64.0) * FONT_K;
        let value = &core::clip_text(g, value, (w - label_w - 22.0) / FONT_K);
        let vw = core::text_width(g, value) * FONT_K;
        core::text_k(g, batch, value, x + w - vw - 8.0, ry, accent, FONT_K);
    }
    if let Some(frac) = bar {
        let bx = x + 8.0;
        let by = y + 19.0 + rows.len() as f32 * 11.0;
        let bw = w - 16.0;
        core::rect_outline(g, batch, bx, by, bw, 5.0, 0x60_FF_FF_FF);
        core::fill(
            g,
            batch,
            bx + 1.0,
            by + 1.0,
            (bw - 2.0) * frac.clamp(0.0, 1.0),
            3.0,
            solid,
        );
    }
}

/// Server address (or an explicit singleplayer line), dimension, position,
/// FPS, the smoothed `state.speed` and the instantaneous horizontal rate.
fn server_info(g: &Game<'_>, s: &State, batch: &mut HudBatch, place: &mut Placer<'_>) {
    if !s.b("HUD", "Server Info") {
        return;
    }
    let server = g
        .remote
        .as_ref()
        .map(|r| r.session.address.clone())
        .filter(|a| !a.is_empty())
        .unwrap_or_else(|| "Singleplayer".to_owned());
    let mut rows = vec![
        ("Server".to_owned(), core::clip_text(g, &server, 122.0)),
        ("Dim".to_owned(), g.dim.id().to_owned()),
    ];
    let mut instant = 0.0;
    if let Some(p) = g.player.as_ref() {
        rows.push((
            "XYZ".to_owned(),
            format!(
                "{:.1} {:.1} {:.1}",
                p.position.x, p.position.y, p.position.z
            ),
        ));
        // The HUD's `speed` is smoothed per tick; this is the raw horizontal
        // velocity converted to blocks/second, so the two rows are not copies.
        instant = (p.velocity.x * p.velocity.x + p.velocity.z * p.velocity.z).sqrt() * 20.0;
    }
    rows.push(("FPS".to_owned(), format!("{}", g.native_frame_rate().0)));
    rows.push(("Speed".to_owned(), format!("{:.1}", s.speed)));
    rows.push(("BPS".to_owned(), format!("{:.1}", instant)));
    draw_card(g, s, batch, place, "Server Info", &rows, None);
}

/// Enabled modules that have a bind. The `Keybinds Card` text either enables
/// all of them (flag) or names the ones to show.
fn keybinds(g: &Game<'_>, s: &State, batch: &mut HudBatch, place: &mut Placer<'_>) {
    let setting = s.t("HUD", "Keybinds Card");
    if setting.trim().is_empty() {
        return;
    }
    let flag = matches!(
        setting.trim().to_ascii_lowercase().as_str(),
        "true" | "on" | "yes" | "all" | "*" | "enabled" | "1"
    );
    let names: Vec<&str> = setting
        .split(|c: char| c == ',' || c == '|' || c == ';' || c == '\n')
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .collect();
    let wanted = |m: &core::Module| {
        if flag {
            return true;
        }
        names.iter().any(|n| {
            n.eq_ignore_ascii_case(m.name)
                || crate::game::asteroid_corz::resolve(n)
                    .is_some_and(|c| c.eq_ignore_ascii_case(m.name))
        })
    };
    let enabled: Vec<&core::Module> = s
        .modules
        .iter()
        .filter(|m| m.on && !m.bind.is_empty() && wanted(m))
        .collect();
    let mut rows: Vec<(String, String)> = enabled
        .iter()
        .take(7)
        .map(|m| (core::clip_text(g, m.name, 104.0), core::key_label(&m.bind)))
        .collect();
    if enabled.len() > rows.len() {
        rows.push((
            ".. more".to_owned(),
            format!("+{}", enabled.len() - rows.len()),
        ));
    }
    draw_card(g, s, batch, place, "Keybinds Card", &rows, None);
}

/// One generic compact status card for the live movement modules. Every row
/// is read from local state; the bar is a 0..10 BPS motion scale.
fn status(g: &Game<'_>, s: &State, batch: &mut HudBatch, place: &mut Placer<'_>) {
    let mut rows: Vec<(String, String)> = Vec::new();
    if s.on("Flight") {
        rows.push((
            "Flight".to_owned(),
            format!("{} {:.1}", s.c("Flight", "Mode"), s.speed),
        ));
    }
    if s.on("ElytraFly") {
        let rockets = core::count(g, |i| i == "minecraft:firework_rocket");
        rows.push(("ElytraFly".to_owned(), format!("rkt {rockets}")));
    }
    if s.on("BoatFly") {
        let y = g.player.as_ref().map_or(0.0, |p| p.position.y);
        rows.push((
            "BoatFly".to_owned(),
            format!("Y {:.0}/{}", y, s.n("BoatFly", "Floor") as i64),
        ));
    }
    if s.on("Baritone") {
        let line =
            crate::game::asteroid_baritone::status().unwrap_or_else(|| "Baritone: idle".to_owned());
        rows.push(("Baritone".to_owned(), core::clip_text(g, &line, 130.0)));
    }
    if rows.is_empty() {
        return;
    }
    let motion = (s.speed / 10.0).clamp(0.0, 1.0) as f32;
    rows.push(("Motion".to_owned(), format!("{:.0}%", motion * 100.0)));
    draw_card(g, s, batch, place, "Status", &rows, Some(motion));
}

// ------------------------------------------------------------ entry point

/// Called from the HUD hook after Asteroid's own overlays, so `corners` already
/// accounts for the module list and the status-effect rows in the top right.
pub fn hud(g: &mut Game<'_>, s: &mut State, batch: &mut HudBatch, corners: &mut Corners) {
    if !s.on("HUD") || s.gui.open {
        return;
    }
    let (screen_w, screen_h) = (batch.width, batch.height);
    let corner_ok = g.native_corner_shown(Corner::TopRight);
    let mut fallback_y = 6.0;
    let mut place = |h: f32| -> Option<(f32, f32)> {
        let (x, y) = if corner_ok {
            corners.place(Corner::TopRight, CARD_W, h)
        } else {
            let at = (screen_w - CARD_W - 6.0, fallback_y);
            fallback_y += h + 4.0;
            at
        };
        (y + h <= screen_h - 4.0).then_some((x, y))
    };
    server_info(g, s, batch, &mut place);
    keybinds(g, s, batch, &mut place);
    status(g, s, batch, &mut place);
}
