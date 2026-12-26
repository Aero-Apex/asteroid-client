// CorzClient's four particle / marker modules, implemented with the native
// Horizon particle engine and the HUD projection Asteroid already uses.
//
// API evidence (H = pinned Horizon source
//   <launcher folder>/native/source/
//     9f42064c11efe7ef3e5ed2baad7ddc2a3b36eea0/):
//   * H/crates/horizon-client/src/game.rs:2441 gives every `Game` a private
//     `particles: ParticleEngine` field; injected modules are children of
//     `game::Game`, so they may use it directly.
//   * H/crates/horizon-client-render/src/particles.rs:1700 `ParticleEngine::add`
//     spawns a client-side particle at a world position with a velocity;
//     :181 `ParticleOptions::dust` gives arbitrary RGB, :188 `colored` tints
//     any vanilla type. H/crates/horizon-client-core/src/particle_type.rs
//     lists the concrete types (`Snowflake`, `CherryLeaves`, `Firefly`,
//     `Crit`, `TotemOfUndying`, `Glow`, ...).
//   * H/crates/horizon-client/src/game/native_hooks.rs:10531
//     `native_flame_particle(at, soul)` explicitly spawns a nearby vanilla
//     flame particle and asks the caller to rate-limit; the catalog helper
//     (H/native-hooks.json:148) proves spawning world particles from a native
//     client mod is supported, not just theoretical.
//   * Asteroid projects world points onto the HUD with `core::camera(g,batch)`
//     and draws with `core::fill`/`core::line` (A/render.rs:339-364). This is
//     the documented equivalent for a marker ring: a ground-space HUD circle
//     is truly world-anchored and depth-independent, which matches Corz's
//     "through walls" marker behaviour.
//
// What was REPLACED and why:
//   * The Java versions spawned custom-rendered billboards through dedicated
//     framegraph passes. Horizon has no mod-owned billboard/framegraph pass,
//     so glowing sprites become (a) real tinted vanilla particles where the
//     engine has a matching type, and (b) small projected HUD dots with a
//     soft halo for the "glow" reading. No textures or shaders are shipped.
//   * `Particles` cannot suppress vanilla crit/enchanted-hit particles: the
//     only catalog particle helper is `flame_particle` and the inbound packet
//     hook is listen-only (HORIZON-API.md §3). Custom bursts are spawned from
//     local attack/target data instead; the "hide vanilla" setting remains
//     available in the config but is inert on this platform.

use super::Game;
use crate::game::asteroid_core::{self as core, State};
use horizon_client::{hud::HudBatch, particles::{ParticleOptions, ParticleType}};
use std::{cell::RefCell, collections::VecDeque};

/// `AtmosphericParticles` presets. Corz's "Snow" and "Rose Petals" are the
/// two user-facing presets; the particle type is chosen from the pinned list
/// above. Snowflake is already a slowly falling vanilla particle, and
/// CherryLeaves / PaleOakLeaves read as petals.
const PRESETS: &[(&str, ParticleType)] = &[
    ("Snow", ParticleType::Snowflake),
    ("Rose Petals", ParticleType::CherryLeaves),
];

