// Asteroid Client's movement modules: Flight, Speed, Sprint, NoFall, Step,
// Spider, Jesus, BHop, AutoWalk, Sneak, SafeWalk, Parkour, NoSlow, ElytraFly,
// HighJump, LongJump, AirJump, AntiLevitation, FastClimb, Anchor,
// ReverseStep, BoatFly, GUIMove, Scaffold, and Freecam's camera. Blink and
// NoFall's packet mode hook `remote_send_state`.
use super::{Game, Screen};
use crate::game::asteroid_core::{self as core, State};
use horizon_core::geometry::Vec3;
use std::{
    cell::{Cell, RefCell},
    time::{Duration, Instant},
};
use horizon_client::{camera::CameraType, held::Source};
use winit::keyboard::KeyCode;

#[derive(Default)]
struct Rt {
    was_on_ground: bool,
    jump_was_down: bool,
    fly_ticks: u32,
    /// The height before AntiKick's step down: the player's, and the boat's.
    dip_from: Option<f64>,
    boat_dip_from: Option<f64>,
    /// Freecam's camera, apart from the body.
    freecam: Option<Freecam>,
}

// While Baritone drives, the body's aim is its own. The mouse turns this
// separate view instead, so `#goto` and `#mine` no longer glue the camera to
// the path: `apply_mouse_look` feeds it and `native_camera_pose` draws it.
thread_local! {
    static FREE_VIEW: Cell<Option<(f32, f32)>> = const { Cell::new(None) };
}

/// The mouse turns the view while Baritone owns the body's yaw and pitch.
pub fn free_view_turn(x: f64, y: f64, base: (f32, f32)) {
    FREE_VIEW.with(|c| {
        let (yaw, pitch) = c.get().unwrap_or(base);
        c.set(Some((
            yaw + (x * 0.15) as f32,
            (pitch + (y * 0.15) as f32).clamp(-90.0, 90.0),
        )));
    });
}

pub fn free_view() -> Option<(f32, f32)> {
    FREE_VIEW.with(|c| c.get())
}

pub fn clear_free_view() {
    FREE_VIEW.with(|c| c.set(None));
}
/// Freecam: a camera of its own (`native_camera_pose`). The body stays the player's:
/// it keeps its game mode and sends its movement as always, so Baritone (or anything
/// else) can walk, mine and build with it while the camera looks around.
struct Freecam {
    /// The camera's eye, yaw and pitch.
    position: [f64; 3],
    yaw: f32,
    pitch: f32,
    /// The view before Freecam: restored when it turns off.
    camera_type: CameraType,
    /// Blocks a second (the module's Speed is blocks a tick).
    speed: f64,
    /// When the camera last moved, for a frame's step.
    last: Option<Instant>,
}
thread_local! {
    static RT: RefCell<Rt> = RefCell::new(Rt::default());
}

const WALK: f64 = 0.2158;

/// Water or lava at `p`.
fn fluid_at(g: &Game<'_>, p: [i32; 3]) -> bool {
    let state = g.world.block(p[0], p[1], p[2]);
    g.res.facts().get(state).fluid != horizon_client::blocks::Fluid::None
}

/// A solid block under (x, y, z) within `depth` blocks.
fn ground_below(g: &Game<'_>, x: f64, y: f64, z: f64, depth: i32) -> bool {
    let top = (y - 0.01).floor() as i32;
    (0..depth).any(|d| core::solid(g, [x.floor() as i32, top - d, z.floor() as i32]))
}
const SPRINT: f64 = 0.2806;

/// Lets go of a key a module holds; one the player holds too stays down.
fn release_key(g: &mut Game<'_>, key: KeyCode) {
    g.keys.release(&key, Source::Mod);
}
/// Whether the player holds the mapping whose default key is `key`, on any device.
fn player_holds(g: &Game<'_>, key: KeyCode) -> bool {
    [Source::Keyboard, Source::Pad, Source::Agent].iter().any(|s| g.keys.held_by(&key, *s))
}
/// Whether what moves the body holds it: with Freecam out the player's keys move the camera,
/// and only the modules' (Baritone's, AutoWalk's) move the body.
pub fn body_holds(g: &Game<'_>, key: KeyCode) -> bool {
    if freecam_on() { g.keys.held_by(&key, Source::Mod) } else { g.movement_key_held(key) }
}

