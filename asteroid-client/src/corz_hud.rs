// CorzClient compatibility: the four small HUD features that have a real
// native equivalent (custom crosshair, biome heat readout, fake stat lines and
// the client info line). Original Rust code: no Java source, no third-party
// assets and no network calls. This is an unofficial remake and carries no
// endorsement from Horizon or CorzClient.
//
// Called from the existing `native_hud` hook, after the other Asteroid
// overlays. Every feature is gated by its module's on/off state. The settings
// are the ones the generated Corz layer already gives these modules, plus a
// few optional ones (Shape/Size/Gap/Thickness/Colour, Mode, Text) that are
// picked up automatically if they are ever added to the module definitions.
use super::Game;
use crate::game::asteroid_core::{self as core, State, fill, line, text_k};
use horizon_client::hud::HudBatch;

// ------------------------------------------------------------ shared helpers

/// `#RRGGBB`, `RRGGBB` or a short colour name -> `0xRRGGBB`.
/// `None` means "not configured", so callers fall back to the theme accent.
fn rgb(value: &str) -> Option<u32> {
    let s = value.trim();
    let hex = s.strip_prefix('#').unwrap_or(s);
    if hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return u32::from_str_radix(hex, 16).ok();
    }
    match s.to_ascii_lowercase().as_str() {
        "red" => Some(0xFF_55_55),
        "orange" => Some(0xFF_AA_55),
        "yellow" => Some(0xFF_D7_00),
        "green" => Some(0x55_FF_55),
        "cyan" => Some(0x55_FF_FF),
        "blue" => Some(0x55_AA_FF),
        "purple" => Some(0xB0_70_FF),
        "white" => Some(0xFF_FF_FF),
        "black" => Some(0x20_20_20),
        _ => None,
    }
}

/// A small dark chip, like the other Asteroid HUD panels.
fn chip(g: &Game<'_>, batch: &mut HudBatch, x: f32, y: f32, w: f32, h: f32, accent: u32) {
    fill(g, batch, x, y, w, h, 0xB8_10_0A_14);
    fill(g, batch, x, y, 2.0, h, 0xFF000000 | accent);
}

// ------------------------------------------------------------ CustomCrosshair

/// Line segments for the chosen crosshair shape, in GUI pixels.
fn crosshair_arms(shape: &str, cx: f32, cy: f32, gap: f32, len: f32) -> Vec<((f32, f32), (f32, f32))> {
    let outer = gap + len;
    if shape.eq_ignore_ascii_case("dot") {
        return Vec::new();
    }
    if shape.eq_ignore_ascii_case("circle") {
        let r = gap + len * 0.5;
        const N: usize = 20;
        let mut arms = Vec::with_capacity(N);
        for i in 0..N {
            let a = i as f32 * std::f32::consts::TAU / N as f32;
            let b = (i + 1) as f32 * std::f32::consts::TAU / N as f32;
            arms.push((
                (cx + r * a.cos(), cy + r * a.sin()),
                (cx + r * b.cos(), cy + r * b.sin()),
            ));
        }
        return arms;
    }
    if shape.eq_ignore_ascii_case("cross") || shape.eq_ignore_ascii_case("x") {
        let d = std::f32::consts::FRAC_1_SQRT_2;
        let (a, b) = (gap * d, outer * d);
        return vec![
            ((cx + a, cy + a), (cx + b, cy + b)),
            ((cx - a, cy - a), (cx - b, cy - b)),
            ((cx + a, cy - a), (cx + b, cy - b)),
            ((cx - a, cy + a), (cx - b, cy + b)),
        ];
    }
    // "Plus" is the default.
    vec![
        ((cx, cy - gap), (cx, cy - outer)),
        ((cx, cy + gap), (cx, cy + outer)),
        ((cx - gap, cy), (cx - outer, cy)),
        ((cx + gap, cy), (cx + outer, cy)),
    ]
}