struct Atmosphere {
    /// The next world position to seed, in a ring around the player.
    cursor: usize,
    /// Last tick a batch was emitted; emission is rate-limited.
    last: u64,
}
struct Fireflies {
    /// Deterministic phase per firefly; positions are recomputed from the
    /// player position each frame so they never drift away.
    seeds: Vec<[f64; 4]>,
    /// Rotating index so every firefly is re-emitted over successive batches.
    cursor: usize,
    last: u64,
}
struct Bursts {
    /// (world position, colour, spawn tick) for HUD-visible spark bursts.
    sparks: VecDeque<([f64; 3], u32, u64)>,
    last_hit: u64,
    last_hp: f32,
    /// Local player health on the previous tick, to detect a totem restore.
    last_health: f32,
}
struct Circles {
    /// (world position at the jump, spawn tick) rings, expanding then fading.
    rings: VecDeque<([f64; 3], u64)>,
    was_grounded: bool,
    was_airborne: bool,
}
#[derive(Default)]
struct Rt {
    atmo: Atmosphere,
    flies: Fireflies,
    bursts: Bursts,
    circles: Circles,
}
impl Default for Atmosphere {
    fn default() -> Self {
        Self { cursor: 0, last: 0 }
    }
}
impl Default for Fireflies {
    fn default() -> Self {
        Self { seeds: Vec::new(), cursor: 0, last: 0 }
    }
}
impl Default for Bursts {
    fn default() -> Self {
        Self { sparks: VecDeque::new(), last_hit: 0, last_hp: -1.0, last_health: -1.0 }
    }
}
impl Default for Circles {
    fn default() -> Self {
        Self { rings: VecDeque::new(), was_grounded: true, was_airborne: false }
    }
}
thread_local! {
    static RT: RefCell<Rt> = RefCell::new(Rt::default());
}

/// One tick of all four modules. Called from `asteroid_core::on_tick` next to
/// the other module ticks (the world is available only while a player exists).
pub fn tick(g: &mut Game<'_>, s: &mut State) {
    let ticks = s.ticks;
    RT.with(|rt| {
        let rt = &mut *rt.borrow_mut();
        if s.on("AtmosphericParticles") {
            atmospheric(g, s, &mut rt.atmo, ticks);
        }
        if s.on("FireFly") {
            fireflies(g, s, &mut rt.flies, ticks);
        }
        if s.on("Particles") {
            bursts(g, s, &mut rt.bursts, ticks);
        } else {
            rt.bursts.sparks.clear();
        }
        if s.on("JumpCircles") {
            jump_circles(g, s, &mut rt.circles, ticks);
        } else {
            rt.circles.rings.clear();
        }
    });
}

fn player_pos(g: &Game<'_>) -> Option<[f64; 3]> {
    g.player.as_ref().map(|p| [p.position.x, p.position.y, p.position.z])
}

/// A cheap, deterministic pseudo-random in [0, 1) with no global RNG state.
fn hash(n: u64) -> f64 {
    let mut x = n.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xD1B5_4A32;
    x ^= x >> 33;
    x = x.wrapping_mul(0xFF51_AFD7_7ED5_5AAD);
    x ^= x >> 29;
    (x >> 11) as f64 / (1u64 << 53) as f64
}

/// `AtmosphericParticles`: field of slow-falling particles around the player.
/// Original: a render-pass particle field with density (`Amount`) and drift
/// (`Wind`). Here: real vanilla particles emitted at a budgeted rate with a
/// horizontal wind velocity. The `Preset` selects the vanilla particle type;
/// this is the closest the native particle engine allows without a custom
/// asset pack.
fn atmospheric(g: &mut Game<'_>, s: &State, at: &mut Atmosphere, ticks: u64) {
    let Some(base) = player_pos(g) else {
        return;
    };
    // At most one emission per three ticks, and a hard cap per batch. The
    // engine keeps particles within 32 blocks of the camera itself.
    if ticks.saturating_sub(at.last) < 3 {
        return;
    }
    at.last = ticks;
    let choice = s.c("AtmosphericParticles", "Preset");
    let ty = PRESETS
        .iter()
        .find(|(name, _)| *name == choice)
        .map(|(_, ty)| *ty)
        .unwrap_or(PRESETS[0].1);
    let amount = s.n("AtmosphericParticles", "Amount").clamp(1.0, 200.0) as u64;
    let wind = s.n("AtmosphericParticles", "Wind").clamp(-4.0, 4.0);
    // Scale emission by the density setting, with a small safety ceiling.
    let per_batch = (amount / 8).clamp(1, 12) as u64;
    for _ in 0..per_batch {
        let k = at.cursor as u64;
        at.cursor = at.cursor.wrapping_add(1);
        let a = hash(k * 4 + 1) * std::f64::consts::TAU;
        let r = 3.0 + hash(k * 4 + 2) * 17.0;
        let at_pos = [
            base[0] + a.cos() * r,
            base[1] + 1.0 + hash(k * 4 + 3) * 12.0,
            base[2] + a.sin() * r,
        ];
        let vel = [wind * 0.02, -0.01 - hash(k * 4 + 4) * 0.02, wind * 0.005];
        // `add` is the documented spawn surface; the helper only ever calls
        // this with `simple(Flame)`
        // (H/crates/horizon-client/src/game/native_hooks.rs:10531-10548).
        g.particles.add(&ParticleOptions::simple(ty), at_pos, vel);
    }
}