pub fn toggled(g: &mut Game<'_>, s: &mut State, name: &str, on: bool) {
    RT.with(|rt| {
        let rt = &mut *rt.borrow_mut();
        match (name, on) {
            ("Flight", false) => {
                let creative = g.creative;
                if let Some(p) = g.player.as_mut() {
                    p.flying = false;
                    p.may_fly = creative || p.spectator;
                    p.flying_speed = 0.05;
                }
            }
            ("AutoWalk", false) => release_key(g, KeyCode::KeyW),
            ("Sneak", false) => release_key(g, KeyCode::ShiftLeft),
            ("Sprint", false) => release_key(g, KeyCode::ControlLeft),
            ("Step", on) => {
                // Off again, the player's own option decides.
                let option = g.settings.auto_jump;
                if let Some(p) = g.player.as_mut() {
                    p.auto_jump_enabled = on || option;
                }
            }
            ("Freecam", true) => freecam_start(g, rt, s.n("Freecam", "Speed")),
            ("Freecam", false) => freecam_stop(g, rt),
            _ => {}
        }
    });
    let _ = s;
}

pub fn tick(g: &mut Game<'_>, s: &mut State) {
    RT.with(|rt| {
        let rt = &mut *rt.borrow_mut();
        if s.on("Freecam") {
            if rt.freecam.is_none() {
                freecam_start(g, rt, s.n("Freecam", "Speed"));
            }
            if let Some(f) = rt.freecam.as_mut() {
                f.speed = s.n("Freecam", "Speed") * 20.0;
                // The body is drawn (third person) once the camera is out of its head.
                if let Some(p) = g.player.as_ref() {
                    let eye = [p.position.x, p.position.y + f64::from(p.dimensions.eye_height), p.position.z];
                    let away = (0..3).map(|i| (f.position[i] - eye[i]).powi(2)).sum::<f64>() > 1.5 * 1.5;
                    g.camera_type = if away { CameraType::ThirdPersonBack } else { f.camera_type };
                }
            }
        } else if rt.freecam.is_some() {
            freecam_stop(g, rt);
        }
        let (forward, left, jump, sneak) = input(g, rt.freecam.is_some());
        let playing = core::playing(g);
        let yaw = g.yaw;
        let dir = if playing { core::direction(yaw, forward, left) } else { None };
        keys(g, s, forward);
        gui_move(g, s);
        rt.fly_ticks = rt.fly_ticks.wrapping_add(1);
        boat_fly(g, s, rt, dir, jump, sneak);
        let jump_edge = jump && !rt.jump_was_down;
        rt.jump_was_down = jump;
        let has_levitation = g.potions.effects.list.iter().any(|e| e.id.ends_with("levitation"));
        let using = g.using.is_some();
        let feet = core::feet(g);
        // The block the feet are in: a player standing on water is inside its
        // top block (the surface sits below the block's top edge).
        let (fluid_in, fluid_below) = match g.player.as_ref() {
            Some(p) => {
                let (x, z) = (p.position.x.floor() as i32, p.position.z.floor() as i32);
                (
                    fluid_at(g, [x, p.position.y.floor() as i32, z]),
                    fluid_at(g, [x, (p.position.y - 0.1).floor() as i32, z]),
                )
            }
            None => (false, false),
        };
        let climbing = feet.is_some_and(|f| {
            let name = core::block_name(g, f);
            name.contains("ladder") || name.contains("vine") || name.contains("scaffolding")
        });
        let in_web = feet.is_some_and(|f| core::block_name(g, f).contains("cobweb"));
        let hole_below = feet.and_then(|f| {
            (1..=3).map(|d| [f[0], f[1] - d, f[2]]).find(|p| crate::game::asteroid_combat::is_hole(g, *p))
        });
        let food = g.player.as_ref().map_or(20, |p| p.health.food.food);
        let server = core::on_server(g);
        let antikick = server && s.b("Flight", "AntiKick");
        let dip_tick = rt.fly_ticks % DIP_EVERY;
        let Some(pos) = g.player.as_ref().map(|p| p.position) else {
            return;
        };
        let vel_xz = g.player.as_ref().map(|p| (p.velocity.x, p.velocity.z)).unwrap_or_default();
        let edge_ahead = !ground_below(&*g, pos.x + vel_xz.0 * 2.0, pos.y, pos.z + vel_xz.1 * 2.0, 1);
        let drop_small = ground_below(&*g, pos.x, pos.y, pos.z, 3);
        let was_on_ground = rt.was_on_ground;
        let Some(p) = g.player.as_mut() else {
            return;
        };
        let on_ground = p.ground.on_ground;
        rt.was_on_ground = on_ground;
        let jumped = was_on_ground && !on_ground && p.velocity.y > 0.3;

        // Flight
        if s.on("Flight") {
            p.fall_distance = 0.0;
            if s.c("Flight", "Mode") == "Vanilla" {
                p.may_fly = true;
                p.flying = true;
                p.flying_speed = (0.05 * s.n("Flight", "Speed")) as f32;
            } else {
                let speed = s.n("Flight", "Speed");
                let (x, z) = dir.map_or((0.0, 0.0), |(x, z)| (x * speed, z * speed));
                let y = if jump {
                    speed * 0.6
                } else if sneak {
                    -speed * 0.6
                } else {
                    0.0
                };
                p.velocity = Vec3::new(x, y, z);
            }
        }
        // ElytraFly
        if s.on("ElytraFly") && p.fall_flying {
            let speed = s.n("ElytraFly", "Speed");
            let vert = s.n("ElytraFly", "Vertical");
            // Baritone flying a #goto steers in place of the keys.
            let (dir, jump, sneak) = match core::FLY_INPUT.with(|c| c.get()) {
                Some((x, z, v)) => ((x != 0.0 || z != 0.0).then_some((x, z)), v > 0, v < 0),
                None => (dir, jump, sneak),
            };
            let (x, z) = dir.map_or((0.0, 0.0), |(x, z)| (x * speed, z * speed));
            let y = if jump {
                vert
            } else if sneak {
                -vert
            } else {
                0.0
            };
            p.velocity = Vec3::new(x, y, z);
        }
        // Glide: a slow fall with nothing else flying the player.
        if s.on("Glide") && !on_ground && !p.fall_flying && !s.on("Flight") && !s.on("Jetpack") && p.velocity.y < 0.0 {
            p.velocity.y = p.velocity.y.max(-s.n("Glide", "Speed"));
        }
        // Jetpack: jump rises, sneak drops, nothing hovers.
        if s.on("Jetpack") && !on_ground && !p.fall_flying && !s.on("Flight") {
            let speed = s.n("Jetpack", "Speed");
            p.velocity.y = if jump {
                speed
            } else if sneak {
                -speed
            } else {
                0.0
            };
        }
        // CreativeFlight: the game's own creative flight, with the chosen speed.
        if s.on("CreativeFlight") && !s.on("Flight") {
            p.may_fly = true;
            p.flying_speed = (0.05 * s.n("CreativeFlight", "Speed")) as f32;
        }
        // AntiKick: the step down a server's flying check waits for, and then the height back.
        let own_flight = if s.on("Flight") { s.c("Flight", "Mode") == "Vanilla" } else { s.on("CreativeFlight") && p.flying };
        let hovers = if s.on("Flight") {
            antikick
        } else {
            server && (own_flight || s.on("Jetpack") && !on_ground && !p.fall_flying)
        };
        if hovers && dip_tick < 2 {
            if dip_tick == 0 {
                rt.dip_from = Some(p.position.y);
            }
            // The game's own flight adds three times its speed for a held Space.
            let lift = if own_flight && jump { f64::from(p.flying_speed) * 3.0 } else { 0.0 };
            p.velocity.y = p.velocity.y.min(-DIP) - lift;
        } else if hovers && dip_tick == 2
            && let Some(from) = rt.dip_from.take()
            && !jump
            && !sneak
        {
            let back = (from - p.position.y).clamp(0.0, 2.0 * DIP);
            // There a speed drops to 0.6 of itself each tick: in all, two and a half times the first step.
            p.velocity.y = if own_flight { back * 0.4 } else { back };
        }
        // Dolphin: a swim at the chosen speed in the way you move.
        if s.on("Dolphin") && fluid_in
            && let Some((x, z)) = dir
        {
            let speed = s.n("Dolphin", "Speed");
            p.velocity.x = x * speed;
            p.velocity.z = z * speed;
        }
        // Fish: in water, sink unless jump is held.
        if s.on("Fish") && fluid_in && !jump {
            p.velocity.y = p.velocity.y.min(-s.n("Fish", "Speed"));
        }
        // AutoSwim: in water, rise to the surface unless sneaking.
        if s.on("AutoSwim") && fluid_in && !sneak {
            p.velocity.y = p.velocity.y.max(s.n("AutoSwim", "Speed"));
        }
        // ExtraElytra: a push while gliding, up to a speed cap so it can't run away.
        if s.on("ExtraElytra") && p.fall_flying {
            let boost = s.n("ExtraElytra", "Boost");
            let h = (p.velocity.x * p.velocity.x + p.velocity.z * p.velocity.z).sqrt();
            if h > 0.0 && h < 2.5 {
                p.velocity.x *= boost;
                p.velocity.z *= boost;
            }
        }
        // SpeedHack: on the ground, a multiple of sprint speed in the way you move.
        if s.on("SpeedHack") && on_ground && !sneak
            && let Some((x, z)) = dir
        {
            let target = SPRINT * s.n("SpeedHack", "Multiplier");
            p.velocity.x = x * target;
            p.velocity.z = z * target;
        }
        // NoWeb: a cobweb doesn't hold you back.
        if s.on("NoWeb") && in_web && !p.flying
            && let Some((x, z)) = dir
        {
            p.velocity.x = x * SPRINT * 0.8;
            p.velocity.z = z * SPRINT * 0.8;
        }
        let flying = p.flying || p.fall_flying || s.on("Flight");
        // Speed and BHop
        if s.on("Speed") && !flying && !sneak {
            if let Some((x, z)) = dir {
                let target = SPRINT * s.n("Speed", "Speed");
                let strafe = s.c("Speed", "Mode") == "Strafe";
                if on_ground || strafe {
                    let current = (p.velocity.x.powi(2) + p.velocity.z.powi(2)).sqrt();
                    let v = if on_ground { target } else { current.max(target * 0.9) };
                    p.velocity.x = x * v;
                    p.velocity.z = z * v;
                }
                if on_ground && s.b("Speed", "Jump") {
                    p.velocity.y = 0.42;
                }
            }
        }
        if s.on("BHop") && on_ground && dir.is_some() && !flying {
            p.velocity.y = 0.42;
        }
        // Sprint (Omni)
        if s.on("Sprint") && s.b("Sprint", "Omni") && dir.is_some() && food > 6 && !sneak {
            p.sprinting = true;
        }
        // NoFall
        if s.on("NoFall") && s.c("NoFall", "Mode") == "Reset" {
            p.fall_distance = 0.0;
        }
        // Step
        if s.on("Step") {
            p.auto_jump_enabled = true;
            if p.collision.horizontal && on_ground && dir.is_some() {
                p.velocity.y = 0.42;
            }
        }
        // Spider
        if s.on("Spider") && p.collision.horizontal && dir.is_some() {
            p.velocity.y = s.n("Spider", "Speed");
        }
        // FastClimb
        if s.on("FastClimb") && climbing && p.collision.horizontal && forward > 0.0 {
            p.velocity.y = s.n("FastClimb", "Speed");
        }
        // Jesus: in a fluid the player rises to the surface; on it, the fall
        // stops and walking and jumping work as on ground. Sneak to go under.
        let mut on_surface = false;
        if s.on("Jesus") && !sneak && !flying {
            if fluid_in {
                p.velocity.y = p.velocity.y.max(if jump { 0.3 } else { 0.1 });
                p.fall_distance = 0.0;
            } else if fluid_below && p.velocity.y <= 0.0 {
                on_surface = true;
                p.velocity.y = if jump { 0.42 } else { 0.0 };
                p.fall_distance = 0.0;
                if let Some((x, z)) = dir {
                    let v = if p.sprinting { SPRINT } else { WALK };
                    p.velocity.x = x * v;
                    p.velocity.z = z * v;
                }
            }
        }
        core::JESUS_SURFACE.with(|c| c.set(on_surface));
        // NoSlow
        if s.on("NoSlow") && using && on_ground {
            if let Some((x, z)) = dir {
                p.velocity.x = x * WALK;
                p.velocity.z = z * WALK;
            }
        }
        // HighJump, LongJump
        if jumped && s.on("HighJump") {
            p.velocity.y *= s.n("HighJump", "Multiplier");
        }
        if jumped && s.on("LongJump") {
            let boost = s.n("LongJump", "Boost");
            p.velocity.x *= boost;
            p.velocity.z *= boost;
        }
        // AirJump
        if s.on("AirJump") && jump_edge && !on_ground {
            p.velocity.y = 0.42;
        }
        // AntiLevitation
        if s.on("AntiLevitation") && has_levitation && !flying {
            p.velocity.y = if jump && on_ground { 0.42 } else { p.velocity.y.min(-0.0784) };
        }
        // SafeWalk is the game's own crouch edge check, asked for in lib.rs.
        // Parkour
        if s.on("Parkour") && on_ground && dir.is_some() && edge_ahead && !sneak {
            p.velocity.y = 0.42;
        }
        // Anchor
        if s.on("Anchor") && !on_ground && p.velocity.y < 0.0 {
            if let Some(h) = hole_below {
                let (cx, cz) = (f64::from(h[0]) + 0.5, f64::from(h[2]) + 0.5);
                p.velocity.x = (cx - p.position.x) * 0.5;
                p.velocity.z = (cz - p.position.z) * 0.5;
            }
        }
        // ReverseStep
        if s.on("ReverseStep") && was_on_ground && !on_ground && p.velocity.y <= 0.0 && drop_small && !flying {
            p.velocity.y = -1.0;
        }
    });
    scaffold(g, s);
}