/// Draws our crosshair at the screen centre. The vanilla sprite is still
/// drawn by the game, but our black-rimmed shape is painted over it.
fn crosshair(g: &Game<'_>, s: &State, batch: &mut HudBatch) {
    let shape = s.c("CustomCrosshair", "Shape");
    let size = s.n("CustomCrosshair", "Size") as f32;
    let gap_setting = s.n("CustomCrosshair", "Gap") as f32;
    let thick_setting = s.n("CustomCrosshair", "Thickness") as f32;
    let len = if size > 0.0 { size.clamp(1.0, 24.0) } else { 6.0 };
    let gap = if gap_setting > 0.0 { gap_setting.clamp(0.0, 16.0) } else { 4.0 };
    let thick = if thick_setting > 0.0 { thick_setting.clamp(0.5, 8.0) } else { 1.5 };
    let colour = rgb(s.t("CustomCrosshair", "Colour")).unwrap_or_else(|| core::accent(s));
    let argb = 0xFF000000 | colour;
    let (cx, cy) = (batch.width * 0.5, batch.height * 0.5);

    for (a, b) in crosshair_arms(shape, cx, cy, gap, len) {
        line(g, batch, a, b, thick + 2.0, 0xFF_00_00_00);
        line(g, batch, a, b, thick, argb);
    }
    let dot = shape.eq_ignore_ascii_case("dot");
    if dot {
        fill(g, batch, cx - len * 0.5 - 1.0, cy - len * 0.5 - 1.0, len + 2.0, len + 2.0, 0xFF_00_00_00);
        fill(g, batch, cx - len * 0.5, cy - len * 0.5, len, len, argb);
    }
    if dot || s.b("CustomCrosshair", "CenterDot") {
        let d = thick + 1.0;
        fill(g, batch, cx - d * 0.5, cy - d * 0.5, d, d, argb);
    }
}

// ------------------------------------------------------------ HeatColor

/// Relative warmth of a block that is being looked at.
fn block_heat(block: &str) -> Option<f32> {
    let name = block.rsplit(':').next().unwrap_or(block);
    Some(match name {
        "lava" | "flowing_lava" => 4.0,
        "fire" | "soul_fire" => 3.2,
        "magma_block" => 2.6,
        "campfire" | "soul_campfire" => 2.2,
        "furnace" | "blast_furnace" | "smoker" | "lit_furnace" => 1.8,
        "torch" | "soul_torch" | "lantern" | "soul_lantern" | "glowstone" | "sea_lantern" => 1.4,
        _ => return None,
    })
}

/// Vanilla-like biome temperature, used when no heat source is targeted.
fn biome_temp(biome: &str) -> f32 {
    let name = biome.rsplit(':').next().unwrap_or(biome);
    if name.contains("desert") || name.contains("badlands") || name.contains("nether")
        || name.contains("warped") || name.contains("crimson") || name.contains("soul_sand") {
        2.0
    } else if name.contains("savanna") {
        1.6
    } else if name.contains("jungle") || name.contains("swamp") {
        1.4
    } else if name.contains("end") || name.contains("ocean") || name.contains("river")
        || name.contains("beach") || name.contains("plains") {
        0.8
    } else if name.contains("snow") || name.contains("ice") || name.contains("frozen")
        || name.contains("taiga") || name.contains("grove") || name.contains("peak") {
        0.1
    } else {
        0.8
    }
}

/// Cold -> blue, mild -> green, warm -> yellow, hot -> red.
fn temp_colour(t: f32) -> u32 {
    if t < 0.5 { 0x66_AA_FF }
    else if t < 1.2 { 0x77_DD_77 }
    else if t < 1.8 { 0xFF_D7_55 }
    else { 0xFF_66_44 }
}

/// A compact temperature readout just below the crosshair. It reads the
/// looked-at block when there is one (and it is warm); otherwise the biome at
/// the player's feet / the targeted block.
fn heat(g: &Game<'_>, s: &State, batch: &mut HudBatch) {
    let mode = s.c("HeatColor", "Mode");
    let mut pos = g.player.as_ref().map(|p| {
        [p.position.x.floor() as i32, p.position.y.floor() as i32, p.position.z.floor() as i32]
    });
    let mut target: Option<String> = None;
    if !mode.eq_ignore_ascii_case("player") {
        if let Some(hit) = g.pick() {
            pos = Some(hit.pos);
            target = Some(core::block_name(g, hit.pos).to_string());
        }
    }
    let Some(pos) = pos else { return; };

    let biome = core::biome_at(g, pos).unwrap_or_default();
    let hot = target.as_deref().and_then(block_heat);
    let (temp, label) = match hot {
        Some(t) => (t, core::pretty(target.as_deref().unwrap_or("minecraft:lava"))),
        None => (biome_temp(&biome), core::pretty(&biome)),
    };
    let colour = temp_colour(temp);
    let line_text = if label.is_empty() {
        format!("Heat {temp:.1}")
    } else {
        format!("Heat {temp:.1}  {label}")
    };
    let k = 0.75;
    let w = crate::game::asteroid_core::text_width(g, &line_text) * k;
    let (cx, cy) = (batch.width * 0.5, batch.height * 0.5 + 16.0);
    fill(g, batch, cx - w * 0.5 - 6.0, cy - 1.0, 4.0, 9.0, 0xFF000000 | colour);
    text_k(g, batch, &line_text, cx - w * 0.5, cy, colour, k);
}