/// `FireFly`: glowing points drifting around the player.
/// Original: sinusoidal world billboards with trails, rainbow/theme colours.
/// Here: real `Firefly` / `Glow` particles (the vanilla engine has those types)
/// plus HUD-projected soft dots with the configured theme colour. The trail
/// and billboard rendering is replaced by the engine's own particle motion;
/// no custom texture is used.
fn fireflies(g: &mut Game<'_>, s: &State, ff: &mut Fireflies, ticks: u64) {
    let Some(base) = player_pos(g) else {
        return;
    };
    let count = s.n("FireFly", "Count").clamp(1.0, 64.0) as usize;
    if ff.seeds.len() != count {
        ff.seeds = (0..count)
            .map(|i| {
                [
                    hash(i as u64 * 7 + 1) * std::f64::consts::TAU,
                    2.0 + hash(i as u64 * 7 + 2) * 9.0,
                    hash(i as u64 * 7 + 3) * std::f64::consts::TAU,
                    0.7 + hash(i as u64 * 7 + 4) * 1.4,
                ]
            })
            .collect();
    }
    if ticks.saturating_sub(ff.last) >= 8 {
        ff.last = ticks;
        let t = ticks as f64;
        let theme = s.c("FireFly", "Theme Color");
        let (cr, cg, cb) = if theme.eq_ignore_ascii_case("rainbow") {
            let c = core::rainbow(0.0, ticks);
            (
                ((c >> 16) & 255) as f32 / 255.0,
                ((c >> 8) & 255) as f32 / 255.0,
                (c & 255) as f32 / 255.0,
            )
        } else {
            (1.0, 0.92, 0.45)
        };
        let opts = ParticleOptions::colored(
            if theme.eq_ignore_ascii_case("rainbow") { ParticleType::Glow } else { ParticleType::Firefly },
            [cr, cg, cb, 1.0],
        );
        // Re-seed a rotating handful each time so every firefly stays alive
        // without a per-frame flood (the helper asks for rate limiting).
        let n = ff.seeds.len();
        for _ in 0..4.min(n) {
            ff.cursor = (ff.cursor + 1) % n;
            let seed = ff.seeds[ff.cursor];
            let phase = t * 0.03 * seed[3] + seed[0];
            let at = [
                base[0] + phase.cos() * seed[1],
                base[1] + 1.2 + (t * 0.02 + seed[2]).sin() * 1.6,
                base[2] + phase.sin() * seed[1],
            ];
            g.particles.add(&opts, at, [0.0, 0.005, 0.0]);
        }
    }
}