pub fn frame(_g: &mut Game<'_>, _s: &mut State, _elapsed: Duration) {}

/// `core::input` for a caller that already has this module's state borrowed.
fn input(g: &Game<'_>, freecam: bool) -> (f64, f64, bool, bool) {
    let held = |k: KeyCode| if freecam { g.keys.held_by(&k, Source::Mod) } else { g.movement_key_held(k) };
    let axis = |plus: KeyCode, minus: KeyCode| f64::from(i8::from(held(plus)) - i8::from(held(minus)));
    (axis(KeyCode::KeyW, KeyCode::KeyS), axis(KeyCode::KeyA, KeyCode::KeyD), held(KeyCode::Space), held(KeyCode::ShiftLeft))
}

/// AutoWalk, Sneak and Sprint hold the keys a player would.
fn keys(g: &mut Game<'_>, s: &State, forward: f64) {
    if !core::playing(g) {
        return;
    }
    if s.on("AutoWalk") {
        g.keys.press(KeyCode::KeyW, Source::Mod);
    }
    if s.on("Sneak") {
        g.keys.press(KeyCode::ShiftLeft, Source::Mod);
    }
    if s.on("Sprint") {
        if forward > 0.0 || s.on("AutoWalk") {
            g.keys.press(KeyCode::ControlLeft, Source::Mod);
        } else {
            release_key(g, KeyCode::ControlLeft);
        }
    }
}

fn gui_move(g: &mut Game<'_>, s: &State) {
    if !s.on("GUIMove") || matches!(g.screen, Screen::Playing | Screen::Chat | Screen::Dead) {
        return;
    }
    let k = &g.physical_keys;
    let f = f64::from(i8::from(k.contains(&KeyCode::KeyW)) - i8::from(k.contains(&KeyCode::KeyS)));
    let l = f64::from(i8::from(k.contains(&KeyCode::KeyA)) - i8::from(k.contains(&KeyCode::KeyD)));
    let jump = k.contains(&KeyCode::Space);
    let sprint = k.contains(&KeyCode::ControlLeft);
    let yaw = g.yaw;
    let Some(p) = g.player.as_mut() else {
        return;
    };
    if let Some((x, z)) = core::direction(yaw, f, l) {
        let v = if sprint { SPRINT } else { WALK };
        p.velocity.x = x * v;
        p.velocity.z = z * v;
    }
    if jump && p.ground.on_ground {
        p.velocity.y = 0.42;
    }
}

/// A server kicks a player who goes four seconds without sinking (a boat, eight): AntiKick
/// steps down this far, more than the 0.03125 its check asks for. It does so on two ticks
/// running, so one still counts when two moves reach the server within one of its ticks, and
/// the tick after takes the height back.
const DIP: f64 = 0.05;
const DIP_EVERY: u32 = 40;

/// `AbstractBoat.getDefaultGravity`.
const BOAT_GRAVITY: f64 = 0.04;

fn boat_fly(g: &mut Game<'_>, s: &State, rt: &mut Rt, dir: Option<(f64, f64)>, jump: bool, sneak: bool) {
    if !s.on("BoatFly") {
        return;
    }
    let Some(id) = g.riding else {
        return;
    };
    let speed = s.n("BoatFly", "Speed");
    let vert = s.n("BoatFly", "Vertical");
    // Baritone flying a #goto steers in place of the keys (no Shift: that would get out).
    let (dir, jump, sneak) = match core::FLY_INPUT.with(|c| c.get()) {
        Some((x, z, v)) => ((x != 0.0 || z != 0.0).then_some((x, z)), v > 0, v < 0),
        None => (dir, jump, sneak),
    };
    let Some(boat) = g.boats.iter().position(|b| b.id == id) else {
        return;
    };
    // Neither the boat nor who sits in it (a little lower, and what F3 shows) goes below the
    // floor: a step down ends on it, and from below it the boat climbs whatever the keys say.
    let y = g.boats[boat].position.y;
    let seat = g.player.as_ref().map_or(0.0, |p| (y - p.position.y).clamp(0.0, 1.0));
    // With AntiKick it rests a dip's height above the floor, so the dip ends on the floor.
    let antikick = core::on_server(g) && s.b("BoatFly", "AntiKick");
    let room = y - (s.n("BoatFly", "Floor") + seat + 0.01);
    let up_to_floor = if antikick { 2.0 * DIP } else { 0.0 } - room;
    let dip_tick = rt.fly_ticks % DIP_EVERY;
    let dip = antikick && dip_tick < 2 && !(-1e-6..DIP - 1e-6).contains(&room);
    if dip_tick == 0 {
        rt.boat_dip_from = dip.then_some(y);
    }
    let back = if dip_tick == 2 { rt.boat_dip_from.take().map_or(0.0, |from| (from - y).clamp(0.0, 2.0 * DIP)) } else { 0.0 };
    g.boats.update(boat, |boat| {
        if let Some((x, z)) = dir {
            boat.velocity.x = x * speed;
            boat.velocity.z = z * speed;
        }
        let want = match (jump, sneak) {
            (true, _) => vert,
            (_, true) => -vert,
            _ => back,
        };
        let up = want.max(up_to_floor.min(vert));
        // The boat's own tick takes gravity off first: without this it sinks while hovering.
        boat.velocity.y = if dip { up.min(-DIP) } else { up } + BOAT_GRAVITY;
    });
}

fn freecam_start(g: &mut Game<'_>, rt: &mut Rt, speed: f64) {
    if rt.freecam.is_some() {
        return;
    }
    let Some(p) = g.player.as_ref() else {
        return;
    };
    let eye = [p.position.x, p.position.y + f64::from(p.dimensions.eye_height), p.position.z];
    rt.freecam = Some(Freecam {
        position: eye,
        yaw: g.yaw,
        pitch: g.pitch,
        camera_type: g.camera_type,
        speed: speed * 20.0,
        last: None,
    });
}

fn freecam_stop(g: &mut Game<'_>, rt: &mut Rt) {
    let Some(f) = rt.freecam.take() else {
        return;
    };
    g.camera_type = f.camera_type;
}

/// `native_movement_input` with Freecam on: the body moves by the keys Baritone and
/// the modules press, never by those the player holds (they move the camera). Read
/// where the body's movement is built, so a held key or its repeats never reach it.
pub fn movement_input(g: &Game<'_>, mut keys: horizon_client::sprint::Keys) -> horizon_client::sprint::Keys {
    if !freecam_on() {
        return keys;
    }
    let body = |k: KeyCode| g.keys.held_by(&k, Source::Mod);
    // The direction comes from the flags, normalized, once no stick's vector is in its place.
    keys.analog = None;
    keys.stick = None;
    keys.forward = body(KeyCode::KeyW);
    keys.backward = body(KeyCode::KeyS);
    keys.left = body(KeyCode::KeyA);
    keys.right = body(KeyCode::KeyD);
    keys.jump = body(KeyCode::Space);
    keys.shift = body(KeyCode::ShiftLeft);
    keys.sprint = body(KeyCode::ControlLeft);
    keys
}

/// Whether Freecam's camera is out.
pub fn freecam_on() -> bool {
    RT.with(|rt| rt.try_borrow().is_ok_and(|rt| rt.freecam.is_some()))
}

/// `apply_mouse_look` with Freecam on: the mouse turns the camera (`Entity.turn`),
/// not the body.
pub fn freecam_turn(x: f64, y: f64) {
    RT.with(|rt| {
        if let Ok(mut rt) = rt.try_borrow_mut()
            && let Some(f) = rt.freecam.as_mut()
        {
            f.yaw += (x * 0.15) as f32;
            f.pitch = (f.pitch + (y * 0.15) as f32).clamp(-90.0, 90.0);
        }
    });
}

/// `native_camera_pose`: with Freecam on, the frame is drawn from its camera, moved
/// by the keys the player holds (W A S D, Space up, Shift down, Ctrl faster) at the
/// frame's own pace, so it is smooth whatever the tick rate.
pub fn camera_pose(g: &Game<'_>, position: &mut [f64; 3], yaw: &mut f32, pitch: &mut f32) {
    RT.with(|rt| {
        let Ok(mut rt) = rt.try_borrow_mut() else {
            return;
        };
        let Some(f) = rt.freecam.as_mut() else {
            return;
        };
        let now = Instant::now();
        let dt = f.last.map_or(0.0, |l| now.duration_since(l).as_secs_f64()).min(0.1);
        f.last = Some(now);
        if matches!(g.screen, Screen::Playing) {
            let held = |k: KeyCode| f64::from(u8::from(player_holds(g, k)));
            let forward = held(KeyCode::KeyW) - held(KeyCode::KeyS);
            let left = held(KeyCode::KeyA) - held(KeyCode::KeyD);
            let up = held(KeyCode::Space) - held(KeyCode::ShiftLeft);
            let step = f.speed * dt * (1.0 + held(KeyCode::ControlLeft));
            if let Some((x, z)) = core::direction(f.yaw, forward, left) {
                f.position[0] += x * step;
                f.position[2] += z * step;
            }
            f.position[1] += up * step;
        }
        *position = f.position;
        *yaw = f.yaw;
        *pitch = f.pitch;
    });
    // Baritone owns the body's aim; the frame is drawn from the mouse's own
    // view instead, with the camera still at the player's eyes.
    if crate::game::asteroid_baritone::running()
        && let Some((view_yaw, view_pitch)) = free_view()
    {
        *yaw = view_yaw;
        *pitch = view_pitch;
    }
}

fn scaffold(g: &mut Game<'_>, s: &mut State) {
    if !s.on("Scaffold") || !core::playing(g) {
        return;
    }
    let Some(feet) = core::feet(g) else {
        return;
    };
    let below = [feet[0], feet[1] - 1, feet[2]];
    let (_, _, jump, _) = core::input(g);
    if s.b("Scaffold", "Tower") && jump {
        if let Some(p) = g.player.as_mut()
            && p.ground.on_ground
        {
            p.velocity.y = 0.42;
        }
    }
    if !core::replaceable(g, below) {
        return;
    }
    let Some(slot) = core::hotbar_find(g, |i| core::placeable(g, i, "Any solid")) else {
        if s.ticks.is_multiple_of(100) {
            s.say("Scaffold: no blocks in your hotbar");
        }
        return;
    };
    let (yaw, pitch, keep) = (g.yaw, g.pitch, g.selected);
    if !core::place(g, below, slot) {
        // A block diagonally below first, to place against.
        for d in [[1, 0, 0], [-1, 0, 0], [0, 0, 1], [0, 0, -1]] {
            let side = [below[0] + d[0], below[1], below[2] + d[2]];
            if core::place(g, side, slot) {
                break;
            }
        }
    }
    // The click goes out this tick; the view and the hand go back after it.
    core::restore_after_tick(yaw, pitch, keep);
}

thread_local! {
    /// The player's own `on_ground` while a packet says otherwise.
    static REAL_GROUND: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}
/// Tells the server the player is on the ground; `sent_state` puts the truth back.
fn say_grounded(p: &mut horizon_client::motion::PlayerMotion) {
    REAL_GROUND.with(|c| {
        if c.get().is_none() {
            c.set(Some(p.ground.on_ground));
        }
    });
    p.ground.on_ground = true;
}
/// After `remote_send_state`: left as the packet said it, the next tick would move the body as
/// if it stood there (ground friction, a jump in the air).
pub fn sent_state(g: &mut Game<'_>) {
    if let Some(real) = REAL_GROUND.with(|c| c.take())
        && let Some(p) = g.player.as_mut()
    {
        p.ground.on_ground = real;
    }
}

/// `remote_send_state`: Blink holds the movement back. NoFall's
/// packet mode says the player is on the ground while falling, as do Flight going
/// down and Jesus on a surface: a server counts a fall only while told it's in the air.
pub fn send_state(g: &mut Game<'_>) -> bool {
    if !core::ACTIVE.with(|c| c.get()) {
        return false;
    }
    if core::BLINK.with(|c| c.get()) {
        return true;
    }
    if core::NOFALL_PACKET.with(|c| c.get())
        && let Some(p) = g.player.as_mut()
        && p.fall_distance > 2.0
        && !p.fall_flying
    {
        say_grounded(p);
        p.fall_distance = 0.0;
    }
    if let Some(p) = g.player.as_mut() {
        let flying_down = core::FLIGHT_SAFE.with(|c| c.get()) && p.velocity.y < 0.0;
        if flying_down || core::JESUS_SURFACE.with(|c| c.get()) {
            say_grounded(p);
        }
    }
    false
}