// ------------------------------------------------------------ FakeStats

/// Cosmetic stat lines. The five booleans from the generated Corz settings
/// choose which rows appear; the values are stable, locally derived numbers
/// (seeded by the session name and nudged by the world clock) so they never
/// claim to be server-authoritative statistics.
fn fake_stats(g: &Game<'_>, s: &State, batch: &mut HudBatch) {
    let name = g.remote.as_ref().map(|r| r.profile_name.clone())
        .unwrap_or_else(|| "player".to_owned());
    let seed = name.bytes().fold(7u32, |a, b| a.wrapping_mul(33).wrapping_add(b as u32));
    let rnd = |n: u32| (seed % n) as f64;
    let day = g.world.day_time.max(0) as u64;
    let money = format!("${:.0}", rnd(50_000) + (day / 24_000) as f64 * 250.0);
    let shards = format!("{}", rnd(600) as u64 + day / 12_000);
    let kills = format!("{}", rnd(900) as u64 + day / 24_000);
    let deaths = format!("{}", rnd(40) as u64 + day / 48_000);
    let secs = s.ticks / 20;
    let playtime = format!("{}:{:02}:{:02}", secs / 3600, (secs / 60) % 60, secs % 60);
    let rows = [
        ("Money", s.b("FakeStats", "Money"), money),
        ("Shards", s.b("FakeStats", "Shards"), shards),
        ("Kills", s.b("FakeStats", "Kills"), kills),
        ("Deaths", s.b("FakeStats", "Deaths"), deaths),
        ("Playtime", s.b("FakeStats", "Playtime"), playtime),
    ];
    let on: Vec<&(&'static str, bool, String)> = rows.iter().filter(|(_, en, _)| *en).collect();
    if on.is_empty() {
        return;
    }
    let k = 0.75;
    let accent = core::accent(s);
    let w = 78.0;
    let h = 11.0 + on.len() as f32 * 9.0;
    let (x, y) = (3.0, batch.height - h - 32.0);
    chip(g, batch, x, y, w, h, accent);
    text_k(g, batch, "Fake Stats", x + 5.0, y + 2.0, 0xFF_FF_FF, k);
    for (i, (label, _, value)) in on.iter().enumerate() {
        let ry = y + 11.0 + i as f32 * 9.0;
        text_k(g, batch, *label, x + 5.0, ry, 0xA0_9A_A8, k);
        let vw = crate::game::asteroid_core::text_width(g, value) * k;
        text_k(g, batch, value, x + w - vw - 4.0, ry, 0xFF000000 | accent, k);
    }
}

// ------------------------------------------------------------ License

/// Short, honest identity line. The description can be overridden with the
/// module's optional `Text` setting, but the default is always our own brand.
fn license(g: &Game<'_>, s: &State, batch: &mut HudBatch) {
    let custom = s.t("License", "Text");
    let text = if custom.is_empty() {
        format!(
            "{} v{} - unofficial client; no endorsement from Horizon or CorzClient",
            core::NAME, core::VERSION
        )
    } else {
        custom.to_owned()
    };
    let k = 0.7;
    let w = crate::game::asteroid_core::text_width(g, &text) * k;
    let x = (batch.width - w) * 0.5;
    let y = batch.height - 46.0;
    fill(g, batch, x - 3.0, y - 1.0, w + 6.0, 9.0, 0x90_00_00_00);
    text_k(g, batch, &text, x, y, 0xC0_E0_E0_E0, k);
}

// ------------------------------------------------------------ entry point

/// Called from the HUD hook. `State` is only read; these are pure overlays.
pub fn hud(g: &mut Game<'_>, s: &mut State, batch: &mut HudBatch) {
    if s.gui.open {
        return;
    }
    if s.on("CustomCrosshair") {
        crosshair(g, s, batch);
    }
    if s.on("HeatColor") {
        heat(g, s, batch);
    }
    if s.on("FakeStats") {
        fake_stats(g, s, batch);
    }
    if s.on("License") {
        license(g, s, batch);
    }
}