/// `Particles`: hit and totem spark bursts.
/// Original: short-lived custom sparks on living hits / totem pops, with
/// `Hide Vanilla Crits` and `Through Walls`. Native Horizon cannot intercept
/// or cancel inbound crit particles (the client packet hook is read-only), so
/// `Hide Vanilla Crits` is accepted but cannot be honoured here; it is
/// documented in the setting's tooltip in `corz.rs`. The real behaviour kept
/// is a dust/critical burst at the target, drawn even when `Through Walls`
/// is set (engine particles are already drawn without an occlusion query for
/// these types) plus a HUD spark record for the "always visible" reading.
fn bursts(g: &mut Game<'_>, s: &State, b: &mut Bursts, ticks: u64) {
    let Some(eye) = g.eye_position() else {
        return;
    };
    // A local attack is the client-side signal; `mob_hit` gives the point.
    let hit = g.mob_hit();
    let fresh_hit = hit.is_some() && ticks.saturating_sub(b.last_hit) >= 3;
    if fresh_hit {
        b.last_hit = ticks;
    }
    // A target's health dropping is also a reliable hit signal when the
    // crosshair ray just missed the box.
    let hp = core::targets(g, s, 6.0, true, true, true)
        .first()
        .map_or(-1.0, |t| t.health);
    let health_drop = b.last_hp >= 0.0 && hp >= 0.0 && hp < b.last_hp;
    b.last_hp = hp;
    if !fresh_hit && !health_drop {
        return;
    }
    let at = hit
        .map(|(_, _, p)| p)
        .or_else(|| core::targets(g, s, 6.0, true, true, true).first().map(|t| t.center))
        .unwrap_or(eye);
    let amount = s.n("Particles", "Amount").clamp(1.0, 64.0) as usize;
    let lifetime = s.n("Particles", "Lifetime").clamp(1.0, 60.0);
    let size = s.n("Particles", "Size").clamp(0.1, 4.0) as f32;
    let rgb = core::rainbow(0.0, ticks);
    let r = ((rgb >> 16) & 255) as f32 / 255.0;
    let gr = ((rgb >> 8) & 255) as f32 / 255.0;
    let bl = (rgb & 255) as f32 / 255.0;
    let opts = ParticleOptions::dust([r, gr, bl], size);
    for i in 0..amount {
        let k = ticks * 131 + i as u64;
        let a = hash(k * 3 + 1) * std::f64::consts::TAU;
        let u = hash(k * 3 + 2) * 2.0 - 1.0;
        let speed = 0.04 + hash(k * 3 + 3) * 0.12;
        let vel = [a.cos() * speed, u * speed, a.sin() * speed];
        g.particles.add(&opts, at, vel);
    }
    // A totem restore is a sharp rise in the local player's health. The
    // packet-level totem event lives in `asteroid_pvp`'s private thread-local
    // queue, so health is the client-side signal available here.
    let health = g.player.as_ref().map_or(-1.0, |p| p.health.health());
    let totem_pop = b.last_health >= 0.0 && health > b.last_health + 3.0;
    b.last_health = health;
    if totem_pop {
        let totem = ParticleOptions::simple(ParticleType::TotemOfUndying);
        for i in 0..amount.min(24) {
            let a = i as f64 * std::f64::consts::TAU / amount.max(1) as f64;
            g.particles.add(&totem, at, [a.cos() * 0.08, 0.12, a.sin() * 0.08]);
        }
    }
    if s.b("Particles", "Through Walls") {
        b.sparks.push_back((at, rgb, ticks + lifetime as u64));
    }
    while b.sparks.len() > 48 {
        b.sparks.pop_front();
    }
}

/// `JumpCircles`: a ring marker when the player jumps and lands.
/// Original: an expanding world-space ring drawn by the render pass. Native
/// Horizon has no generic line/ring primitive for client mods, so this is
/// implemented as (1) a ring of real dust particles placed at the feet on the
/// jump/land frame, and (2) a projected HUD ellipse that expands and fades,
/// drawn at that world position. HUD circles match Corz's through-walls
/// marker behaviour and use the existing projection helpers.
fn jump_circles(g: &mut Game<'_>, s: &State, c: &mut Circles, ticks: u64) {
    let Some(pos) = player_pos(g) else {
        return;
    };
    let grounded = g.player.as_ref().is_some_and(|p| p.ground.on_ground);
    let rising = g.player.as_ref().is_some_and(|p| p.velocity.y > 0.05);
    let jumped = c.was_grounded && !grounded && rising;
    let landed = c.was_airborne && grounded;
    c.was_grounded = grounded;
    c.was_airborne = !grounded;
    if jumped || landed {
        c.rings.push_back((pos, ticks));
        let color = core::rainbow(0.0, ticks);
        let r = ((color >> 16) & 255) as f32 / 255.0;
        let gr = ((color >> 8) & 255) as f32 / 255.0;
        let bl = (color & 255) as f32 / 255.0;
        let opts = ParticleOptions::dust([r, gr, bl], 0.6);
        for i in 0..24 {
            let a = i as f64 * std::f64::consts::TAU / 24.0;
            let at = [pos[0] + a.cos() * 0.45, pos[1] + 0.06, pos[2] + a.sin() * 0.45];
            g.particles.add(&opts, at, [a.cos() * 0.02, 0.01, a.sin() * 0.02]);
        }
    }
    while c.rings.len() > 8 {
        c.rings.pop_front();
    }
}

/// HUD companion for the particles that must read as "glowing points" and
/// through-walls rings. Called from `asteroid_render::hud` alongside the other
/// world overlays; all four modules are checked again so callers only need
/// this one function.
pub fn hud(g: &mut Game<'_>, s: &mut State, batch: &mut HudBatch) {
    let Some(cam) = core::camera(g, batch) else {
        return;
    };
    RT.with(|rt| {
        let rt = &*rt.borrow();
        let ticks = s.ticks;
        if s.on("JumpCircles") {
            for (pos, born) in &rt.circles.rings {
                let age = ticks.saturating_sub(*born) as f32;
                if age > 14.0 {
                    continue;
                }
                let radius = 0.45 + age * 0.22;
                let alpha = ((1.0 - age / 14.0) * 210.0) as u32;
                let color = (alpha << 24) | core::rainbow(0.0, *born);
                ellipse(g, batch, &cam, *pos, radius as f64, color);
            }
        }
        if s.on("Particles") {
            for (pos, color, until) in &rt.bursts.sparks {
                if ticks >= *until {
                    continue;
                }
                if let Some((x, y)) = cam.project(*pos) {
                    core::fill(g, batch, x - 2.0, y - 2.0, 4.0, 4.0, *color);
                }
            }
        }
        if s.on("FireFly") {
            // Projected halo at the same positions the engine spawns its
            // `Firefly`/`Glow` particles at, so the "glowing point" reads
            // even when the particle is occluded or thinned by the video
            // settings. Positions are recomputed from the player each frame.
            let Some(base) = player_pos(g) else {
                return;
            };
            let t = ticks as f64;
            for seed in &rt.flies.seeds {
                let phase = t * 0.03 * seed[3] + seed[0];
                let at = [
                    base[0] + phase.cos() * seed[1],
                    base[1] + 1.2 + (t * 0.02 + seed[2]).sin() * 1.6,
                    base[2] + phase.sin() * seed[1],
                ];
                let Some((x, y)) = cam.project(at) else {
                    continue;
                };
                let halo = core::rainbow(seed[0], ticks);
                core::fill(g, batch, x - 1.0, y - 1.0, 2.0, 2.0, 0xFF_00_0000 | halo);
                core::fill(g, batch, x - 3.0, y - 3.0, 6.0, 1.0, 0x55_00_0000 | halo);
                core::fill(g, batch, x - 3.0, y + 2.0, 6.0, 1.0, 0x55_00_0000 | halo);
            }
        }
    });
}

/// A world-space circle, projected into a HUD ellipse at `pos`.
fn ellipse(g: &Game<'_>, batch: &mut HudBatch, cam: &core::Cam, pos: [f64; 3], radius: f64, argb: u32) {
    const STEPS: usize = 24;
    for i in 0..STEPS {
        let a0 = i as f64 * std::f64::consts::TAU / STEPS as f64;
        let a1 = (i + 1) as f64 * std::f64::consts::TAU / STEPS as f64;
        let p0 = cam.project([pos[0] + a0.cos() * radius, pos[1] + 0.06, pos[2] + a0.sin() * radius]);
        let p1 = cam.project([pos[0] + a1.cos() * radius, pos[1] + 0.06, pos[2] + a1.sin() * radius]);
        if let (Some(a), Some(b)) = (p0, p1) {
            core::line(g, batch, a, b, 1.5, argb);
        }
    }
}
