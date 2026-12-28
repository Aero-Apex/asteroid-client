// Asteroid Client's pathing: an original Rust take on what Baritone (by leijurv
// and the cabaletta contributors) offers. An
// A* over feet positions (walking, sprinting, jumping up, falling, swimming,
// climbing, digging, bridging and pillaring), run a few milliseconds a tick,
// and the processes on top of it: goto, mine, follow, explore, farm, tunnel.
// It plays through the keys and the mouse, as a player would. `#` commands.
//
// Not made or endorsed by the Baritone project; no Baritone code is used.
use super::{Game, Screen};
use crate::game::asteroid_core::{self as core, State};
use horizon_client::hud::HudBatch;
use std::{
    cell::RefCell,
    cmp::Ordering,
    collections::{BinaryHeap, HashMap, HashSet, VecDeque},
    sync::Mutex,
    time::{Duration, Instant},
};
use winit::keyboard::KeyCode;

type P = [i32; 3];

fn add(a: P, b: P) -> P {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn center(p: P) -> [f64; 3] {
    [f64::from(p[0]) + 0.5, f64::from(p[1]), f64::from(p[2]) + 0.5]
}
fn mid(p: P) -> [f64; 3] {
    p.map(|v| f64::from(v) + 0.5)
}

// ---------------------------------------------------------- what blocks are

const PASS: u16 = 1; // the body fits in it
const FLOOR: u16 = 2; // stands on it
const WATER: u16 = 4;
const LAVA: u16 = 8;
const DANGER: u16 = 16; // hurts or traps whoever touches it
const BREAK: u16 = 32; // can be mined
const FALLS: u16 = 64; // sand, gravel: falls when what's under it goes
const CLIMB: u16 = 128; // ladders and vines
const INFESTED: u16 = 256; // silverfish come out of it when it breaks

fn classify(g: &Game<'_>, state: horizon_world::registry::BlockStateId) -> u16 {
    let facts = g.res.facts();
    if facts.is_air(state) {
        return PASS;
    }
    let f = facts.get(state);
    let name = f.name.strip_prefix("minecraft:").unwrap_or(&f.name);
    let mut out = 0;
    match f.fluid {
        horizon_client::blocks::Fluid::Water => out |= WATER,
        horizon_client::blocks::Fluid::Lava => out |= LAVA,
        // A mod's own fluid: nothing known about it, so it is walked around like lava.
        horizon_client::blocks::Fluid::Modded => out |= DANGER,
        horizon_client::blocks::Fluid::None => {}
    }
    let danger = matches!(
        name,
        "fire" | "soul_fire" | "magma_block" | "cactus" | "sweet_berry_bush" | "wither_rose" | "campfire"
            | "soul_campfire" | "cobweb" | "powder_snow" | "pointed_dripstone" | "end_portal" | "nether_portal"
            | "end_gateway" | "turtle_egg" | "stonecutter"
    );
    if danger {
        out |= DANGER;
    }
    let climb = matches!(
        name,
        "ladder" | "vine" | "twisting_vines" | "twisting_vines_plant" | "weeping_vines" | "weeping_vines_plant"
            | "cave_vines" | "cave_vines_plant"
    );
    if climb {
        out |= CLIMB;
    }
    // Fences and walls stand 1.5 high: no standing on them, no jumping them.
    let tall = name.ends_with("_fence") || name.ends_with("_fence_gate") || name.ends_with("_wall");
    // Thin covers (sculk veins, glow lichen, resin) can carry the legacy "solid"
    // flag but hold nobody up: a sculk vein over a drop was walked onto as floor.
    let thin = f.replaceable || name.ends_with("_vein") || name == "glow_lichen" || name == "resin_clump";
    let blocks = !thin && (f.full_collision || f.legacy_solid)
        || tall
        || name.ends_with("_door")
        || name.ends_with("_trapdoor")
        || name.ends_with("_pane")
        || name == "iron_bars"
        || name == "chain";
    if climb {
        out |= PASS;
    } else if !blocks && out & (LAVA | DANGER) == 0 {
        out |= PASS;
    }
    if blocks && !tall && !danger && !climb && !f.outline.is_empty() && out & (WATER | LAVA) == 0 {
        out |= FLOOR;
    }
    if f.hardness >= 0.0 && f.fluid == horizon_client::blocks::Fluid::None && !danger {
        out |= BREAK;
    }
    if f.classes.iter().any(|c| c.contains("FallingBlock")) || name.ends_with("_anvil") || name == "anvil" {
        out |= FALLS;
    }
    if name.starts_with("infested_") {
        out |= INFESTED;
    }
    out
}

#[derive(Default)]
struct Tables {
    cls: Vec<u16>,
    /// While a search slice runs, the cells it has read: the world can't change under it.
    cells: Vec<(P, u16, u32)>,
    /// Which slice `cells` belongs to, and whether one runs.
    slice: u32,
    searching: bool,
    /// Block state id → ticks to break it with the best tool in the hotbar.
    brk: HashMap<u32, f32>,
    /// Steps (from, to) that were tried and went nowhere: the search leaves them out.
    banned: HashSet<(P, P), Quick>,
}

/// A quick hash for block positions: the search looks up hundreds of thousands of them.
#[derive(Default, Clone, Copy)]
struct QuickHash(u64);
impl std::hash::Hasher for QuickHash {
    fn finish(&self) -> u64 {
        self.0 ^ (self.0 >> 32)
    }
    fn write(&mut self, bytes: &[u8]) {
        for c in bytes.chunks(4) {
            let mut w = [0u8; 4];
            w[..c.len()].copy_from_slice(c);
            self.write_u32(u32::from_le_bytes(w));
        }
    }
    fn write_u32(&mut self, v: u32) {
        self.0 = (self.0.rotate_left(5) ^ u64::from(v)).wrapping_mul(0x517C_C1B7_2722_0A95);
    }
    fn write_usize(&mut self, _: usize) {}
}
type Quick = std::hash::BuildHasherDefault<QuickHash>;

impl Tables {
    const CELLS: usize = 1 << 14;
    fn begin_slice(&mut self) {
        self.cells.resize(Self::CELLS, ([0; 3], 0, 0));
        self.slice = self.slice.wrapping_add(1).max(1);
        self.searching = true;
    }
    fn at(&mut self, g: &Game<'_>, p: P) -> u16 {
        if !self.searching {
            return self.read(g, p);
        }
        // Neighbours land in different places: x and z five bits each, y four.
        let i = ((p[0] & 31) | ((p[2] & 31) << 5) | ((p[1] & 15) << 10)) as usize;
        let (q, c, slice) = self.cells[i];
        if slice == self.slice && q == p {
            return c;
        }
        let c = self.read(g, p);
        self.cells[i] = (p, c, self.slice);
        c
    }
    fn read(&mut self, g: &Game<'_>, p: P) -> u16 {
        let state = g.world.block(p[0], p[1], p[2]);
        let i = state.0 as usize;
        if i >= self.cls.len() {
            self.cls.resize(i + 1, u16::MAX);
        }
        if self.cls[i] == u16::MAX {
            self.cls[i] = classify(g, state);
        }
        self.cls[i]
    }
}

fn loaded(g: &Game<'_>, p: P) -> bool {
    g.world.chunks.contains_key(&(p[0] >> 4, p[2] >> 4))
}

/// The hotbar slot that breaks `pos` fastest, and in how many ticks.
fn best_tool(g: &mut Game<'_>, pos: P) -> (usize, f32) {
    let keep = g.selected;
    let ground = g.player.as_mut().map(|p| std::mem::replace(&mut p.ground.on_ground, true));
    let mut best = (keep, g.destroy_progress(pos));
    for i in 0..9 {
        g.selected = i;
        let progress = g.destroy_progress(pos);
        if progress > best.1 + 1e-5 {
            best = (i, progress);
        }
    }
    g.selected = keep;
    if let (Some(on), Some(p)) = (ground, g.player.as_mut()) {
        p.ground.on_ground = on;
    }
    (best.0, if best.1 > 0.0 { 1.0 / best.1 } else { f32::INFINITY })
}

// ---------------------------------------------------------------- the goals

#[derive(Clone, Debug)]
enum Goal {
    /// The feet at this position.
    Block(P),
    /// Within `r` blocks of this position.
    Near(P, i32),
    /// This column, at any height.
    Xz(i32, i32),
    /// This height, anywhere.
    Y(i32),
    /// Beside a block of these: close enough to mine it.
    Beside(Vec<P>),
    /// Under the open sky.
    Surface,
    /// Close enough to place at or mine this block (the eye within the distance), not in it.
    Reach(P, f64),
}

fn octile(dx: f64, dz: f64) -> f64 {
    let (a, b) = (dx.abs().max(dz.abs()), dx.abs().min(dz.abs()));
    (a - b) * SPRINT + b * SPRINT * std::f64::consts::SQRT_2
}
fn vertical(dy: f64) -> f64 {
    if dy > 0.0 { dy * 8.0 } else { -dy * 6.0 }
}

impl Goal {
    fn reached(&self, g: &Game<'_>, t: &mut Tables, p: P) -> bool {
        match self {
            Goal::Block(b) => p == *b,
            Goal::Near(b, r) => {
                (p[0] - b[0]).abs() <= *r && (p[2] - b[2]).abs() <= *r && (p[1] - b[1]).abs() <= 1
            }
            Goal::Xz(x, z) => p[0] == *x && p[2] == *z,
            Goal::Y(y) => p[1] == *y,
            Goal::Beside(list) => list.iter().any(|b| beside(p, *b)),
            Goal::Reach(b, r) => {
                let eye = [f64::from(p[0]) + 0.5, f64::from(p[1]) + 1.62, f64::from(p[2]) + 0.5];
                p != *b && add(p, [0, 1, 0]) != *b && core::dist(eye, mid(*b)) <= *r
            }
            Goal::Surface => {
                let sky = (1..=96).all(|d| {
                    let c = t.at(g, [p[0], p[1] + 1 + d, p[2]]);
                    c & FLOOR == 0 && c & WATER == 0
                });
                sky && [[1, 0, 0], [-1, 0, 0], [0, 0, 1], [0, 0, -1]].iter().all(|d| {
                    t.at(g, add(p, *d)) & FLOOR == 0 && t.at(g, add(add(p, *d), [0, 1, 0])) & FLOOR == 0
                })
            }
        }
    }
    fn h(&self, p: P) -> f64 {
        let d = |b: P| {
            octile(f64::from(b[0] - p[0]), f64::from(b[2] - p[2])) + vertical(f64::from(b[1] - p[1]))
        };
        match self {
            Goal::Block(b) | Goal::Near(b, _) => d(*b),
            Goal::Reach(b, r) => (d(*b) - r * SPRINT).max(0.0),
            Goal::Xz(x, z) => octile(f64::from(*x - p[0]), f64::from(*z - p[2])),
            Goal::Y(y) => vertical(f64::from(*y - p[1])),
            Goal::Beside(list) => list.iter().take(16).map(|b| d(*b)).fold(f64::MAX, f64::min),
            Goal::Surface => 0.0,
        }
    }
    fn label(&self) -> String {
        match self {
            Goal::Block(b) => format!("{} {} {}", b[0], b[1], b[2]),
            Goal::Near(b, _) => format!("near {} {} {}", b[0], b[1], b[2]),
            Goal::Xz(x, z) => format!("{x} {z}"),
            Goal::Y(y) => format!("y {y}"),
            Goal::Beside(list) => format!("{} blocks", list.len()),
            Goal::Surface => "the surface".to_owned(),
            Goal::Reach(b, _) => format!("by {} {} {}", b[0], b[1], b[2]),
        }
    }
}

/// Feet at `p` can mine `b`: at the side (feet or head level), on it, or under it.
fn beside(p: P, b: P) -> bool {
    let (dx, dz) = ((p[0] - b[0]).abs(), (p[2] - b[2]).abs());
    (dx + dz == 1 && (p[1] == b[1] || p[1] == b[1] - 1)) || (dx + dz == 0 && (p[1] == b[1] + 1 || p[1] == b[1] - 2))
}

// ---------------------------------------------------------------- the search

const WALK: f64 = 4.633;
const SPRINT: f64 = 3.564;
const SWIM: f64 = 9.091;
const JUMP: f64 = 7.0;
const LADDER: f64 = 8.5;
const SNEAK_PLACE: f64 = 16.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mv {
    Start,
    Walk,
    Diag,
    Up,
    Fall,
    Pillar,
    Dig,
    Swim,
    Climb,
    Leap,
}

#[derive(Clone, Copy, Debug)]
struct Step {
    pos: P,
    mv: Mv,
}

#[derive(Clone, Copy)]
struct Allow {
    brk: bool,
    place: bool,
    down: bool,
    parkour: bool,
    max_fall: i32,
    place_cost: f64,
    break_mult: f64,
    /// Survival: never plan a move that puts the head under water.
    safe: bool,
    /// Survival: the extra cost of a step in an open cave.
    cave: f64,
}

struct Entry {
    f: f64,
    g: f64,
    p: P,
}
impl PartialEq for Entry {
    fn eq(&self, o: &Self) -> bool {
        self.f == o.f
    }
}
impl Eq for Entry {}
impl PartialOrd for Entry {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Entry {
    fn cmp(&self, o: &Self) -> Ordering {
        o.f.total_cmp(&self.f)
    }
}

struct Plan {
    goal: Goal,
    allow: Allow,
    open: BinaryHeap<Entry>,
    seen: HashMap<P, (f64, P, Mv), Quick>,
    start: P,
    best: (P, f64),
    /// The cell nearest the goal, whatever it costs to get there.
    near: (P, f64),
    spent: Duration,
    expanded: u32,
    /// The goal lies past the loaded chunks: the best way to their edge will do.
    far: bool,
    /// What a frame's slice came to, for the next tick.
    done: Option<Searched>,
}

impl Plan {
    fn new(goal: Goal, allow: Allow, start: P, far: bool) -> Self {
        let mut plan = Self {
            best: (start, goal.h(start)),
            near: (start, goal.h(start)),
            goal,
            allow,
            open: BinaryHeap::new(),
            seen: HashMap::default(),
            start,
            spent: Duration::ZERO,
            expanded: 0,
            far,
            done: None,
        };
        plan.seen.insert(start, (0.0, start, Mv::Start));
        let f = plan.goal.h(start);
        plan.open.push(Entry { f, g: 0.0, p: start });
        plan
    }
    fn path_to(&self, end: P) -> Vec<Step> {
        let mut out = Vec::new();
        let mut at = end;
        while let Some(&(_, parent, mv)) = self.seen.get(&at) {
            out.push(Step { pos: at, mv });
            if at == self.start {
                break;
            }
            at = parent;
        }
        out.reverse();
        out
    }
}

enum Searched {
    Running,
    Found(Vec<Step>, f64),
    Partial(Vec<Step>, f64),
    Nothing,
}

/// The ticks to clear `p` for the body: none when it can't be cleared.
fn clear_cost(g: &mut Game<'_>, t: &mut Tables, a: &Allow, p: P) -> Option<f64> {
    let c = t.at(g, p);
    // Never through a block the build in progress got right.
    if c & PASS == 0 && guarded(g, p) {
        return None;
    }
    if c & PASS != 0 {
        return Some(0.0);
    }
    if c & BREAK == 0 || !a.brk {
        return None;
    }
    // Survival: silverfish swarm out of infested stone, into a 1x1 shaft or a wall.
    if a.safe && c & INFESTED != 0 {
        return None;
    }
    // Mining next to a fluid floods the path.
    for d in [[0, 1, 0], [1, 0, 0], [-1, 0, 0], [0, 0, 1], [0, 0, -1]] {
        if t.at(g, add(p, d)) & (WATER | LAVA) != 0 {
            return None;
        }
    }
    let state = g.world.block(p[0], p[1], p[2]);
    let ticks = match t.brk.get(&state.0) {
        Some(v) => *v,
        None => {
            let v = best_tool(g, p).1;
            t.brk.insert(state.0, v);
            v
        }
    };
    if !ticks.is_finite() {
        return None;
    }
    let mut cost = f64::from(ticks) * a.break_mult + 2.0;
    // What rests on it comes down: in Survival never (gravel landing in the
    // cells the player stands in suffocates them), else at a price.
    if t.at(g, add(p, [0, 1, 0])) & FALLS != 0 {
        if a.safe {
            return None;
        }
        cost += 40.0;
    }
    Some(cost)
}

fn fall_cost(h: i32) -> f64 {
    // Roughly the ticks of a fall of `h` blocks.
    5.0 * f64::from(h).sqrt()
}

/// Sand or gravel with nothing under it: it holds until a block beside it
/// changes (digging next to it), then drops whoever stands on it.
fn loose(g: &Game<'_>, t: &mut Tables, p: P) -> bool {
    t.at(g, p) & FALLS != 0 && t.at(g, add(p, [0, -1, 0])) & PASS != 0
}

/// `bridged`: the plan placed the block under `n`, so `n` can be stood on.
fn expand(g: &mut Game<'_>, t: &mut Tables, a: &Allow, n: P, bridged: bool, out: &mut Vec<(P, Mv, f64)>) {
    const SIDES: [[i32; 3]; 4] = [[1, 0, 0], [-1, 0, 0], [0, 0, 1], [0, 0, -1]];
    const UP: P = [0, 1, 0];
    const DOWN: P = [0, -1, 0];
    let here = t.at(g, n);
    let under = t.at(g, add(n, DOWN));
    let swimming = here & WATER != 0;
    let standing = under & FLOOR != 0 || bridged;
    let footing = standing || swimming || here & CLIMB != 0;
    let step_cost = if swimming { SWIM } else { WALK };
    for d in SIDES {
        let m = add(n, d);
        if !loaded(g, m) {
            continue;
        }
        let mc = t.at(g, m);
        // Walk across: the body clear, something to stand on.
        if mc & LAVA == 0
            && let Some(feet) = clear_cost(g, t, a, m)
            && let Some(head) = clear_cost(g, t, a, add(m, UP))
        {
            let below = t.at(g, add(m, DOWN));
            let base = step_cost + feet + head;
            if mc & WATER != 0 {
                if !(a.safe && t.at(g, add(m, UP)) & WATER != 0) {
                    out.push((m, Mv::Swim, SWIM + feet + head));
                }
            } else if below & FLOOR != 0 && below & DANGER == 0 {
                out.push((m, Mv::Walk, base));
            } else if a.place && standing && below & PASS != 0 && below & (LAVA | WATER) == 0 {
                out.push((m, Mv::Walk, base + a.place_cost + SNEAK_PLACE));
            }
        }
        // Up one block.
        let up = add(m, UP);
        if footing
            && t.at(g, up) & LAVA == 0
            && let Some(above) = clear_cost(g, t, a, add(n, [0, 2, 0]))
            && let Some(feet) = clear_cost(g, t, a, up)
            && let Some(head) = clear_cost(g, t, a, add(up, UP))
        {
            let cost = JUMP + above + feet + head;
            if mc & FLOOR != 0 {
                out.push((up, Mv::Up, cost));
            } else if a.place && mc & PASS != 0 && mc & (LAVA | WATER) == 0 && t.at(g, add(m, DOWN)) & FLOOR != 0 {
                // A block needs something to go on: nothing can be placed in mid-air.
                out.push((up, Mv::Up, cost + a.place_cost));
            }
        }
        // Down: the column in front clear, as far as the fall is allowed.
        if mc & PASS != 0
            && mc & (LAVA | DANGER) == 0
            && t.at(g, add(m, DOWN)) & FLOOR == 0
            && let Some(head) = clear_cost(g, t, a, add(m, UP))
        {
            for h in 1..=64 {
                let q = [m[0], n[1] - h, m[2]];
                if q[1] < -64 {
                    break;
                }
                let c = t.at(g, q);
                if c & PASS == 0 {
                    break;
                }
                if c & WATER != 0 {
                    out.push((q, Mv::Fall, WALK + head + fall_cost(h)));
                    break;
                }
                let below = t.at(g, add(q, DOWN));
                if below & FLOOR != 0 {
                    if h <= a.max_fall && below & DANGER == 0 {
                        out.push((q, Mv::Fall, WALK + head + fall_cost(h)));
                    }
                    break;
                }
                if below & PASS == 0 || h >= a.max_fall && below & WATER == 0 {
                    break;
                }
            }
        }
        // Over a gap.
        if a.parkour
            && under & FLOOR != 0
            && t.at(g, add(m, DOWN)) & FLOOR == 0
            && mc & PASS != 0
            && t.at(g, add(m, UP)) & PASS != 0
            && t.at(g, add(m, [0, 2, 0])) & PASS != 0
            && t.at(g, add(n, [0, 2, 0])) & PASS != 0
        {
            for gap in 2..=4 {
                let q = add(n, d.map(|v| v * gap));
                let qc = t.at(g, q);
                let clear = qc & PASS != 0
                    && qc & (LAVA | DANGER) == 0
                    && t.at(g, add(q, UP)) & PASS != 0
                    && t.at(g, add(q, [0, 2, 0])) & PASS != 0;
                if !clear {
                    break;
                }
                let below = t.at(g, add(q, DOWN));
                if below & FLOOR != 0 && below & DANGER == 0 {
                    out.push((q, Mv::Leap, f64::from(gap) * SPRINT + 6.0));
                    break;
                }
            }
        }
    }
    // Corners: nothing to clear, nothing to place.
    if under & FLOOR != 0 {
        for (dx, dz) in [(1, 1), (1, -1), (-1, 1), (-1, -1)] {
            let m = add(n, [dx, 0, dz]);
            let free = |g: &Game<'_>, t: &mut Tables, p: P| t.at(g, p) & PASS != 0 && t.at(g, add(p, UP)) & PASS != 0;
            if loaded(g, m)
                && free(g, t, m)
                && free(g, t, add(n, [dx, 0, 0]))
                && free(g, t, add(n, [0, 0, dz]))
                && t.at(g, m) & WATER == 0
            {
                let below = t.at(g, add(m, DOWN));
                if below & FLOOR != 0 && below & DANGER == 0 {
                    out.push((m, Mv::Diag, WALK * std::f64::consts::SQRT_2));
                }
            }
        }
    }
    // Straight up: swimming, climbing, or pillaring on placed blocks.
    let up = add(n, UP);
    if let Some(above) = clear_cost(g, t, a, add(n, [0, 2, 0])) {
        let upc = t.at(g, up);
        if swimming && upc & PASS != 0 {
            out.push((up, Mv::Swim, SWIM + above));
        } else if here & CLIMB != 0 && upc & PASS != 0 {
            out.push((up, Mv::Climb, LADDER + above));
        } else if upc & CLIMB != 0 {
            out.push((up, Mv::Climb, LADDER + above));
        } else if a.place && standing && here & PASS != 0 && upc & PASS != 0 {
            out.push((up, Mv::Pillar, JUMP + a.place_cost + above));
        }
    }
    // Straight down: swimming, or digging out the floor.
    let down = add(n, DOWN);
    if under & WATER != 0 {
        if !a.safe {
            out.push((down, Mv::Swim, SWIM));
        }
    } else if a.down && n[1] > -64 && under & BREAK != 0 {
        let landing = t.at(g, add(down, DOWN));
        let shaky = a.safe && landing & FALLS != 0;
        if (landing & FLOOR != 0 && landing & DANGER == 0 && !shaky || landing & WATER != 0)
            && let Some(cost) = clear_cost(g, t, a, down)
        {
            out.push((down, Mv::Dig, cost + fall_cost(1)));
        }
    }
}

// The search gets a small slice of each tick and each frame, so no frame waits long for it;
// after PLAN_LIMIT in all it walks the best part-way path it has.
const PLAN_LIMIT: Duration = Duration::from_millis(1000);
const SLICE: Duration = Duration::from_micros(2500);

fn search(g: &mut Game<'_>, t: &mut Tables, plan: &mut Plan) -> Searched {
    t.begin_slice();
    let out = search_slice(g, t, plan);
    t.searching = false;
    out
}

/// Every frame: goes on with the search under way.
pub fn frame(g: &mut Game<'_>) {
    RT.with(|rt| {
        let Ok(mut rt) = rt.try_borrow_mut() else {
            return;
        };
        let rt = &mut *rt;
        if rt.process.is_none() || rt.paused {
            return;
        }
        if let Some(mut plan) = rt.plan.take() {
            if plan.done.is_none() {
                match search(g, &mut rt.t, &mut plan) {
                    Searched::Running => {}
                    end => plan.done = Some(end),
                }
            }
            rt.plan = Some(plan);
        }
    });
}

/// Whether a goal's column is outside the loaded chunks.
fn beyond(g: &Game<'_>, goal: &Goal) -> bool {
    match goal {
        Goal::Block(b) | Goal::Near(b, _) | Goal::Reach(b, _) => !loaded(g, *b),
        Goal::Xz(x, z) => !loaded(g, [*x, 0, *z]),
        _ => false,
    }
}

fn search_slice(g: &mut Game<'_>, t: &mut Tables, plan: &mut Plan) -> Searched {
    let start = Instant::now();
    let mut out = Vec::new();
    let allow = plan.allow;
    loop {
        if plan.expanded.is_multiple_of(32) && start.elapsed() > SLICE {
            plan.spent += start.elapsed();
            if plan.spent > PLAN_LIMIT {
                return partial(plan);
            }
            return Searched::Running;
        }
        let Some(e) = plan.open.pop() else {
            return partial(plan);
        };
        if plan.seen.get(&e.p).is_some_and(|s| s.0 < e.g) {
            continue;
        }
        if plan.goal.reached(g, t, e.p) {
            plan.spent += start.elapsed();
            return Searched::Found(plan.path_to(e.p), e.g);
        }
        // The first cell at the edge of what is loaded is on the best way out: from there it
        // plans on, with more of the world to see.
        if plan.far
            && ((e.p[0] - plan.start[0]).abs() + (e.p[2] - plan.start[2]).abs()) >= 16
            && [[1, 0, 0], [-1, 0, 0], [0, 0, 1], [0, 0, -1]].iter().any(|d| !loaded(g, add(e.p, *d)))
            && plan.goal.h(e.p) < plan.goal.h(plan.start)
        {
            plan.spent += start.elapsed();
            return Searched::Partial(plan.path_to(e.p), e.g);
        }
        plan.expanded += 1;
        out.clear();
        let mv = plan.seen.get(&e.p).map_or(Mv::Start, |s| s.2);
        let bridged = matches!(mv, Mv::Walk | Mv::Up | Mv::Pillar) && t.at(g, add(e.p, [0, -1, 0])) & FLOOR == 0;
        expand(g, t, &allow, e.p, bridged, &mut out);
        for &(m, mv, cost) in &out {
            if t.banned.contains(&(e.p, m)) {
                continue;
            }
            // Survival: never stand where lava touches the body, the feet's floor or
            // the head's ceiling; a stumble, a knockback or a flow is enough.
            if allow.safe && (lava_near(g, t, m) || loose(g, t, add(m, [0, -1, 0]))) {
                continue;
            }
            // Survival: open caves are where mobs spawn and shooters see from far
            // away; a dug 1x2 tunnel is safer, so a cave step costs more.
            let cost = if allow.safe { cost + exposure(g, t, m) * allow.cave } else { cost };
            let next = e.g + cost;
            if plan.seen.get(&m).is_some_and(|s| s.0 <= next) {
                continue;
            }
            plan.seen.insert(m, (next, e.p, mv));
            let h = plan.goal.h(m);
            plan.open.push(Entry { f: next + h, g: next, p: m });
            if h < plan.near.1 {
                plan.near = (m, h);
            }
            let score = h + next / 3.0;
            if score < plan.best.1 {
                plan.best = (m, score);
            }
        }
    }
}

fn partial(plan: &Plan) -> Searched {
    // Open ground costs extra in Survival, so much that no cell may score better than standing
    // still: then it goes to the cell nearest the goal, or a long #goto would never set off.
    let gone = (0..3).any(|a| (plan.best.0[a] - plan.start[a]).abs() >= 4);
    let end = if gone { plan.best.0 } else { plan.near.0 };
    let path = plan.path_to(end);
    if path.len() >= 2 {
        let cost = plan.seen.get(&end).map_or(0.0, |s| s.0);
        Searched::Partial(path, cost)
    } else {
        Searched::Nothing
    }
}

// ----------------------------------------------------------------- the state

enum Proc {
    Goto(Goal),
    Mine { names: Vec<String>, want: Option<u32>, done: u32 },
    Follow { who: String, last: Option<P> },
    Explore { center: (i32, i32), index: i32, goal: Option<(i32, i32)> },
    Farm { range: i32 },
    Tunnel { dir: [i32; 2], left: i32, width: i32, height: i32 },
    /// A schematic, its work in `Rt::build`.
    Build,
}

#[derive(Default)]
struct Rt {
    t: Tables,
    process: Option<Proc>,
    paused: bool,
    /// Paused for a player nearby, so it resumes when they leave.
    auto_paused: bool,
    plan: Option<Plan>,
    path: Vec<Step>,
    at: usize,
    /// The path only goes part of the way.
    partial: bool,
    cost: f64,
    /// The last tick the path made progress, and how many replans since.
    moved: u64,
    fails: u32,
    /// What the keys were told last tick.
    keys: Vec<KeyCode>,
    mining: Option<P>,
    wait: u32,
    /// The slot the player held when pathing started.
    slot: Option<usize>,
    /// The saved goal for `#path`.
    saved: Option<Goal>,
    // Mining
    known: HashSet<P>,
    scan: VecDeque<(i32, i32)>,
    scan_at: Option<(i32, i32, i32)>,
    scanned: HashSet<(i32, i32)>,
    scan_names: Vec<String>,
    digging: Option<P>,
    /// The tick the current ore's digging began.
    dig_at: u64,
    /// The feet cell and path step, and the tick either last changed.
    still: (P, usize, u64),
    /// The tick the mine process last got a block (or started).
    mined_at: u64,
    loot: Option<(P, u32)>,
    avoid: HashSet<P>,
    tunnel_at: Option<P>,
    // Farming
    crops: Vec<P>,
    crops_at: u64,
    replant: Option<(P, &'static str)>,
    status: String,
    tick: u64,
    // Survival
    eat: Option<u32>,
    seal: Option<u64>,
    flee: Option<([f64; 3], u64)>,
    hazard: HashSet<P>,
    last_hp: f32,
    hurt_at: u64,
    disturbed: bool,
    worn_out: bool,
    fight: Option<(u32, u64, u64)>,
    ignore: HashMap<u32, u64>,
    /// After 3 minutes walled in with a shooter still about: until this tick a
    /// shooter is fought (at full health) rather than walled off again.
    brave_until: u64,
    /// Tunnelling away from a creeper that camps outside the wall: where to, since when.
    escape: Option<(Goal, u64)>,
    /// A bunker being dug or sat in: the feet cell it was started from. The pit is
    /// the three cells under it; the feet end at the bottom and the top one is capped.
    bunker: Option<P>,
    /// Walking to a spot a bunker can be dug at, and since when.
    to_bunker: Option<(P, u64)>,
    /// The nearest hostiles last seen, for the debug log.
    mobs_note: String,
    /// While escaping: the cell last stood in, and the cells left behind still to fill.
    left_from: Option<P>,
    behind: Vec<P>,
    /// Why ores were left out, counted, for the debug log.
    why: HashMap<&'static str, u32>,
    /// The schematic being built.
    build: Option<Build>,
}

thread_local! {
    static RT: RefCell<Rt> = RefCell::new(Rt::default());
}

fn on_ground(g: &Game<'_>) -> bool {
    g.player.as_ref().is_some_and(|p| p.ground.on_ground)
}

fn feet_cell(g: &Game<'_>, t: &mut Tables) -> Option<P> {
    let p = g.player.as_ref()?;
    let mut c = [p.position.x.floor() as i32, (p.position.y + 0.01).floor() as i32, p.position.z.floor() as i32];
    // On a slab or soul sand the feet are inside the block they stand on.
    if t.at(g, c) & PASS == 0 {
        c[1] += 1;
    }
    Some(c)
}

fn allow(s: &State) -> Allow {
    // The fall limit is the player's setting even with NoFall or GodMode on: those
    // make a fall harmless, not a good way to reach the goal (it strands the walk).
    Allow {
        brk: s.b("Baritone", "AllowBreak"),
        place: s.b("Baritone", "AllowPlace"),
        down: s.b("Baritone", "AllowDownward"),
        parkour: s.b("Baritone", "AllowParkour"),
        max_fall: s.n("Baritone", "MaxFall") as i32,
        place_cost: s.n("Baritone", "PlaceCost"),
        break_mult: s.n("Baritone", "BreakCost"),
        safe: s.b("Baritone", "Survival"),
        cave: 10.0,
    }
}

fn throwaway_slot(g: &mut Game<'_>, s: &State) -> Option<usize> {
    let list = s.list("Baritone", "Throwaway");
    if let Some(slot) = core::hotbar_find(g, |i| list.iter().any(|l| l == i)) {
        return Some(slot);
    }
    None
}

/// Moves a throwaway block from the inventory to the hotbar when none is there.
fn stock_hotbar(g: &mut Game<'_>, s: &State) {
    let list = s.list("Baritone", "Throwaway");
    if core::hotbar_find(g, |i| list.iter().any(|l| l == i)).is_none()
        && core::inventory_menu(g)
        && let Some(slot) = core::inventory_find(g, |i| list.iter().any(|l| l == i))
    {
        core::swap_slot(g, slot, 8);
    }
}

fn press(g: &mut Game<'_>, rt: &mut Rt, want: &[KeyCode]) {
    for k in std::mem::take(&mut rt.keys) {
        if !want.contains(&k) {
            g.keys.release(&k, horizon_client::held::Source::Mod);
        }
    }
    for k in want {
        g.keys.press(*k, horizon_client::held::Source::Mod);
    }
    rt.keys = want.to_vec();
}

fn stop_hands(g: &mut Game<'_>, rt: &mut Rt) {
    if rt.mining.take().is_some() {
        core::hold(g, false, false);
    }
}

fn clear_path(rt: &mut Rt) {
    rt.plan = None;
    rt.path.clear();
    rt.at = 0;
    rt.partial = false;
}

fn stop(g: &mut Game<'_>, rt: &mut Rt) {
    rt.process = None;
    rt.paused = false;
    clear_path(rt);
    press(g, rt, &[]);
    stop_hands(g, rt);
    rt.digging = None;
    rt.loot = None;
    rt.replant = None;
    stop_eating(g, rt);
    rt.seal = None;
    rt.bunker = None;
    rt.to_bunker = None;
    rt.escape = None;
    rt.fight = None;
    rt.worn_out = false;
    rt.build = None;
    GUARD.with(|c| *c.borrow_mut() = None);
    core::FLY_INPUT.with(|c| c.set(None));
    rt.status.clear();
    if let Some(slot) = rt.slot.take() {
        g.selected = slot;
    }
}

pub fn toggled(g: &mut Game<'_>, _s: &mut State, name: &str, on: bool) {
    if name == "Baritone" && !on {
        RT.with(|rt| stop(g, &mut rt.borrow_mut()));
    }
}

/// Set when the mod has turned `pauseOnLostFocus` off (in memory only, never on
/// disk) because Baritone is running, so it knows to turn it back on.
static PAUSE_OFF_BY_US: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Called at the head of the game's `pause_if_inactive`, every frame. While
/// Baritone runs, a window that loses focus (minimised, alt-tabbed) doesn't open
/// the pause menu; when Baritone stops, the option the player chose comes back.
/// The player's options file is never written.
pub fn pause_guard(g: &mut Game<'_>) {
    use horizon_client::options_file::V;
    use std::sync::atomic::Ordering;
    // The server thread ticks this too (`native_window` is false there), and it
    // has no Baritone of its own: only the window's tick decides.
    if !g.native_window() {
        return;
    }
    let running = RT.with(|rt| rt.borrow().process.is_some());
    let ours = PAUSE_OFF_BY_US.load(Ordering::Relaxed);
    if running && !ours && g.settings.file.bool("pauseOnLostFocus") {
        g.settings.file.set("pauseOnLostFocus", V::Bool(false));
        PAUSE_OFF_BY_US.store(true, Ordering::Relaxed);
    } else if !running && ours {
        g.settings.file.set("pauseOnLostFocus", V::Bool(true));
        PAUSE_OFF_BY_US.store(false, Ordering::Relaxed);
    }
}

/// What the HUD shows while pathing.
pub fn status() -> Option<String> {
    RT.with(|rt| {
        let rt = rt.borrow();
        rt.process.as_ref()?;
        Some(if rt.paused { "Baritone: paused".to_owned() } else { format!("Baritone: {}", rt.status) })
    })
}

fn finish(g: &mut Game<'_>, s: &mut State, rt: &mut Rt, message: String) {
    s.say(message);
    stop(g, rt);
    s.turn_off("Baritone");
}

// ---------------------------------------------------------------- the driving

fn aim_block(g: &mut Game<'_>, pos: P) -> bool {
    let Some(eye) = g.eye_position() else {
        return false;
    };
    let c = mid(pos);
    let mut faces = [[0, 1, 0], [0, -1, 0], [1, 0, 0], [-1, 0, 0], [0, 0, 1], [0, 0, -1]];
    faces.sort_by(|a, b| {
        let point = |f: &P| [0, 1, 2].map(|i| c[i] + f64::from(f[i]) * 0.45);
        core::dist(eye, point(a)).total_cmp(&core::dist(eye, point(b)))
    });
    let reach = g.reach();
    for f in faces {
        for inset in [0.45, 0.3, 0.0] {
            let point = [0, 1, 2].map(|i| c[i] + f64::from(f[i]) * inset);
            let (yaw, pitch) = core::angles(eye, point);
            let dir = super::view_vector(yaw, pitch);
            if g.clip_ray(eye, dir, reach).is_some_and(|hit| hit.pos == pos) {
                g.yaw += core::wrap(yaw - g.yaw);
                g.pitch = pitch;
                return true;
            }
        }
    }
    false
}

/// Mines `cell`: looks at it and holds the attack. False once it can be walked through.
fn mine(g: &mut Game<'_>, s: &State, rt: &mut Rt, cell: P) -> bool {
    if rt.t.at(g, cell) & PASS != 0 {
        return false;
    }
    if rt.t.at(g, cell) & BREAK == 0 {
        return false;
    }
    if rt.slot.is_none() {
        rt.slot = Some(g.selected);
    }
    if s.b("Baritone", "AutoTool") {
        g.selected = best_tool(g, cell).0;
    }
    if aim_block(g, cell) {
        core::hold(g, false, true);
        rt.mining = Some(cell);
        rt.moved = rt.tick;
    } else if let Some(other) = in_the_way(g, &mut rt.t, cell)
        && aim_block(g, other)
    {
        // Snow, grass or a flower in front of it takes the crosshair: that first.
        core::hold(g, false, true);
        rt.mining = Some(other);
        rt.moved = rt.tick;
    } else if rt.mining.take().is_some() {
        // Out of sight: no progress, so the walk gives up on it and plans again.
        core::hold(g, false, false);
    }
    true
}

/// A thin block (snow layer, grass, a flower) the crosshair meets before `cell`.
fn in_the_way(g: &Game<'_>, t: &mut Tables, cell: P) -> Option<P> {
    let eye = g.eye_position()?;
    let c = mid(cell);
    let d = core::dist(eye, c);
    let dir = [0, 1, 2].map(|a| (c[a] - eye[a]) / d.max(1e-6));
    let hit = g.clip_ray(eye, dir, g.reach())?;
    let k = t.at(g, hit.pos);
    (hit.pos != cell && k & PASS != 0 && k & BREAK != 0 && k & (WATER | LAVA) == 0).then_some(hit.pos)
}

/// Places a block in `target` against a neighbour the crosshair sees from here.
fn place(g: &mut Game<'_>, s: &State, rt: &mut Rt, target: P) -> bool {
    if rt.wait > 0 {
        return false;
    }
    let Some(slot) = throwaway_slot(g, s) else {
        return false;
    };
    // Never into a cell the body is in: that would bury the player.
    if g.player.as_ref().is_some_and(|p| body_in([p.position.x, p.position.y, p.position.z], target)) {
        return false;
    }
    if rt.slot.is_none() {
        rt.slot = Some(g.selected);
    }
    if core::place(g, target, slot) {
        rt.wait = 3;
        return true;
    }
    false
}

/// Whether a player standing at `pos` (0.6 wide, 1.8 tall) is partly inside `cell`.
fn body_in(pos: [f64; 3], cell: P) -> bool {
    let (x, y, z) = (f64::from(cell[0]), f64::from(cell[1]), f64::from(cell[2]));
    pos[0] + 0.3 > x && pos[0] - 0.3 < x + 1.0 && pos[2] + 0.3 > z && pos[2] - 0.3 < z + 1.0 && pos[1] < y + 1.0 && pos[1] + 1.8 > y
}

fn yaw_to(g: &mut Game<'_>, at: [f64; 3], pos: [f64; 3]) {
    let (dx, dz) = (at[0] - pos[0], at[2] - pos[2]);
    if dx.abs() + dz.abs() > 1e-3 {
        let yaw = (-dx).atan2(dz).to_degrees() as f32;
        g.yaw += core::wrap(yaw - g.yaw);
    }
}

/// Drives one tick along the path. True when the path is used up.
fn drive(g: &mut Game<'_>, s: &State, rt: &mut Rt) -> bool {
    if rt.wait > 0 {
        rt.wait -= 1;
    }
    let Some((pos, on_ground)) = g.player.as_ref().map(|p| ([p.position.x, p.position.y, p.position.z], p.ground.on_ground)) else {
        return true;
    };
    let Some(cell) = feet_cell(g, &mut rt.t) else {
        return true;
    };
    // Reached the next step, or one further on?
    let look = (rt.at + 8).min(rt.path.len());
    for i in (rt.at + 1..look).rev() {
        if rt.path[i].pos == cell {
            // A pillar step counts once standing on the placed block: mid-jump the
            // feet pass into the cell before the block under them is there.
            let pillar = rt.path[i].mv == Mv::Pillar;
            let settled = on_ground || rt.t.at(g, cell) & (WATER | CLIMB) != 0;
            if settled || (i + 1 < rt.path.len() && !pillar) {
                rt.at = i;
                rt.moved = rt.tick;
                stop_hands(g, rt);
                break;
            }
        }
    }
    if rt.at + 1 >= rt.path.len() {
        press(g, rt, &[]);
        stop_hands(g, rt);
        return true;
    }
    let (from, next) = (rt.path[rt.at], rt.path[rt.at + 1]);
    let more = rt.path.get(rt.at + 2).copied();
    // Off the path, or going nowhere: search again. Going nowhere is judged twice:
    // no action for 5 s, or (whatever the actions claim, a placement the game
    // refused looks like one) the same cell and step for 20 s. That step is then
    // left out of the next plans.
    let far = (cell[0] - from.pos[0]).abs().max((cell[2] - from.pos[2]).abs()) > 2
        && (cell[0] - next.pos[0]).abs().max((cell[2] - next.pos[2]).abs()) > 2;
    if rt.still.0 != cell || rt.still.1 != rt.at {
        rt.still = (cell, rt.at, rt.tick);
    }
    let stalled = rt.tick.saturating_sub(rt.still.2) > 400;
    if far || stalled || rt.tick.saturating_sub(rt.moved) > 100 {
        if !far {
            rt.t.banned.insert((from.pos, next.pos));
        }
        rt.still.2 = rt.tick;
        rt.fails += 1;
        rt.moved = rt.tick;
        clear_path(rt);
        press(g, rt, &[]);
        stop_hands(g, rt);
        return true;
    }
    let target = center(next.pos);
    let up = [0, 1, 0];
    let mut keys: Vec<KeyCode> = Vec::new();
    // What stands in the way goes first, the top first so nothing falls on us.
    let mut clear: Vec<P> = Vec::new();
    match next.mv {
        Mv::Walk | Mv::Diag | Mv::Swim => {
            clear.push(add(next.pos, up));
            clear.push(next.pos);
        }
        Mv::Up => {
            clear.push(add(from.pos, [0, 2, 0]));
            clear.push(add(next.pos, up));
            clear.push(next.pos);
        }
        Mv::Fall => {
            clear.push([next.pos[0], from.pos[1] + 1, next.pos[2]]);
            clear.push([next.pos[0], from.pos[1], next.pos[2]]);
        }
        Mv::Pillar | Mv::Climb => clear.push(add(from.pos, [0, 2, 0])),
        Mv::Dig => clear.push(next.pos),
        Mv::Leap | Mv::Start => {}
    }
    for c in clear {
        if mine(g, s, rt, c) {
            press(g, rt, &[]);
            return false;
        }
    }
    stop_hands(g, rt);
    let horiz = ((target[0] - pos[0]).powi(2) + (target[2] - pos[2]).powi(2)).sqrt();
    let here = rt.t.at(g, cell);
    let in_water = here & WATER != 0;
    yaw_to(g, target, pos);
    match next.mv {
        Mv::Walk | Mv::Diag | Mv::Start => {
            let below = add(next.pos, [0, -1, 0]);
            if rt.t.at(g, below) & FLOOR == 0 {
                // Bridging: sneak up to the edge and stand there, placing under the next
                // step, so the walk never runs off it; only walk on while too far to reach.
                let gap = ((center(below)[0] - pos[0]).powi(2) + (center(below)[2] - pos[2]).powi(2)).sqrt();
                keys.push(KeyCode::ShiftLeft);
                if gap > 2.2 {
                    keys.push(KeyCode::KeyW);
                }
                if place(g, s, rt, below) {
                    rt.moved = rt.tick;
                }
            } else {
                keys.push(KeyCode::KeyW);
                let straight = more.is_some_and(|m| {
                    (m.pos[0] - next.pos[0], m.pos[2] - next.pos[2]) == (next.pos[0] - from.pos[0], next.pos[2] - from.pos[2])
                        && matches!(m.mv, Mv::Walk | Mv::Diag)
                });
                let hungry = s.b("Baritone", "Survival") && health(g).1 <= 18;
                if s.b("Baritone", "AllowSprint") && straight && !in_water && !hungry {
                    keys.push(KeyCode::ControlLeft);
                }
                if in_water {
                    keys.push(KeyCode::Space);
                }
            }
        }
        Mv::Swim => {
            keys.push(KeyCode::KeyW);
            if next.pos[1] >= from.pos[1] {
                keys.push(KeyCode::Space);
            }
            if horiz < 0.2 {
                keys.retain(|k| *k != KeyCode::KeyW);
            }
        }
        Mv::Up => {
            let block = [next.pos[0], from.pos[1], next.pos[2]];
            if rt.t.at(g, block) & FLOOR == 0 {
                if body_in(pos, block) {
                    // Standing partly where the block goes: the game won't place it.
                    // Back to the middle of this cell first.
                    yaw_to(g, center(from.pos), pos);
                    press(g, rt, &[KeyCode::KeyW, KeyCode::ShiftLeft]);
                    return false;
                }
                if place(g, s, rt, block) {
                    rt.moved = rt.tick;
                }
                press(g, rt, &[KeyCode::ShiftLeft]);
                return false;
            }
            keys.push(KeyCode::KeyW);
            if on_ground && horiz < 1.6 || in_water {
                keys.push(KeyCode::Space);
            }
        }
        Mv::Fall => {
            if horiz > 0.15 {
                keys.push(KeyCode::KeyW);
            }
        }
        Mv::Climb => {
            keys.push(KeyCode::Space);
            if horiz > 0.1 {
                keys.push(KeyCode::KeyW);
            }
        }
        Mv::Pillar => {
            // Centred, jump, and look down; a block under the feet at the top of the jump.
            let middle = center(from.pos);
            let off = ((middle[0] - pos[0]).powi(2) + (middle[2] - pos[2]).powi(2)).sqrt();
            if off > 0.2 && on_ground {
                yaw_to(g, middle, pos);
                keys.push(KeyCode::KeyW);
                keys.push(KeyCode::ShiftLeft);
            } else {
                g.pitch = 90.0;
                keys.push(KeyCode::Space);
                keys.push(KeyCode::ShiftLeft);
                if pos[1] >= f64::from(from.pos[1]) + 1.0 && place(g, s, rt, from.pos) {
                    rt.moved = rt.tick;
                }
            }
        }
        Mv::Dig => {}
        Mv::Leap => {
            keys.push(KeyCode::KeyW);
            keys.push(KeyCode::ControlLeft);
            let start = center(from.pos);
            let run = ((start[0] - pos[0]).powi(2) + (start[2] - pos[2]).powi(2)).sqrt();
            if on_ground && run > 0.35 {
                keys.push(KeyCode::Space);
            }
        }
    }
    press(g, rt, &keys);
    false
}

/// Keeps a path going towards `goal`: searches in slices, then drives. True once
/// the search can't get any closer and there's nothing left to walk.
fn walk(g: &mut Game<'_>, s: &State, rt: &mut Rt, goal: &Goal) -> bool {
    if !rt.path.is_empty() {
        if !drive(g, s, rt) {
            return false;
        }
        rt.path.clear();
        rt.at = 0;
    }
    if rt.fails > 6 {
        return true;
    }
    if rt.plan.is_none() {
        let Some(cell) = feet_cell(g, &mut rt.t) else {
            return true;
        };
        // Never plan from mid-air: a fall isn't over until it lands, and walking
        // on from there can carry the player over a drop.
        if !on_ground(g) && rt.t.at(g, cell) & (WATER | CLIMB) == 0 {
            press(g, rt, &[]);
            return false;
        }
        rt.t.brk.clear();
        stock_hotbar(g, s);
        let mut a = allow(s);
        if throwaway_slot(g, s).is_none() {
            a.place = false;
        }
        // Getting away from mobs: through rock, nearly never through open cave.
        if rt.escape.is_some() {
            a.cave = 200.0;
        }
        // Without a sky everything is a cave: a little extra, or it would search the whole Nether.
        if g.dim.id() != "minecraft:overworld" {
            a.cave = a.cave.min(2.0);
        }
        let far = beyond(g, goal);
        rt.plan = Some(Plan::new(goal.clone(), a, cell, far));
    }
    let Some(mut plan) = rt.plan.take() else {
        return true;
    };
    let result = match plan.done.take() {
        Some(end) => end,
        None => search(g, &mut rt.t, &mut plan),
    };
    if !matches!(result, Searched::Running) && s.b("Baritone", "DebugLog") {
        let how = match &result {
            Searched::Found(path, _) => format!("found, {} steps", path.len()),
            Searched::Partial(path, _) => format!("part way, {} steps", path.len()),
            _ => "nothing".to_owned(),
        };
        build_log(g, &format!("search {how}: {} cells in {} ms", plan.expanded, plan.spent.as_millis()));
    }
    match result {
        Searched::Running => {
            rt.plan = Some(plan);
            press(g, rt, &[]);
            false
        }
        Searched::Found(path, cost) => {
            rt.partial = false;
            start_path(rt, path, cost);
            false
        }
        Searched::Partial(path, cost) => {
            rt.partial = true;
            start_path(rt, path, cost);
            false
        }
        Searched::Nothing => {
            press(g, rt, &[]);
            true
        }
    }
}

fn start_path(rt: &mut Rt, path: Vec<Step>, cost: f64) {
    rt.path = path;
    rt.at = 0;
    rt.cost = cost;
    rt.moved = rt.tick;
    rt.still.2 = rt.tick;
    rt.plan = None;
}

// -------------------------------------------------------------- the processes

/// `x:y` names as a set: `diamond` also means the deepslate ore, `*_log` any log.
fn block_names(word: &str) -> Vec<String> {
    let word = word.trim_start_matches("minecraft:").to_ascii_lowercase();
    let ore = |n: &str| vec![format!("minecraft:{n}_ore"), format!("minecraft:deepslate_{n}_ore")];
    match word.as_str() {
        "diamond" | "diamonds" => ore("diamond"),
        "iron" => ore("iron"),
        "gold" => ore("gold"),
        "coal" => ore("coal"),
        "copper" => ore("copper"),
        "emerald" | "emeralds" => ore("emerald"),
        "lapis" => ore("lapis"),
        "redstone" => ore("redstone"),
        "diamond_ore" => ore("diamond"),
        "iron_ore" => ore("iron"),
        "gold_ore" => ore("gold"),
        "coal_ore" => ore("coal"),
        "copper_ore" => ore("copper"),
        "emerald_ore" => ore("emerald"),
        "lapis_ore" => ore("lapis"),
        "redstone_ore" => ore("redstone"),
        "debris" | "netherite" => vec!["minecraft:ancient_debris".to_owned()],
        "quartz" => vec!["minecraft:nether_quartz_ore".to_owned()],
        "log" | "logs" | "wood" => vec!["*_log".to_owned()],
        w if w.contains('*') => vec![w.to_owned()],
        w => vec![format!("minecraft:{w}")],
    }
}
fn name_matches(names: &[String], name: &str) -> bool {
    names.iter().any(|n| match n.strip_prefix('*') {
        Some(tail) => name.ends_with(tail),
        None => n == name,
    })
}

/// Reads more of the world for `names`, a budget of blocks a tick, nearest chunks first.
fn scan(g: &Game<'_>, rt: &mut Rt, names: &[String], feet: P) {
    if rt.scan_names != names {
        rt.scan_names = names.to_vec();
        rt.known.clear();
        rt.scan.clear();
        rt.scanned.clear();
        rt.scan_at = None;
    }
    let (cx, cz) = (feet[0] >> 4, feet[2] >> 4);
    if rt.scan.is_empty() && rt.scan_at.is_none() {
        let mut order: Vec<(i32, i32)> = Vec::new();
        for dx in -12..=12 {
            for dz in -12..=12 {
                let c = (cx + dx, cz + dz);
                if !rt.scanned.contains(&c) {
                    order.push(c);
                }
            }
        }
        order.sort_by_key(|(x, z)| (x - cx).abs().max((z - cz).abs()));
        rt.scan.extend(order);
    }
    let facts = g.res.facts();
    let mut budget = 40_000;
    while budget > 0 {
        let (x, z, mut y) = match rt.scan_at {
            Some(at) => at,
            None => {
                let Some((x, z)) = rt.scan.pop_front() else {
                    return;
                };
                if !g.world.chunks.contains_key(&(x, z)) {
                    continue;
                }
                (x, z, -64)
            }
        };
        let top = 320;
        while y < top && budget > 0 {
            for bx in 0..16 {
                for bz in 0..16 {
                    let p = [x * 16 + bx, y, z * 16 + bz];
                    let state = g.world.block(p[0], p[1], p[2]);
                    if !facts.is_air(state) {
                        let name = &facts.get(state).name;
                        if name_matches(names, name) {
                            rt.known.insert(p);
                        } else if &**name == "minecraft:sculk_shrieker" || &**name == "minecraft:spawner" {
                            // A warden comes from shriekers; a spawner (cave spiders in
                            // mineshafts, zombies, skeletons) keeps making mobs.
                            rt.hazard.insert(p);
                        }
                    }
                }
            }
            budget -= 256;
            y += 1;
        }
        if y >= top {
            rt.scanned.insert((x, z));
            rt.scan_at = None;
        } else {
            rt.scan_at = Some((x, z, y));
        }
    }
}

fn mine_tick(g: &mut Game<'_>, s: &mut State, rt: &mut Rt, names: Vec<String>, want: Option<u32>, mut done: u32) {
    let Some(feet) = feet_cell(g, &mut rt.t) else {
        return;
    };
    scan(g, rt, &names, feet);
    let matching = |g: &Game<'_>, p: P| {
        let state = g.world.block(p[0], p[1], p[2]);
        name_matches(&names, &g.res.facts().get(state).name)
    };
    // Digging one out.
    if let Some(block) = rt.digging {
        if !matching(g, block) {
            stop_hands(g, rt);
            rt.digging = None;
            rt.known.remove(&block);
            rt.loot = Some((block, 0));
            rt.mined_at = rt.tick;
            done += 1;
        } else if feet == block || (!beside(feet, block) && on_ground(g)) {
            // Moved off it (in the air, mid-jump, it stays the one).
            stop_hands(g, rt);
            rt.digging = None;
        } else if s.b("Baritone", "Survival") && lava_beside(g, &mut rt.t, block) {
            // Lava would pour out of it onto us.
            stop_hands(g, rt);
            rt.digging = None;
            rt.avoid.insert(block);
        } else if rt.tick.saturating_sub(rt.dig_at) > 300 {
            // Fifteen seconds and still there (out of sight, out of reach): leave it.
            *rt.why.entry("dig timeout").or_default() += 1;
            stop_hands(g, rt);
            rt.digging = None;
            rt.avoid.insert(block);
        } else {
            press(g, rt, &[]);
            let state = g.world.block(block[0], block[1], block[2]);
            let name = g.res.facts().get(state).name.clone();
            let needs = g.res.facts().get(state).requires_tool;
            if needs {
                let keep = g.selected;
                let slot = best_tool(g, block).0;
                g.selected = slot;
                let can = g.items().correct_for_drops(g.held(), &name);
                g.selected = keep;
                if !can {
                    let label = core::pretty(&name);
                    finish(g, s, rt, format!("No tool in your hotbar that harvests {label}"));
                    return;
                }
            }
            mine(g, s, rt, block);
            rt.status = format!("mining {}", core::pretty(&name));
            rt.process = Some(Proc::Mine { names, want, done });
            return;
        }
    }
    // Picking up what fell out of it, the last one too.
    if let Some((at, age)) = rt.loot {
        let eye = center(feet);
        let drop = g
            .dropped
            .iter()
            .filter(|d| core::dist([d.position.x, d.position.y, d.position.z], mid(at)) < 5.0)
            .map(|d| [d.position.x.floor() as i32, d.position.y.floor() as i32, d.position.z.floor() as i32])
            .min_by(|a, b| core::dist(eye, center(*a)).total_cmp(&core::dist(eye, center(*b))));
        match drop {
            Some(item) if age < 100 => {
                rt.loot = Some((at, age + 1));
                let goal = Goal::Block(item);
                if !goal.reached(g, &mut rt.t, feet) {
                    rt.status = "picking up the drop".to_owned();
                    if rt.path.last().is_none_or(|l| l.pos != item) && rt.plan.is_none() {
                        clear_path(rt);
                    }
                    if !walk(g, s, rt, &goal) {
                        rt.process = Some(Proc::Mine { names, want, done });
                        return;
                    }
                } else if age < 30 {
                    // On it: a new drop can't be picked up for half a second.
                    press(g, rt, &[]);
                    rt.process = Some(Proc::Mine { names, want, done });
                    return;
                }
                clear_path(rt);
                rt.loot = None;
            }
            _ if age < 12 => {
                // Give the item a moment to appear.
                rt.loot = Some((at, age + 1));
                press(g, rt, &[]);
                rt.process = Some(Proc::Mine { names, want, done });
                return;
            }
            _ => rt.loot = None,
        }
    }
    if want.is_some_and(|w| done >= w) {
        finish(g, s, rt, format!("Mined {done} blocks"));
        return;
    }
    // The nearest ones still there.
    // The 64 nearest first (thousands can be known), then the checks on those.
    let c = center(feet);
    let avoid = std::mem::take(&mut rt.avoid);
    let mut list: Vec<P> = rt.known.iter().copied().filter(|p| !avoid.contains(p)).collect();
    rt.avoid = avoid;
    list.sort_by(|a, b| core::dist(c, center(*a)).total_cmp(&core::dist(c, center(*b))));
    list.truncate(64);
    let (still, gone): (Vec<P>, Vec<P>) = list.into_iter().partition(|p| matching(g, *p));
    for p in gone {
        rt.known.remove(&p);
    }
    let mut list = still;
    if s.b("Baritone", "Survival") {
        let far = |a: P, b: P, r: i32| (a[0] - b[0]).abs() > r || (a[1] - b[1]).abs() > r || (a[2] - b[2]).abs() > r;
        let hazard: Vec<P> = rt.hazard.iter().copied().collect();
        let flee = rt.flee.map(|f| f.0.map(|v| v.floor() as i32));
        let mut keep = Vec::new();
        for p in list {
            let bad = if lava_beside(g, &mut rt.t, p) {
                Some("lava")
            } else if rt.t.at(g, add(p, [0, 1, 0])) & FALLS != 0 {
                // Mined, the sand or gravel on it pours into the hole and the
                // cells around it, which the next step may walk into.
                Some("gravel above")
            } else if hazard.iter().any(|h| !far(*h, p, 24)) {
                Some("shrieker or spawner")
            } else if flee.is_some_and(|w| !far(w, p, 48)) {
                Some("warden")
            } else {
                None
            };
            if let Some(why) = bad {
                *rt.why.entry(why).or_default() += 1;
                rt.avoid.insert(p);
            } else {
                keep.push(p);
            }
        }
        list = keep;
    }
    let c = center(feet);
    list.sort_by(|a, b| core::dist(c, center(*a)).total_cmp(&core::dist(c, center(*b))));
    list.truncate(12);
    // Only standing on something: from mid-jump (pillaring up a shaft) the walk
    // finishes its step first, and mining in the air is five times slower.
    let settled = on_ground(g) || rt.t.at(g, feet) & (WATER | CLIMB) != 0;
    // Not from straight under an ore with sand or gravel on it: mined, it comes
    // down on the head.
    let under_falls = |t: &mut Tables, b: P| feet[0] == b[0] && feet[2] == b[2] && feet[1] < b[1] && t.at(g, add(b, [0, 1, 0])) & FALLS != 0;
    let pick = list.iter().copied().find(|b| beside(feet, *b) && !under_falls(&mut rt.t, *b));
    if pick.is_none() {
        // The goal counts these as reached: leave them out, or the walk stops here.
        let bad: Vec<P> = list.iter().copied().filter(|b| beside(feet, *b) && under_falls(&mut rt.t, *b)).collect();
        if !bad.is_empty() {
            for b in &bad {
                rt.avoid.insert(*b);
            }
            *rt.why.entry("gravel above").or_default() += bad.len() as u32;
            list.retain(|b| !bad.contains(b));
        }
    }
    if settled && let Some(block) = pick {
        clear_path(rt);
        rt.digging = Some(block);
        rt.dig_at = rt.tick;
        rt.process = Some(Proc::Mine { names, want, done });
        return;
    }
    if list.is_empty() {
        if rt.scan.is_empty() && rt.scan_at.is_none() {
            // Nothing in the loaded world: walk on and read more of it.
            rt.status = "looking for it".to_owned();
            let ahead = Goal::Xz(feet[0] + 64, feet[2] + 64);
            if rt.path.is_empty() && rt.plan.is_none() {
                rt.scanned.retain(|&(x, z)| (x - (feet[0] >> 4)).abs() < 16 && (z - (feet[2] >> 4)).abs() < 16);
            }
            walk(g, s, rt, &ahead);
        } else {
            rt.status = format!("reading the world ({} chunks left)", rt.scan.len());
            press(g, rt, &[]);
        }
        rt.process = Some(Proc::Mine { names, want, done });
        return;
    }
    // The last resort against any loop: two minutes without a block, and the
    // ones it was after are left for others.
    if rt.tick.saturating_sub(rt.mined_at) > 2400 {
        rt.mined_at = rt.tick;
        rt.fails = 0;
        clear_path(rt);
        for b in &list {
            rt.avoid.insert(*b);
        }
        *rt.why.entry("no progress").or_default() += list.len() as u32;
        s.say(format!("Baritone: no progress for 2 minutes, leaving {} of them", list.len()));
        rt.process = Some(Proc::Mine { names, want, done });
        return;
    }
    // Far above them: down to their level first. A search for the ores themselves
    // from the surface runs out of time before it finds a way down.
    if feet[1] - list[0][1] > 12 {
        let y = list[0][1] + 1;
        rt.status = format!("going down to y {y} ({} known)", rt.known.len());
        if walk(g, s, rt, &Goal::Y(y)) {
            rt.fails = 0;
            clear_path(rt);
        }
        rt.process = Some(Proc::Mine { names, want, done });
        return;
    }
    rt.status = format!("going to {} ({} known)", core::pretty(&core::block_name(g, list[0])), rt.known.len());
    let goal = Goal::Beside(list.clone());
    if walk(g, s, rt, &goal) {
        // Can't reach those: leave them out and try others.
        rt.fails = 0;
        clear_path(rt);
        for b in &list {
            rt.avoid.insert(*b);
        }
        *rt.why.entry("unreachable").or_default() += list.len() as u32;
        s.say(format!("Baritone: can't reach {} of them, trying others", list.len()));
    }
    rt.process = Some(Proc::Mine { names, want, done });
}

fn follow_target(g: &Game<'_>, who: &str) -> Option<([f64; 3], String)> {
    let names = core::player_names(g);
    let eye = g.eye_position()?;
    let mut best: Option<([f64; 3], String, f64)> = None;
    let self_id = g.remote.as_ref().map(|r| r.profile_name.clone());
    for m in g.mobs.iter().filter(|m| m.alive()) {
        let name = names.get(&m.id).cloned();
        let is_player = name.is_some();
        let kind = m.kind.id.trim_start_matches("minecraft:");
        let wanted = match who {
            "players" | "player" => is_player && name != self_id,
            "entities" | "mobs" => true,
            w => name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(w)) || kind.eq_ignore_ascii_case(w),
        };
        if !wanted {
            continue;
        }
        let at = [m.position.x, m.position.y, m.position.z];
        let d = core::dist(eye, at);
        if best.as_ref().is_none_or(|b| d < b.2) {
            best = Some((at, name.unwrap_or_else(|| core::pretty(&m.kind.id)), d));
        }
    }
    best.map(|b| (b.0, b.1))
}

/// The mature crop at a state's name and properties, and what grows it again.
pub fn mature(text: &str) -> Option<Option<&'static str>> {
    let name = text.split('[').next().unwrap_or(text).trim_start_matches("minecraft:");
    let age = |want: &str| text.contains(&format!("age={want}"));
    match name {
        "wheat" if age("7") => Some(Some("minecraft:wheat_seeds")),
        "carrots" if age("7") => Some(Some("minecraft:carrot")),
        "potatoes" if age("7") => Some(Some("minecraft:potato")),
        "beetroots" if age("3") => Some(Some("minecraft:beetroot_seeds")),
        "nether_wart" if age("3") => Some(Some("minecraft:nether_wart")),
        "melon" | "pumpkin" => Some(None),
        _ => None,
    }
}

fn farm_tick(g: &mut Game<'_>, s: &mut State, rt: &mut Rt, range: i32) {
    let Some(feet) = feet_cell(g, &mut rt.t) else {
        return;
    };
    // Plant again what was just harvested.
    if let Some((at, seed)) = rt.replant {
        let state = g.world.block(at[0], at[1], at[2]);
        if g.res.facts().is_air(state) && core::dist(center(feet), mid(at)) < g.reach() {
            press(g, rt, &[]);
            if rt.wait > 0 {
                rt.wait -= 1;
                return;
            }
            if let Some(slot) = core::hotbar_find(g, |i| i == seed)
                && core::place(g, at, slot)
            {
                rt.wait = 2;
            }
            rt.replant = None;
            return;
        }
        if !g.res.facts().is_air(state) {
            rt.replant = None;
        }
    }
    if rt.tick >= rt.crops_at {
        rt.crops_at = rt.tick + 40;
        rt.crops.clear();
        for dx in -range..=range {
            for dz in -range..=range {
                for dy in -6..=6 {
                    let p = [feet[0] + dx, feet[1] + dy, feet[2] + dz];
                    let state = g.world.block(p[0], p[1], p[2]);
                    if !g.res.facts().is_air(state)
                        && g.res.facts().get(state).hardness >= 0.0
                        && mature(&g.state_string(state)).is_some()
                    {
                        rt.crops.push(p);
                    }
                }
            }
        }
        let c = center(feet);
        rt.crops.sort_by(|a, b| core::dist(c, center(*a)).total_cmp(&core::dist(c, center(*b))));
    }
    let crops = std::mem::take(&mut rt.crops);
    let found = crops.iter().copied().find(|p| {
        let state = g.world.block(p[0], p[1], p[2]);
        mature(&g.state_string(state)).is_some()
    });
    rt.crops = crops;
    let Some(crop) = found else {
        let c = center(feet);
        let drop = g
            .dropped
            .iter()
            .map(|d| [d.position.x.floor() as i32, (d.position.y + 0.1).floor() as i32, d.position.z.floor() as i32])
            .filter(|d| (d[0] - feet[0]).abs() <= range && (d[2] - feet[2]).abs() <= range && (d[1] - feet[1]).abs() <= 6)
            .min_by(|a, b| core::dist(c, center(*a)).total_cmp(&core::dist(c, center(*b))));
        if let Some(item) = drop
            && item != feet
        {
            rt.status = "collecting the harvest".to_owned();
            let goal = Goal::Block(item);
            if rt.path.last().is_none_or(|l| l.pos != item) && rt.plan.is_none() {
                clear_path(rt);
            }
            if walk(g, s, rt, &goal) {
                rt.fails = 0;
                clear_path(rt);
            }
            return;
        }
        rt.status = "waiting for crops to grow".to_owned();
        press(g, rt, &[]);
        return;
    };
    rt.status = format!("farming ({} ripe)", rt.crops.len());
    if core::dist(center(feet), mid(crop)) < g.reach() - 0.5 {
        clear_path(rt);
        press(g, rt, &[]);
        let state = g.world.block(crop[0], crop[1], crop[2]);
        let text = g.state_string(state);
        if aim_block(g, crop) {
            core::click(g, false);
            if let Some(Some(seed)) = mature(&text) {
                rt.replant = Some((crop, seed));
                rt.wait = 3;
            }
            rt.crops.retain(|p| *p != crop);
        } else {
            rt.crops.retain(|p| *p != crop);
        }
        return;
    }
    let goal = Goal::Near(crop, 2);
    if rt.path.last().is_none_or(|l| !goal.reached(g, &mut rt.t, l.pos)) && rt.plan.is_none() {
        clear_path(rt);
    }
    if walk(g, s, rt, &goal) {
        rt.fails = 0;
        rt.crops.retain(|p| *p != crop);
    }
}

fn tunnel_tick(g: &mut Game<'_>, s: &mut State, rt: &mut Rt, dir: [i32; 2], mut left: i32, width: i32, height: i32) -> i32 {
    let Some(feet) = feet_cell(g, &mut rt.t) else {
        return left;
    };
    // Moved on a block: one done.
    if rt.tunnel_at.is_some_and(|at| at != feet) {
        left -= 1;
        if left <= 0 {
            press(g, rt, &[]);
            stop_hands(g, rt);
            return 0;
        }
    }
    rt.tunnel_at = Some(feet);
    let front = [feet[0] + dir[0], feet[1], feet[2] + dir[1]];
    let side = [dir[1], 0, dir[0]];
    rt.status = format!("tunnelling, {left} to go");
    // Lava or water ahead: stop rather than flood the tunnel.
    for w in -(width / 2)..=(width - 1) / 2 {
        for h in 0..=height {
            let p = add(front, [side[0] * w, h, side[2] * w]);
            if rt.t.at(g, add(p, [dir[0], 0, dir[1]])) & (LAVA | WATER) != 0 || rt.t.at(g, p) & (LAVA | WATER) != 0 {
                finish(g, s, rt, "Tunnel: stopped, there is lava or water ahead".to_owned());
                return 0;
            }
        }
    }
    for h in (0..height).rev() {
        for w in -(width / 2)..=(width - 1) / 2 {
            let p = add(front, [side[0] * w, h, side[2] * w]);
            if mine(g, s, rt, p) {
                press(g, rt, &[]);
                return left;
            }
        }
    }
    stop_hands(g, rt);
    let below = add(front, [0, -1, 0]);
    if rt.t.at(g, below) & FLOOR == 0 && s.b("Baritone", "AllowPlace") {
        press(g, rt, &[KeyCode::ShiftLeft, KeyCode::KeyW]);
        place(g, s, rt, below);
        return left;
    }
    let Some(pos) = g.player.as_ref().map(|p| [p.position.x, p.position.y, p.position.z]) else {
        return left;
    };
    yaw_to(g, center(front), pos);
    g.pitch = 0.0;
    press(g, rt, &[KeyCode::KeyW]);
    left
}

thread_local! {
    /// The chat box, kept here while the chat is open and Baritone drives: the screen reads as
    /// playing for the game's tick, and goes back to chat before the frame draws. The game throws
    /// away a chat box it finds beside another screen, so it must not see this one meanwhile.
    static CHAT_ASIDE: RefCell<Option<horizon_client::chat::ChatScreen>> = const { RefCell::new(None) };
}

/// Start of the game's tick (the window's): with the chat open and Baritone
/// running, the screen reads as playing for the tick, so mining, movement and
/// the rest of the tick go on. The chat box stays open; it is drawn as before.
pub fn spoof_begin(g: &mut Game<'_>) {
    if !g.native_window() || g.screen != Screen::Chat || !running() {
        return;
    }
    if let Some(chat) = g.ui.chat_screen.take() {
        CHAT_ASIDE.with(|c| *c.borrow_mut() = Some(chat));
        g.screen = Screen::Playing;
    }
}

/// Before the frame is drawn: the chat comes back. When the game opened another screen during
/// the tick, that one stays, and the game puts the typed text away as it does itself.
pub fn spoof_end(g: &mut Game<'_>) {
    if let Some(chat) = CHAT_ASIDE.with(|c| c.borrow_mut().take())
        && g.ui.chat_screen.is_none()
    {
        g.ui.chat_screen = Some(chat);
        if g.screen == Screen::Playing {
            g.screen = Screen::Chat;
        }
    }
}

/// Whether Baritone has a process running.
pub fn running() -> bool {
    RT.with(|rt| rt.try_borrow().map_or(true, |rt| rt.process.is_some()))
}

/// Once a tick, before the player moves.
pub fn tick(g: &mut Game<'_>, s: &mut State) {
    if let Ok(mut slot) = BULK_RESULT.lock() {
        if let Some((id, expected, result)) = slot.take() {
            match result {
                Ok(n) => s.say(format!("Bulk {id}: {n} blocks written (expected {expected})")),
                Err(e) => s.say(format!("Bulk {id} failed: {e}")),
            }
        }
    }
    tick_inner(g, s);
}

fn tick_inner(g: &mut Game<'_>, s: &mut State) {
    RT.with(|rt| {
        let rt = &mut *rt.borrow_mut();
        rt.tick += 1;
        if rt.process.is_none() {
            return;
        }
        if s.b("Baritone", "DebugLog") && rt.tick.is_multiple_of(20) {
            debug_log(g, rt);
        }
        // Stops for a player nearby (not a friend) and goes on once they're gone.
        let near = s.b("Baritone", "PauseNearPlayer") && !core::targets(g, s, 16.0, true, false, false).is_empty();
        if near && !rt.paused {
            rt.paused = true;
            rt.auto_paused = true;
            s.say("Baritone paused: a player is near");
        } else if !near && rt.auto_paused {
            rt.paused = false;
            rt.auto_paused = false;
            rt.moved = rt.tick;
            s.say("Baritone resumed");
        }
        // The ClickGUI doesn't stop it: the panel is drawn over the game, which keeps playing.
        if !core::playing(g) || rt.paused || g.player.is_none() {
            press(g, rt, &[]);
            stop_hands(g, rt);
            return;
        }
        let flying = matches!(rt.process, Some(Proc::Goto(_))) && fly_mode(g, s).is_some();
        if !flying {
            core::FLY_INPUT.with(|c| c.set(None));
        }
        if !flying && survive(g, s, rt) {
            // Time spent staying alive doesn't count against the mining's progress.
            rt.mined_at += 1;
            return;
        }
        after_survival(rt);
        if rt.worn_out {
            finish(g, s, rt, "Baritone stopped: the pickaxe is about to break".to_owned());
            return;
        }
        let Some(process) = rt.process.take() else {
            return;
        };
        match process {
            Proc::Goto(goal) => {
                if let Some(mode) = fly_mode(g, s) {
                    // ElytraFly or BoatFly: straight there through the air.
                    clear_path(rt);
                    let speed = s.n(if mode == "boat" { "BoatFly" } else { "ElytraFly" }, "Speed");
                    let floor = if mode == "boat" { s.n("BoatFly", "Floor") } else { f64::NEG_INFINITY };
                    match fly_tick(g, rt, &goal, mode, speed, floor) {
                        Some(true) => {
                            core::FLY_INPUT.with(|c| c.set(None));
                            fly_halt(g);
                            press(g, rt, &[]);
                            finish(g, s, rt, format!("Reached {} (flew)", goal.label()));
                        }
                        Some(false) => rt.process = Some(Proc::Goto(goal)),
                        None => {
                            core::FLY_INPUT.with(|c| c.set(None));
                            finish(g, s, rt, format!("Can't fly to {}: walk with ElytraFly and BoatFly off", goal.label()));
                        }
                    }
                    return;
                }
                let Some(feet) = feet_cell(g, &mut rt.t) else {
                    return;
                };
                if goal.reached(g, &mut rt.t, feet) {
                    finish(g, s, rt, format!("Reached {}", goal.label()));
                    return;
                }
                rt.status = format!(
                    "going to {} ({} steps left{})",
                    goal.label(),
                    rt.path.len().saturating_sub(rt.at + 1),
                    if rt.partial { ", more to plan" } else { "" }
                );
                if walk(g, s, rt, &goal) {
                    finish(g, s, rt, format!("No path to {}", goal.label()));
                    return;
                }
                rt.process = Some(Proc::Goto(goal));
            }
            Proc::Mine { names, want, done } => mine_tick(g, s, rt, names, want, done),
            Proc::Follow { who, mut last } => {
                let Some((at, name)) = follow_target(g, &who) else {
                    rt.status = format!("no {who} in sight");
                    press(g, rt, &[]);
                    rt.process = Some(Proc::Follow { who, last });
                    return;
                };
                let Some(feet) = feet_cell(g, &mut rt.t) else {
                    return;
                };
                let cell = [at[0].floor() as i32, at[1].floor() as i32, at[2].floor() as i32];
                let range = s.n("Baritone", "FollowRange") as i32;
                let goal = Goal::Near(cell, range);
                rt.status = format!("following {name}");
                if goal.reached(g, &mut rt.t, feet) {
                    clear_path(rt);
                    press(g, rt, &[]);
                    stop_hands(g, rt);
                    rt.fails = 0;
                } else {
                    let moved = last.is_none_or(|l| (l[0] - cell[0]).abs().max((l[2] - cell[2]).abs()) > 2);
                    if moved && rt.plan.is_none() {
                        rt.path.clear();
                        rt.at = 0;
                        last = Some(cell);
                    }
                    if walk(g, s, rt, &goal) {
                        rt.fails = 0;
                        last = None;
                    }
                }
                rt.process = Some(Proc::Follow { who, last });
            }
            Proc::Explore { center, mut index, mut goal } => {
                let Some(feet) = feet_cell(g, &mut rt.t) else {
                    return;
                };
                let target = *goal.get_or_insert_with(|| spiral(center, index));
                let close = (feet[0] - target.0).abs().max((feet[2] - target.1).abs()) <= 8;
                rt.status = format!("exploring, heading to {} {}", target.0, target.1);
                if close {
                    index += 1;
                    goal = None;
                    clear_path(rt);
                } else if walk(g, s, rt, &Goal::Xz(target.0, target.1)) {
                    rt.fails = 0;
                    index += 1;
                    goal = None;
                    clear_path(rt);
                }
                rt.process = Some(Proc::Explore { center, index, goal });
            }
            Proc::Farm { range } => {
                rt.process = Some(Proc::Farm { range });
                farm_tick(g, s, rt, range);
            }
            Proc::Build => {
                rt.process = Some(Proc::Build);
                match rt.build.take() {
                    Some(b) => build_tick(g, s, rt, b),
                    None => finish(g, s, rt, "Build stopped".to_owned()),
                }
            }
            Proc::Tunnel { dir, left, width, height } => {
                rt.process = Some(Proc::Tunnel { dir, left, width, height });
                let now = tunnel_tick(g, s, rt, dir, left, width, height);
                if rt.process.is_none() {
                    return;
                }
                if now <= 0 {
                    finish(g, s, rt, "Tunnel done".to_owned());
                } else {
                    rt.process = Some(Proc::Tunnel { dir, left: now, width, height });
                }
            }
        }
    });
}

/// One line of what Baritone is doing, appended to baritone-debug.log in the
/// mod's data folder once a second while the DebugLog setting is on.
fn debug_line(g: &Game<'_>, rt: &mut Rt) -> String {
    let (hp, food, air, fire) = health(g);
    let feet = feet_cell(g, &mut rt.t);
    let next = rt.path.get(rt.at + 1).map(|s| (s.mv, s.pos));
    let held = g.held().map(|s| s.item.to_string());
    format!(
        "tick={} hp={hp:.1} food={food} air={air} fire={fire} feet={feet:?} ground={} held={held:?} status=\"{}\" path={}/{} next={next:?} partial={} fails={} planning={} digging={:?} loot={:?} known={} avoid={} hazard={} flee={:?} seal={:?} bunker={:?} escape={} eat={:?} fight={:?} mobs=[{}] why={:?}",
        rt.tick,
        on_ground(g),
        rt.status,
        rt.at,
        rt.path.len(),
        rt.partial,
        rt.fails,
        rt.plan.is_some(),
        rt.digging,
        rt.loot,
        rt.known.len(),
        rt.avoid.len(),
        rt.hazard.len(),
        rt.flee.map(|f| f.0.map(|v| v.floor() as i32)),
        rt.seal,
        rt.bunker,
        rt.escape.is_some(),
        rt.eat,
        rt.fight,
        rt.mobs_note,
        rt.why,
    )
}

fn debug_log(g: &Game<'_>, rt: &mut Rt) {
    use std::io::Write;
    let line = debug_line(g, rt);
    let dir = g.native_data_dir(core::ID);
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("baritone-debug.log")) {
        let _ = writeln!(f, "{line}");
    }
}

/// Spiral stops around a centre, 96 blocks apart.
fn spiral(center: (i32, i32), index: i32) -> (i32, i32) {
    let (mut x, mut z, mut dx, mut dz) = (0_i32, 0_i32, 0_i32, -1_i32);
    for _ in 0..index {
        if x == z || (x < 0 && x == -z) || (x > 0 && x == 1 - z) {
            (dx, dz) = (-dz, dx);
        }
        x += dx;
        z += dz;
    }
    (center.0 + x * 96, center.1 + z * 96)
}

// ------------------------------------------------------------- staying alive
//
// Runs before the process each tick while Survival is on, and takes the tick
// when something matters more than the path: a head in a block, lava, air
// running out, a mob, hunger, a full inventory. Its last resort is to wall
// itself in (no mob reaches, sees or blows up a player in a sealed 1x2 room)
// and heal there.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Danger {
    Melee,
    Ranged,
    Creeper,
    Warden,
    /// Neutral until provoked (endermen, zombified piglins): only close ones count.
    Neutral,
}

fn danger_of(id: &str) -> Danger {
    match id.trim_start_matches("minecraft:") {
        "warden" => Danger::Warden,
        "creeper" => Danger::Creeper,
        "skeleton" | "stray" | "bogged" | "witch" | "blaze" | "pillager" | "ghast" | "evoker" | "breeze" => Danger::Ranged,
        "enderman" | "zombified_piglin" | "piglin" => Danger::Neutral,
        _ => Danger::Melee,
    }
}

struct Seen {
    t: core::Target,
    kind: Danger,
    /// Nothing solid between the eyes and it.
    sees: bool,
    swell: i32,
}

fn sees(g: &Game<'_>, eye: [f64; 3], at: [f64; 3]) -> bool {
    let d = core::dist(eye, at);
    let dir = [0, 1, 2].map(|a| (at[a] - eye[a]) / d.max(1e-6));
    g.clip_ray(eye, dir, d).is_none()
}

/// A cell the body can step into from beside it: room for feet and head, firm
/// ground under it, and nothing that burns, drowns or traps.
fn safe_cell(g: &Game<'_>, t: &mut Tables, c: P) -> bool {
    let (feet, head, below) = (t.at(g, c), t.at(g, add(c, [0, 1, 0])), t.at(g, add(c, [0, -1, 0])));
    feet & PASS != 0
        && head & PASS != 0
        && (feet | head) & (LAVA | DANGER) == 0
        && below & FLOOR != 0
        && below & DANGER == 0
        && head & WATER == 0
        && loaded(g, c)
}

fn lava_beside(g: &Game<'_>, t: &mut Tables, p: P) -> bool {
    [[0, 1, 0], [0, -1, 0], [1, 0, 0], [-1, 0, 0], [0, 0, 1], [0, 0, -1]].iter().any(|d| t.at(g, add(p, *d)) & LAVA != 0)
}

/// The extra cost of standing at `feet` in the open: at head height, a dug 1x2
/// tunnel has at most two open sides (back and front); three or more is a cave.
fn exposure(g: &Game<'_>, t: &mut Tables, feet: P) -> f64 {
    let head = add(feet, [0, 1, 0]);
    let open = [[1, 0, 0], [-1, 0, 0], [0, 0, 1], [0, 0, -1], [0, 1, 0]]
        .iter()
        .filter(|d| t.at(g, add(head, **d)) & PASS != 0)
        .count();
    // Under the open sky is no cave.
    if open >= 3 && (g.world.light(head[0], head[1], head[2]) >> 4) < 8 { 1.0 } else { 0.0 }
}

/// Lava anywhere around a body standing with its feet at `feet`: beside the feet
/// or the head, under the feet, over the head, or in the two cells themselves.
fn lava_near(g: &Game<'_>, t: &mut Tables, feet: P) -> bool {
    const AROUND: [P; 12] = [
        [0, 0, 0], [0, 1, 0], [0, -1, 0], [0, 2, 0],
        [1, 0, 0], [-1, 0, 0], [0, 0, 1], [0, 0, -1],
        [1, 1, 0], [-1, 1, 0], [0, 1, 1], [0, 1, -1],
    ];
    AROUND.iter().any(|d| t.at(g, add(feet, *d)) & LAVA != 0)
}

fn weapon_slot(g: &Game<'_>) -> Option<usize> {
    let rank = |item: &str| {
        let tier = if item.contains("netherite") {
            5
        } else if item.contains("diamond") {
            4
        } else if item.contains("iron") {
            3
        } else if item.contains("stone") {
            2
        } else {
            1
        };
        if item.ends_with("_sword") {
            Some(tier * 10 + 2)
        } else if item.ends_with("_axe") {
            Some(tier * 10 + 1)
        } else if item.ends_with("_pickaxe") {
            Some(tier * 10)
        } else {
            None
        }
    };
    (0..9)
        .filter_map(|i| g.inventory[i].as_ref().and_then(|s| rank(&s.item)).map(|r| (i, r)))
        .max_by_key(|x| x.1)
        .map(|x| x.0)
}

fn is_food(g: &Game<'_>, item: &str) -> bool {
    const BAD: [&str; 5] = ["minecraft:rotten_flesh", "minecraft:spider_eye", "minecraft:poisonous_potato", "minecraft:pufferfish", "minecraft:chorus_fruit"];
    !BAD.contains(&item) && g.res.items().get(item).is_some_and(|i| i.food.is_some())
}

/// The hotbar slot with food in it, moving some there from the inventory when none is.
fn food_in_hand_reach(g: &mut Game<'_>) -> Option<usize> {
    let has = |g: &Game<'_>, i: usize| g.inventory[i].as_ref().is_some_and(|s| is_food(g, &s.item));
    if let Some(i) = (0..9).find(|&i| has(g, i)) {
        return Some(i);
    }
    let from = (9..36).find(|&i| has(g, i))?;
    if !core::inventory_menu(g) {
        return None;
    }
    // An empty hotbar slot, else one holding neither a tool nor the throwaway (8).
    let tool = |g: &Game<'_>, i: usize| {
        g.inventory[i].as_ref().is_some_and(|s| s.item.ends_with("_pickaxe") || s.item.ends_with("_sword") || s.item.ends_with("_axe"))
    };
    let to = (0..8).find(|&i| g.inventory[i].is_none()).or_else(|| (0..8).rev().find(|&i| !tool(g, i)))?;
    core::swap_slot(g, from, to);
    (0..9).find(|&i| has(g, i))
}

fn health(g: &Game<'_>) -> (f32, i32, i32, i32) {
    g.player.as_ref().map_or((20.0, 20, 300, 0), |p| (p.health.health(), p.health.food.food, p.air, p.fire_ticks))
}

/// Keeps the walk off what the survival layer just did: a fresh plan from here.
fn after_survival(rt: &mut Rt) {
    if rt.disturbed {
        rt.disturbed = false;
        clear_path(rt);
    }
}

fn stop_eating(g: &mut Game<'_>, rt: &mut Rt) {
    if rt.eat.take().is_some() {
        core::hold(g, true, false);
    }
}

/// True while eating; starts when `start` and there is food.
fn eating(g: &mut Game<'_>, rt: &mut Rt, start: bool) -> bool {
    if let Some(ticks) = rt.eat {
        let held_food = g.held().is_some_and(|st| is_food(g, &st.item));
        let full = health(g).1 >= 20;
        if !held_food || full || (ticks > 6 && g.using.is_none()) || ticks > 60 {
            stop_eating(g, rt);
            return false;
        }
        rt.eat = Some(ticks + 1);
        core::hold(g, true, true);
        return true;
    }
    if !start {
        return false;
    }
    let Some(slot) = food_in_hand_reach(g) else {
        return false;
    };
    stop_hands(g, rt);
    g.selected = slot;
    rt.eat = Some(0);
    core::hold(g, true, true);
    true
}

/// The cells that close the player in: the four sides at feet and head height and
/// the one over the head, the side facing `toward` first.
fn seal_cells(feet: P, toward: Option<[f64; 3]>) -> Vec<P> {
    let mut sides: Vec<P> = vec![[1, 0, 0], [-1, 0, 0], [0, 0, 1], [0, 0, -1]];
    if let Some(at) = toward {
        let c = center(feet);
        sides.sort_by(|a, b| {
            let da = (c[0] + f64::from(a[0]) - at[0]).powi(2) + (c[2] + f64::from(a[2]) - at[2]).powi(2);
            let db = (c[0] + f64::from(b[0]) - at[0]).powi(2) + (c[2] + f64::from(b[2]) - at[2]).powi(2);
            da.total_cmp(&db)
        });
    }
    let mut out = Vec::new();
    for d in &sides {
        out.push(add(add(feet, *d), [0, 1, 0]));
        out.push(add(feet, *d));
    }
    out.push(add(feet, [0, 2, 0]));
    out
}

fn sealed(g: &Game<'_>, t: &mut Tables, feet: P) -> bool {
    seal_cells(feet, None).iter().all(|c| t.at(g, *c) & PASS == 0)
}

/// Places the next missing wall block. False when it has nothing to place with.
fn seal_step(g: &mut Game<'_>, s: &State, rt: &mut Rt, feet: P, toward: Option<[f64; 3]>) -> bool {
    stock_hotbar(g, s);
    let Some(slot) = throwaway_slot(g, s) else {
        return false;
    };
    if rt.wait > 0 {
        rt.wait -= 1;
        return true;
    }
    let pos = g.player.as_ref().map_or(center(feet), |p| [p.position.x, p.position.y, p.position.z]);
    let mut open: Vec<P> = seal_cells(feet, toward).into_iter().filter(|c| rt.t.at(g, *c) & PASS != 0 && core::replaceable(g, *c)).collect();
    // A cell with nothing solid beside it (the one over the head, in a cave) can't
    // take a block: one beside it first, over a wall block, gives it something.
    let solid_near = |g: &Game<'_>, t: &mut Tables, c: P| {
        [[0, -1, 0], [0, 1, 0], [1, 0, 0], [-1, 0, 0], [0, 0, 1], [0, 0, -1]].iter().any(|d| t.at(g, add(c, *d)) & PASS == 0)
    };
    let mut support = Vec::new();
    for c in &open {
        if !solid_near(g, &mut rt.t, *c) {
            for d in [[1, 0, 0], [-1, 0, 0], [0, 0, 1], [0, 0, -1]] {
                let s2 = add(*c, d);
                if rt.t.at(g, s2) & PASS != 0 && core::replaceable(g, s2) && solid_near(g, &mut rt.t, s2) && !open.contains(&s2) {
                    support.push(s2);
                    break;
                }
            }
        }
    }
    open.extend(support);
    // Off the middle, the body pokes into a wall cell and that block can't go
    // in: to the middle first, sneaking so as not to step out.
    if open.iter().any(|c| body_in(pos, *c)) {
        yaw_to(g, center(feet), pos);
        press(g, rt, &[KeyCode::KeyW, KeyCode::ShiftLeft]);
        return true;
    }
    press(g, rt, &[]);
    for c in open {
        if core::place(g, c, slot) {
            rt.wait = 1;
            return true;
        }
    }
    true
}

/// Whether a bunker can be dug under `top` (the feet cell now): the three cells
/// below breakable and safe, every side of them solid natural rock (nothing walks
/// or flows in), a firm floor under the bottom, and no lava near the bottom.
fn bunker_ok(g: &Game<'_>, t: &mut Tables, top: P) -> bool {
    const SIDES: [P; 4] = [[1, 0, 0], [-1, 0, 0], [0, 0, 1], [0, 0, -1]];
    for d in 1..=3 {
        let c = add(top, [0, -d, 0]);
        let k = t.at(g, c);
        if k & BREAK == 0 || k & (INFESTED | FALLS | WATER | LAVA | DANGER) != 0 || !loaded(g, c) {
            return false;
        }
        for sd in SIDES {
            let w = t.at(g, add(c, sd));
            if w & PASS != 0 || w & (WATER | LAVA | INFESTED) != 0 {
                return false;
            }
        }
    }
    let floor = t.at(g, add(top, [0, -4, 0]));
    floor & FLOOR != 0 && floor & (DANGER | FALLS) == 0 && !lava_near(g, t, add(top, [0, -3, 0]))
}

/// The nearest spot within 4 blocks to dig a bunker at, that can be stood on.
fn bunker_near(g: &Game<'_>, t: &mut Tables, feet: P) -> Option<P> {
    let mut best: Option<(P, i32)> = None;
    for dx in -4..=4_i32 {
        for dz in -4..=4_i32 {
            for dy in -1..=1_i32 {
                let c = add(feet, [dx, dy, dz]);
                let d = dx.abs() + dz.abs() + dy.abs();
                if d == 0 || d > 5 || best.is_some_and(|b| b.1 <= d) {
                    continue;
                }
                if safe_cell(g, t, c) && !lava_near(g, t, c) && bunker_ok(g, t, c) {
                    best = Some((c, d));
                }
            }
        }
    }
    best.map(|b| b.0)
}

/// The bunker is shut: the feet at the bottom and the top cell of the pit solid.
fn bunker_closed(g: &Game<'_>, t: &mut Tables, top: P, feet: P) -> bool {
    feet == add(top, [0, -3, 0]) && t.at(g, add(top, [0, -1, 0])) & PASS == 0
}

/// One tick of digging the bunker under `top` or capping it. False when it
/// can't go on.
fn bunker_step(g: &mut Game<'_>, s: &State, rt: &mut Rt, top: P) -> bool {
    let Some(pos) = g.player.as_ref().map(|p| [p.position.x, p.position.y, p.position.z]) else {
        return false;
    };
    let cell = [pos[0].floor() as i32, (pos[1] + 0.01).floor() as i32, pos[2].floor() as i32];
    if cell[0] != top[0] || cell[2] != top[2] || cell[1] > top[1] || cell[1] < top[1] - 3 {
        return false;
    }
    let bottom = top[1] - 3;
    if cell[1] > bottom {
        if !on_ground(g) {
            press(g, rt, &[]);
            return true;
        }
        // In the middle of the cell, or the body stays on the rim when the floor goes.
        let mid_cell = center(cell);
        if (pos[0] - mid_cell[0]).abs() > 0.2 || (pos[2] - mid_cell[2]).abs() > 0.2 {
            stop_hands(g, rt);
            yaw_to(g, mid_cell, pos);
            press(g, rt, &[KeyCode::KeyW, KeyCode::ShiftLeft]);
            return true;
        }
        press(g, rt, &[]);
        let below = add(cell, [0, -1, 0]);
        if rt.t.at(g, below) & PASS != 0 {
            return true;
        }
        g.selected = best_tool(g, below).0;
        if aim_block(g, below) {
            core::hold(g, false, true);
            rt.mining = Some(below);
        }
        return true;
    }
    // At the bottom: the lid.
    stop_hands(g, rt);
    press(g, rt, &[]);
    stock_hotbar(g, s);
    let cap = add(top, [0, -1, 0]);
    if rt.t.at(g, cap) & PASS != 0 {
        if rt.wait > 0 {
            rt.wait -= 1;
        } else if !place(g, s, rt, cap) && throwaway_slot(g, s).is_none() {
            return false;
        }
    }
    true
}

/// Junk out when the inventory is full, so drops (diamonds above all) still fit.
fn drop_junk(g: &mut Game<'_>, s: &State, rt: &mut Rt) -> bool {
    if rt.tick % 20 != 0 || !core::inventory_menu(g) {
        return false;
    }
    if (0..36).any(|i| g.inventory[i].is_none()) {
        return false;
    }
    let list = s.list("Baritone", "Throwaway");
    let keep_names = ["minecraft:diamond", "minecraft:torch", "minecraft:water_bucket", "minecraft:totem_of_undying"];
    // The two biggest throwaway stacks stay, for walls and bridges.
    let mut throwaway: Vec<(usize, u32)> = (0..36)
        .filter_map(|i| g.inventory[i].as_ref().filter(|st| list.iter().any(|l| *l == *st.item)).map(|st| (i, st.count)))
        .collect();
    throwaway.sort_by(|a, b| b.1.cmp(&a.1));
    let kept: Vec<usize> = throwaway.iter().take(2).map(|x| x.0).collect();
    let junk = (0..36).rev().find(|&i| {
        let Some(st) = g.inventory[i].as_ref() else {
            return false;
        };
        let item: &str = &st.item;
        !(keep_names.contains(&item)
            || item.ends_with("_pickaxe")
            || item.ends_with("_sword")
            || item.ends_with("_axe")
            || item.ends_with("_shovel")
            || is_food(g, item)
            || kept.contains(&i))
    });
    let Some(slot) = junk else {
        return false;
    };
    // Thrown backwards along the path, so the walk doesn't pick it up again.
    let (yaw, pitch) = (g.yaw, g.pitch);
    g.yaw += 180.0;
    g.pitch = -10.0;
    core::throw_stack(g, slot);
    g.yaw = yaw;
    g.pitch = pitch;
    let _ = rt;
    true
}

fn retreat(g: &mut Game<'_>, rt: &mut Rt, feet: P, from: [f64; 3]) -> bool {
    let Some(pos) = g.player.as_ref().map(|p| [p.position.x, p.position.y, p.position.z]) else {
        return false;
    };
    let mut best: Option<(P, f64)> = None;
    for d in [[1, 0, 0], [-1, 0, 0], [0, 0, 1], [0, 0, -1]] {
        let c = add(feet, d);
        if !safe_cell(g, &mut rt.t, c) {
            continue;
        }
        let away = core::dist(center(c), from);
        if away > core::dist(center(feet), from) + 0.2 && best.is_none_or(|b| away > b.1) {
            best = Some((c, away));
        }
    }
    let Some((c, _)) = best else {
        return false;
    };
    yaw_to(g, center(c), pos);
    press(g, rt, &[KeyCode::KeyW]);
    rt.disturbed = true;
    true
}

/// One tick of the survival layer. True when it used the tick.
fn survive(g: &mut Game<'_>, s: &State, rt: &mut Rt) -> bool {
    if !s.b("Baritone", "Survival") || g.player.is_none() {
        return false;
    }
    let (hp, food, air, fire) = health(g);
    let Some(feet) = feet_cell(g, &mut rt.t) else {
        return false;
    };
    let Some(eye) = g.eye_position() else {
        return false;
    };
    if hp < rt.last_hp {
        rt.hurt_at = rt.tick;
    }
    rt.last_hp = hp;

    // What is around: every hostile in 32 blocks.
    rt.ignore.retain(|_, until| *until > rt.tick);
    let ignore = rt.ignore.clone();
    let seen: Vec<Seen> = core::targets(g, s, 32.0, false, true, false)
        .into_iter()
        .filter(|t| !ignore.contains_key(&t.id) || t.distance < 2.5)
        .map(|t| {
            let kind = danger_of(&g.mobs[t.index].kind.id);
            let swell = g.mobs[t.index].swell;
            let vis = sees(g, eye, t.center);
            Seen { t, kind, sees: vis, swell }
        })
        .collect();
    rt.mobs_note = seen
        .iter()
        .take(4)
        .map(|x| format!("{}@{:.1}{}", x.t.name, x.t.distance, if x.sees { "" } else { "(hidden)" }))
        .collect::<Vec<_>>()
        .join(",");
    let near = |kinds: &[Danger], range: f64, need_sight: bool| {
        seen.iter().filter(|x| kinds.contains(&x.kind) && x.t.distance <= range && (x.sees || !need_sight || x.t.distance < 2.5)).count()
    };

    // A warden: get far away and stay away from where it was.
    if let Some(w) = seen.iter().find(|x| x.kind == Danger::Warden && x.t.distance < 40.0) {
        rt.flee = Some((w.t.center, rt.tick + 2400));
        if w.t.distance < 20.0 && retreat(g, rt, feet, w.t.center) {
            stop_eating(g, rt);
            stop_hands(g, rt);
            rt.status = "getting away from a warden".to_owned();
            return true;
        }
    }
    if rt.flee.is_some_and(|f| rt.tick > f.1) {
        rt.flee = None;
    }

    let head = add(feet, [0, 1, 0]);
    let head_c = rt.t.at(g, head);
    // Head in a block (sand or gravel fell in): dig it out now. The cells are
    // the ones the eye and the feet are really in: `feet` moves up a cell when
    // its own cell is solid, which is just what fallen gravel does.
    let pos = g.player.as_ref().map_or(eye, |p| [p.position.x, p.position.y, p.position.z]);
    let eye_cell = eye.map(|v| v.floor() as i32);
    let low_cell = [pos[0].floor() as i32, (pos[1] + 0.2).floor() as i32, pos[2].floor() as i32];
    let stuck_in = |g: &Game<'_>, t: &mut Tables, c: P, falls_only: bool| {
        let k = t.at(g, c);
        k & PASS == 0 && k & BREAK != 0 && k & (WATER | LAVA) == 0 && (!falls_only || k & FALLS != 0)
    };
    let buried = if stuck_in(g, &mut rt.t, eye_cell, false) {
        Some(eye_cell)
    } else if stuck_in(g, &mut rt.t, low_cell, true) {
        Some(low_cell)
    } else {
        None
    };
    if let Some(cell) = buried {
        stop_eating(g, rt);
        press(g, rt, &[]);
        g.selected = best_tool(g, cell).0;
        if aim_block(g, cell) {
            core::hold(g, false, true);
            rt.mining = Some(cell);
        }
        rt.status = "digging out".to_owned();
        rt.disturbed = true;
        return true;
    }

    // In lava or burning beside it: out the way the path came, or any safe side.
    let in_lava = (rt.t.at(g, feet) | head_c) & LAVA != 0;
    if in_lava || (fire > 0 && lava_beside(g, &mut rt.t, feet)) {
        stop_eating(g, rt);
        stop_hands(g, rt);
        let back = if rt.at > 0 { rt.path.get(rt.at - 1).map(|s| s.pos) } else { None };
        let pos = g.player.as_ref().map(|p| [p.position.x, p.position.y, p.position.z]).unwrap_or(eye);
        let to = back.filter(|c| safe_cell(g, &mut rt.t, *c)).or_else(|| {
            [[1, 0, 0], [-1, 0, 0], [0, 0, 1], [0, 0, -1]].iter().map(|d| add(feet, *d)).find(|c| safe_cell(g, &mut rt.t, *c))
        });
        if let Some(c) = to {
            yaw_to(g, center(c), pos);
        }
        press(g, rt, &[KeyCode::KeyW, KeyCode::Space]);
        rt.status = "out of the lava".to_owned();
        rt.disturbed = true;
        return true;
    }

    // Air running out: up.
    if head_c & WATER != 0 && air < 150 {
        stop_eating(g, rt);
        stop_hands(g, rt);
        press(g, rt, &[KeyCode::Space]);
        rt.status = "coming up for air".to_owned();
        rt.disturbed = true;
        return true;
    }

    // A creeper swells within 3 blocks and blows up 1.5 s later, which kills a
    // player with no armour: act well before that, also round a corner.
    // While tunnelling away from one camped behind the wall, only a creeper that
    // sees us or swells counts: the one left behind is close by but blind.
    let escaping = rt.escape.is_some();
    let creeper_close = seen.iter().any(|x| {
        x.kind == Danger::Creeper
            && ((x.t.distance < 7.0 && x.sees) || (!escaping && x.t.distance < 4.0) || (x.swell > 0 && x.t.distance < 8.0))
    });
    let melee = near(&[Danger::Melee], 6.0, true);
    let ranged = near(&[Danger::Ranged], 16.0, true);
    let neutral = near(&[Danger::Neutral], 3.0, false);
    let threat = creeper_close || melee > 0 || ranged > 0 || neutral > 0;
    let nearest = seen
        .iter()
        .filter(|x| x.kind != Danger::Warden && (x.sees || x.t.distance < 2.5) && (x.kind != Danger::Neutral || x.t.distance < 3.0))
        .min_by(|a, b| a.t.distance.total_cmp(&b.t.distance));

    // On the way to a spot to dig a bunker at: a few seconds at most.
    if let Some((spot, since)) = rt.to_bunker {
        if feet == spot && on_ground(g) && bunker_ok(g, &mut rt.t, spot) {
            rt.to_bunker = None;
            clear_path(rt);
            rt.seal = Some(rt.tick);
            rt.bunker = Some(spot);
            rt.status = "digging a bunker".to_owned();
            bunker_step(g, s, rt, spot);
            return true;
        }
        let creeper_by = seen.iter().any(|x| x.kind == Danger::Creeper && x.t.distance < 8.0);
        if creeper_by || rt.tick.saturating_sub(since) > 120 || walk(g, s, rt, &Goal::Block(spot)) {
            // Not there in time: walls where it stands (next tick decides).
            rt.to_bunker = None;
            clear_path(rt);
        } else {
            rt.status = "going to dig in".to_owned();
            rt.disturbed = true;
            return true;
        }
    }

    // Walled in: stay until healed and the worst has gone.
    if let Some(since) = rt.seal {
        let done = hp >= 18.0
            && !seen.iter().any(|x| x.kind == Danger::Creeper && x.t.distance < 9.0)
            && near(&[Danger::Ranged], 14.0, false) == 0
            && near(&[Danger::Melee, Danger::Neutral], 5.0, false) <= 1
            && rt.tick.saturating_sub(since) > 40;
        // After 3 minutes at full health: mobs that camp outside the wall (a
        // creeper, zombies) never leave by themselves, so tunnel away from them
        // through the far side, filling the tunnel behind (see the escape below).
        // With only a shooter about, come out and fight it for a while instead.
        let long = rt.tick.saturating_sub(since) > 20 * 180 && hp >= 18.0 && !done;
        let campers: Vec<[f64; 3]> = seen
            .iter()
            .filter(|x| (x.kind == Danger::Creeper && x.t.distance < 7.0) || (matches!(x.kind, Danger::Melee | Danger::Neutral) && x.t.distance < 5.0))
            .map(|x| x.t.center)
            .collect();
        if long && !campers.is_empty() {
            let me = center(feet);
            let n = campers.len() as f64;
            let (cx, cz) = (campers.iter().map(|c| c[0]).sum::<f64>() / n, campers.iter().map(|c| c[2]).sum::<f64>() / n);
            let (dx, dz) = (me[0] - cx, me[2] - cz);
            let len = (dx * dx + dz * dz).sqrt().max(0.1);
            let to = Goal::Xz((me[0] + dx / len * 24.0).floor() as i32, (me[2] + dz / len * 24.0).floor() as i32);
            rt.seal = None;
            rt.bunker = None;
            rt.escape = Some((to, rt.tick));
            rt.behind.clear();
            rt.left_from = Some(feet);
            rt.fails = 0;
            clear_path(rt);
            stop_eating(g, rt);
            rt.status = "tunnelling away from mobs camped outside".to_owned();
            return true;
        }
        let too_long = long;
        if done || too_long {
            if too_long && !done {
                rt.brave_until = rt.tick + 600;
            }
            rt.seal = None;
            rt.bunker = None;
            rt.disturbed = true;
            stop_eating(g, rt);
        } else {
            press(g, rt, &[]);
            stop_hands(g, rt);
            // A mob in a gap of the wall gets hit first.
            // Only one it can see: one behind the wall is out of reach, and the
            // swing would only hit the wall.
            let close = seen
                .iter()
                .filter(|x| x.t.distance < 2.9 && x.kind != Danger::Creeper && x.kind != Danger::Warden)
                .min_by(|a, b| a.t.distance.total_cmp(&b.t.distance));
            if let Some(m) = close
                && rt.eat.is_none()
            {
                // Face it; only if the crosshair lands on it (not on the wall) is it
                // a fight. Line of sight to its middle misses mobs at corners.
                let (yaw, pitch) = (g.yaw, g.pitch);
                core::look_at(g, m.t.center);
                if g.mob_hit().is_some_and(|(i, ..)| i == m.t.index) {
                    if let Some(w) = weapon_slot(g) {
                        g.selected = w;
                    }
                    if core::charged(g) {
                        core::click(g, false);
                    }
                    rt.status = "walled in, fighting".to_owned();
                    return true;
                }
                g.yaw = yaw;
                g.pitch = pitch;
            }
            // Hurt and nothing in reach: food first, so it heals (no healing below
            // 18 food), then the rest of the wall.
            let hungry_hurt = hp < 18.0 && food < 18;
            if (hungry_hurt || rt.eat.is_some()) && eating(g, rt, hp < 20.0 && food < 20) {
                rt.status = "walled in, eating".to_owned();
            } else if let Some(top) = rt.bunker
                && !bunker_closed(g, &mut rt.t, top, feet)
            {
                let creeper_by = seen.iter().any(|x| x.kind == Danger::Creeper && x.t.distance < 6.0);
                if creeper_by || !bunker_step(g, s, rt, top) {
                    // It can't be finished (something gave way): walls instead.
                    rt.bunker = None;
                }
                rt.status = format!("in a bunker, closing it ({hp:.0}/20)");
            } else if rt.bunker.is_none() && !sealed(g, &mut rt.t, feet) {
                seal_step(g, s, rt, feet, nearest.map(|m| m.t.center));
                rt.status = format!("walled in, closing the wall ({hp:.0}/20)");
            } else if !eating(g, rt, hp < 20.0 && food < 20) {
                rt.status = format!("walled in, healing ({hp:.0}/20)");
            } else {
                rt.status = "walled in, eating".to_owned();
            }
            return true;
        }
    }

    // When to wall in: a creeper about to blow, low health with something near,
    // more than two mobs at once, or a shooter while hurt.
    let have_blocks = throwaway_slot(g, s).is_some() || {
        let list = s.list("Baritone", "Throwaway");
        core::inventory_find(g, |i| list.iter().any(|l| l == i)).is_some()
    };
    // A shooter that sees us is walled off at once: walking up to it costs an
    // arrow a second or two, more than a bare player can spare.
    let wall = creeper_close
        || (hp <= 12.0 && (melee > 0 || ranged > 0 || neutral > 0 || near(&[Danger::Melee], 10.0, false) > 0))
        || melee >= 2
        || (ranged > 0 && rt.tick > rt.brave_until);
    // Which shelter. A creeper near: walls, now, the side facing it first; a
    // block between breaks its sight and stops its fuse, and a pit takes too long
    // (one walked to the rim of an open bunker and dropped in). Few gaps (a 1x2
    // tunnel): walls too. Many gaps (a cave): a bunker, here or a few steps away.
    let creeper_near = seen.iter().any(|x| x.kind == Danger::Creeper && x.t.distance < 8.0);
    let gaps = seal_cells(feet, None).iter().filter(|c| rt.t.at(g, **c) & PASS != 0).count();
    let walls_first = have_blocks && (creeper_near || gaps <= 4);
    let bunker_here = wall && !walls_first && on_ground(g) && bunker_ok(g, &mut rt.t, feet);
    if wall && !walls_first && !bunker_here && rt.to_bunker.is_none() && on_ground(g)
        && let Some(spot) = bunker_near(g, &mut rt.t, feet)
    {
        stop_eating(g, rt);
        stop_hands(g, rt);
        clear_path(rt);
        rt.fails = 0;
        rt.to_bunker = Some((spot, rt.tick));
        rt.status = "going to dig in".to_owned();
        return true;
    }
    if wall && (have_blocks || bunker_here) {
        stop_eating(g, rt);
        stop_hands(g, rt);
        press(g, rt, &[]);
        clear_path(rt);
        rt.seal = Some(rt.tick);
        if bunker_here {
            // Down into the rock and a lid on top: sturdier than walls in the open.
            rt.bunker = Some(feet);
            rt.status = "digging a bunker".to_owned();
            bunker_step(g, s, rt, feet);
        } else {
            rt.bunker = None;
            rt.status = "walling in".to_owned();
            seal_step(g, s, rt, feet, nearest.map(|m| m.t.center));
        }
        return true;
    }
    if creeper_close
        && let Some(c) = seen.iter().filter(|x| x.kind == Danger::Creeper).min_by(|a, b| a.t.distance.total_cmp(&b.t.distance))
        && retreat(g, rt, feet, c.t.center)
    {
        rt.status = "backing away from a creeper".to_owned();
        return true;
    }

    // Getting away from a creeper that camped by the wall: walk (digging) to the
    // spot picked, a minute at most, then back to the job with a fresh plan.
    if let Some((goal, since)) = rt.escape.clone() {
        // Each cell left gets filled (feet and head), so nothing follows down the
        // tunnel: the player moves in a closed pocket.
        if rt.left_from.is_some_and(|c| c != feet) {
            let c = rt.left_from.unwrap_or(feet);
            if !rt.path.iter().skip(rt.at).any(|st| st.pos == c) {
                rt.behind.push(add(c, [0, 1, 0]));
                rt.behind.push(c);
            }
            rt.left_from = Some(feet);
        }
        let pos = g.player.as_ref().map_or(center(feet), |p| [p.position.x, p.position.y, p.position.z]);
        rt.behind.retain(|c| rt.t.at(g, *c) & PASS != 0 && core::replaceable(g, *c));
        if let Some(&c) = rt.behind.iter().find(|c| !body_in(pos, **c)) {
            press(g, rt, &[]);
            stop_hands(g, rt);
            if rt.wait > 0 {
                rt.wait -= 1;
            } else {
                // One try per cell: a refused block (a mob standing there) isn't retried.
                place(g, s, rt, c);
                rt.behind.retain(|x| *x != c);
            }
            rt.status = "closing the tunnel behind".to_owned();
            rt.disturbed = true;
            return true;
        }
        let reached = goal.reached(g, &mut rt.t, feet);
        if reached || rt.tick.saturating_sub(since) > 2400 || walk(g, s, rt, &goal) {
            rt.escape = None;
            rt.behind.clear();
            rt.left_from = None;
            rt.fails = 0;
            clear_path(rt);
            rt.disturbed = true;
        } else {
            rt.status = "tunnelling away from mobs camped outside".to_owned();
            rt.disturbed = true;
            return true;
        }
    }

    // Fighting what comes close: face it, hit when the swing is charged, step back
    // while it charges.
    if let Some(m) = nearest.filter(|m| m.kind != Danger::Creeper && (m.t.distance < 6.0 || m.kind == Danger::Ranged && m.t.distance < 16.0)) {
        // One that never comes into reach (across a drop, behind bars) is left alone for a while.
        match rt.fight {
            Some((id, since, close)) if id == m.t.id => {
                let close = if m.t.distance < 2.9 { rt.tick } else { close };
                if rt.tick.saturating_sub(close) > 200 {
                    rt.ignore.insert(id, rt.tick + 600);
                    rt.fight = None;
                    return false;
                }
                rt.fight = Some((id, since, close));
            }
            _ => rt.fight = Some((m.t.id, rt.tick, rt.tick)),
        }
        stop_eating(g, rt);
        stop_hands(g, rt);
        if let Some(w) = weapon_slot(g) {
            g.selected = w;
        }
        core::look_at(g, m.t.center);
        let pos = g.player.as_ref().map(|p| [p.position.x, p.position.y, p.position.z]).unwrap_or(eye);
        let reach = m.t.distance < 2.9;
        if reach && core::charged(g) && g.mob_hit().is_some_and(|(i, ..)| i == m.t.index) {
            core::click(g, false);
            press(g, rt, &[]);
        } else if reach && !core::charged(g) && m.t.distance < 2.2 && m.kind != Danger::Ranged {
            if !retreat(g, rt, feet, m.t.center) {
                press(g, rt, &[]);
            }
        } else if m.kind == Danger::Ranged && !reach {
            // Close the distance on a shooter, one safe step at a time.
            let dx = (m.t.center[0] - pos[0]).signum() as i32;
            let dz = (m.t.center[2] - pos[2]).signum() as i32;
            let step = if (m.t.center[0] - pos[0]).abs() > (m.t.center[2] - pos[2]).abs() { [dx, 0, 0] } else { [0, 0, dz] };
            if safe_cell(g, &mut rt.t, add(feet, step)) {
                press(g, rt, &[KeyCode::KeyW]);
            } else {
                press(g, rt, &[]);
            }
        } else {
            press(g, rt, &[]);
        }
        rt.status = format!("fighting {}", m.t.name);
        rt.disturbed = true;
        rt.moved = rt.tick;
        return true;
    }

    // Eating: when hungry, or hurt and too hungry to heal by itself.
    let calm = !threat && near(&[Danger::Melee, Danger::Ranged, Danger::Creeper], 10.0, false) == 0;
    let want_food = food <= 14 || (hp < 18.0 && food < 18);
    if rt.eat.is_some() || (calm && want_food) {
        press(g, rt, &[]);
        if eating(g, rt, calm && want_food) {
            rt.status = "eating".to_owned();
            rt.moved = rt.tick;
            return true;
        }
    }

    // Hurt, nothing in sight, nothing to eat with: wait for it to heal before more digging.
    if calm && hp <= 6.0 && food >= 18 {
        press(g, rt, &[]);
        stop_hands(g, rt);
        rt.status = format!("resting ({hp:.0}/20)");
        rt.moved = rt.tick;
        return true;
    }

    if calm && drop_junk(g, s, rt) {
        return true;
    }

    // The pickaxe: stop before it breaks, so it can still be repaired.
    if let Some(st) = g.inventory[..9].iter().flatten().find(|st| st.item.ends_with("_pickaxe")) {
        let max = g.res.items().get(&st.item).map_or(0, |i| i.max_damage as i32);
        if max > 0 && max - st.damage as i32 <= 8&& core::count(g, |i| i.ends_with("_pickaxe")) <= 1 {
            rt.worn_out = true;
        }
    }
    false
}

// ----------------------------------------------------------------- the path

pub fn hud(g: &Game<'_>, s: &State, batch: &mut HudBatch) {
    if !s.b("Baritone", "RenderPath") {
        return;
    }
    let Some(cam) = core::camera(g, batch) else {
        return;
    };
    RT.with(|rt| {
        let rt = rt.borrow();
        if rt.process.is_none() {
            return;
        }
        if s.b("Baritone", "BuildRender") {
            build_hud(g, &rt, &cam, batch);
        }
        let lift = |p: P| [f64::from(p[0]) + 0.5, f64::from(p[1]) + 0.1, f64::from(p[2]) + 0.5];
        let path = &rt.path[rt.at.min(rt.path.len())..];
        for w in path.windows(2) {
            if let Some((a, b)) = cam.segment(lift(w[0].pos), lift(w[1].pos)) {
                core::line(g, batch, a, b, 2.0, 0xFF_00_FF_88);
            }
        }
        if let Some(end) = path.last() {
            let min = end.pos.map(f64::from);
            cam.box_edges(g, batch, min, [min[0] + 1.0, min[1] + 2.0, min[2] + 1.0], 0xFF_00_FF_88);
        }
        if let Some(m) = rt.mining.or(rt.digging) {
            let min = m.map(f64::from);
            cam.box_edges(g, batch, min, [min[0] + 1.0, min[1] + 1.0, min[2] + 1.0], 0xFF_FF_33_33);
        }
    });
}

// -------------------------------------------------------------- the commands

const HELP: &[&str] = &[
    "#goto <x y z | x z | y | waypoint | block>   walk there, digging and bridging if allowed",
    "#mine <block...> [count]  mine it: #mine diamond 8, #mine iron gold, #mine *_log 16",
    "#follow <player|mob|players|entities>",
    "#explore [x z]  #farm [range]  #tunnel [length] [width] [height]",
    "#thisway <blocks>  #surface  #come  #axis  #goal <...>  #path",
    "#build <schematic> [x y z]  build a .litematic/.schem/.nbt from schematics/ (drop one on the window)",
    "#buildfast <schematic> [x y z]  bulk-place on a world you host, then fill gaps",
    "#schematics  list them    #pause  #resume  #stop  #status  #find <block>",
    "#set <setting> <value>  #settings   (.set Baritone <setting> <value> too)",
];

fn start(g: &mut Game<'_>, s: &mut State, rt: &mut Rt, process: Proc, message: String) {
    stop(g, rt);
    rt.slot = Some(g.selected);
    rt.tunnel_at = None;
    rt.fails = 0;
    rt.avoid.clear();
    rt.t.banned.clear();
    rt.mined_at = rt.tick;
    rt.process = Some(process);
    rt.moved = rt.tick;
    rt.status = "planning".to_owned();
    if let Some(p) = g.player.as_mut()
        && !s.on("Flight")
    {
        p.flying = false;
    }
    if s.on("Flight") {
        s.say("Baritone: Flight is on and will fight the path; turn it off");
    }
    if let Some(i) = s.index("Baritone") {
        s.set_on(i, true);
    }
    s.say(message);
}

fn parse_goal(g: &Game<'_>, s: &State, feet: P, words: &[&str]) -> Result<Goal, String> {
    let num = |w: &str, base: i32| -> Option<i32> {
        match w.strip_prefix('~') {
            Some("") => Some(base),
            Some(rel) => rel.parse::<i32>().ok().map(|v| base + v),
            None => w.parse::<f64>().ok().map(|v| v.floor() as i32),
        }
    };
    match words {
        [] => Err("Name a place: #goto <x y z | x z | y | waypoint | block>".to_owned()),
        [x, y, z] => match (num(x, feet[0]), num(y, feet[1]), num(z, feet[2])) {
            (Some(x), Some(y), Some(z)) => Ok(Goal::Block([x, y, z])),
            _ => Err("Those aren't coordinates".to_owned()),
        },
        [x, z] => match (num(x, feet[0]), num(z, feet[2])) {
            (Some(x), Some(z)) => Ok(Goal::Xz(x, z)),
            _ => Err("Those aren't coordinates".to_owned()),
        },
        [one] => {
            if let Some(y) = num(one, feet[1]) {
                return Ok(Goal::Y(y));
            }
            let dim = g.dim.id();
            if let Some(w) = s.waypoints.iter().find(|w| w.name.eq_ignore_ascii_case(one) && w.dim == dim) {
                return Ok(Goal::Block(w.pos.map(|v| v.floor() as i32)));
            }
            let names = block_names(one);
            let mut best: Option<(P, f64)> = None;
            let c = center(feet);
            let facts = g.res.facts();
            for dx in -48..=48 {
                for dz in -48..=48 {
                    for dy in -24..=24 {
                        let p = [feet[0] + dx, feet[1] + dy, feet[2] + dz];
                        let state = g.world.block(p[0], p[1], p[2]);
                        if !facts.is_air(state) && name_matches(&names, &facts.get(state).name) {
                            let d = core::dist(c, center(p));
                            if best.is_none_or(|b| d < b.1) {
                                best = Some((p, d));
                            }
                        }
                    }
                }
            }
            match best {
                Some((p, _)) => Ok(Goal::Beside(vec![p])),
                None => Err(format!("No waypoint or block called {one} nearby")),
            }
        }
        _ => Err("#goto takes x y z, x z, y, a waypoint or a block".to_owned()),
    }
}

/// A `#` line.
pub fn command(g: &mut Game<'_>, s: &mut State, line: &str) {
    RT.with(|rt| {
        let rt = &mut *rt.borrow_mut();
        run_command(g, s, rt, line);
    });
}

fn run_command(g: &mut Game<'_>, s: &mut State, rt: &mut Rt, line: &str) {
    let words: Vec<&str> = line.split_whitespace().collect();
    let Some(&cmd) = words.first() else {
        return;
    };
    let args = &words[1..];
    let feet = feet_cell(g, &mut rt.t);
    match cmd.to_ascii_lowercase().as_str() {
        "help" | "?" => {
            s.say("Baritone commands (also .b <command>):");
            for h in HELP {
                s.say(*h);
            }
        }
        "stop" | "cancel" | "forcecancel" | "s" => {
            stop(g, rt);
            s.turn_off("Baritone");
            s.say("Baritone stopped");
        }
        "pause" | "p" => {
            rt.paused = true;
            rt.auto_paused = false;
            s.say("Baritone paused: #resume");
        }
        "resume" | "r" | "unpause" => {
            rt.paused = false;
            rt.moved = rt.tick;
            s.say("Baritone resumed");
        }
        "schematics" | "litematics" => list_schematics(s),
        "buildfast" | "fastbuild" => {
            let Some(feet) = feet else { return; };
            let Some(word) = args.first() else {
                s.say("Usage: #buildfast <schematic> [x y z]");
                return;
            };
            let num = |w: &str, base: i32| -> Option<i32> {
                match w.strip_prefix('~') {
                    Some("") => Some(base),
                    Some(rel) => rel.parse::<i32>().ok().map(|v| base + v),
                    None => w.parse::<f64>().ok().map(|v| v.floor() as i32),
                }
            };
            let origin = match &args[1..] {
                [] => Some(feet),
                [x, y, z] => match (num(x, feet[0]), num(y, feet[1]), num(z, feet[2])) {
                    (Some(x), Some(y), Some(z)) => Some([x, y, z]),
                    _ => None,
                },
                _ => None,
            };
            let Some(origin) = origin else {
                s.say("Usage: #buildfast <schematic> [x y z]");
                return;
            };
            build_fast(g, &mut *s, rt, feet, word, origin);
        }
        "build" | "litematica" | "schematic" | "schem" => {
            let Some(feet) = feet else {
                return;
            };
            let Some(word) = args.first() else {
                list_schematics(s);
                return;
            };
            if word.eq_ignore_ascii_case("list") {
                list_schematics(s);
                return;
            }
            let num = |w: &str, base: i32| -> Option<i32> {
                match w.strip_prefix('~') {
                    Some("") => Some(base),
                    Some(rel) => rel.parse::<i32>().ok().map(|v| base + v),
                    None => w.parse::<f64>().ok().map(|v| v.floor() as i32),
                }
            };
            let origin = match &args[1..] {
                [] => Some(feet),
                [x, y, z] => match (num(x, feet[0]), num(y, feet[1]), num(z, feet[2])) {
                    (Some(x), Some(y), Some(z)) => Some([x, y, z]),
                    _ => None,
                },
                _ => None,
            };
            let Some(origin) = origin else {
                s.say("Usage: #build <schematic> [x y z]");
                return;
            };
            let schem = match find_schematic(word).and_then(|path| read_schematic(g, &path)) {
                Ok(schem) => schem,
                Err(e) => {
                    s.say(format!("Can't build it: {e}"));
                    return;
                }
            };
            let schem = std::rc::Rc::new(schem);
            let message = format!(
                "Building {} ({} x {} x {}, {} blocks) from {} {} {}",
                schem.name, schem.size[0], schem.size[1], schem.size[2], schem.solid, origin[0], origin[1], origin[2]
            );
            start(g, s, rt, Proc::Build, message);
            GUARD.with(|c| *c.borrow_mut() = Some((origin, schem.clone())));
            rt.build = Some(Build {
                schem,
                origin,
                layer: 0,
                todo: Vec::new(),
                scanned_at: 0,
                target: None,
                skip: HashMap::new(),
                tries: HashMap::new(),
                missing: HashMap::new(),
                word: word.to_string(),
                placed: 0,
                rounds: 0,
            });
        }
        "status" | "eta" => {
            let line = match rt.process.is_some() {
                true => format!(
                    "{}; {} steps left, about {:.0}s",
                    rt.status,
                    rt.path.len().saturating_sub(rt.at + 1),
                    rt.cost * (rt.path.len().saturating_sub(rt.at + 1) as f64 / rt.path.len().max(1) as f64) / 20.0
                ),
                false => "Nothing running".to_owned(),
            };
            s.say(line);
        }
        "goto" | "go" | "goal" | "path" | "come" | "surface" | "top" | "axis" | "thisway" | "forward" => {
            let Some(feet) = feet else {
                return;
            };
            let word = cmd.to_ascii_lowercase();
            let goal = match word.as_str() {
                "come" => {
                    // The camera's place, which is the point of it with Freecam on.
                    let at = g.locator_camera.map_or([f64::from(feet[0]), f64::from(feet[1]), f64::from(feet[2])], |c| c.0);
                    Ok(Goal::Block(at.map(|v| v.floor() as i32)))
                }
                "surface" | "top" => Ok(Goal::Surface),
                "axis" => Ok(if feet[0].abs() < feet[2].abs() { Goal::Xz(0, feet[2]) } else { Goal::Xz(feet[0], 0) }),
                "thisway" | "forward" => match args.first().and_then(|v| v.parse::<f64>().ok()) {
                    Some(d) => {
                        let yaw = f64::from(g.yaw).to_radians();
                        Ok(Goal::Xz(
                            (f64::from(feet[0]) - yaw.sin() * d).floor() as i32,
                            (f64::from(feet[2]) + yaw.cos() * d).floor() as i32,
                        ))
                    }
                    None => Err("Usage: #thisway <blocks>".to_owned()),
                },
                "path" => rt.saved.clone().ok_or_else(|| "No goal yet: #goal <x y z>".to_owned()),
                _ => parse_goal(g, s, feet, args),
            };
            match goal {
                Err(e) => s.say(e),
                Ok(goal) if word == "goal" => {
                    s.say(format!("Goal set: {}, #path goes there", goal.label()));
                    rt.saved = Some(goal);
                }
                Ok(goal) => {
                    let label = goal.label();
                    start(g, s, rt, Proc::Goto(goal), format!("Baritone: going to {label}"));
                }
            }
        }
        "mine" => {
            if args.is_empty() {
                s.say("Usage: #mine <block...> [count]");
                return;
            }
            let (list, want) = match args.last().and_then(|v| v.parse::<u32>().ok()) {
                Some(n) => (&args[..args.len() - 1], Some(n)),
                None => (args, None),
            };
            let names: Vec<String> = list.iter().flat_map(|w| block_names(w)).collect();
            let known = names.iter().all(|n| {
                n.starts_with('*') || g.res.facts().states.iter().any(|f| &*f.name == n.as_str())
            });
            if names.is_empty() || !known {
                s.say(format!("No such block: {}", list.join(" ")));
                return;
            }
            rt.scan_names.clear();
            let text = match want {
                Some(n) => format!("Baritone: mining {n} of {}", list.join(", ")),
                None => format!("Baritone: mining {}", list.join(", ")),
            };
            start(g, s, rt, Proc::Mine { names, want, done: 0 }, text);
        }
        "follow" => {
            let who = args.join(" ");
            if who.is_empty() {
                s.say("Usage: #follow <player|mob|players|entities>");
                return;
            }
            start(g, s, rt, Proc::Follow { who: who.clone(), last: None }, format!("Baritone: following {who}"));
        }
        "explore" => {
            let Some(feet) = feet else {
                return;
            };
            let c = match (args.first().and_then(|v| v.parse().ok()), args.get(1).and_then(|v| v.parse().ok())) {
                (Some(x), Some(z)) => (x, z),
                _ => (feet[0], feet[2]),
            };
            start(g, s, rt, Proc::Explore { center: c, index: 1, goal: None }, format!("Baritone: exploring around {} {}", c.0, c.1));
        }
        "farm" => {
            let range = args.first().and_then(|v| v.parse().ok()).unwrap_or(24).clamp(4, 48);
            rt.crops_at = 0;
            start(g, s, rt, Proc::Farm { range }, format!("Baritone: farming within {range} blocks"));
        }
        "tunnel" => {
            let yaw = core::wrap(g.yaw);
            let dir = if yaw.abs() <= 45.0 {
                [0, 1]
            } else if yaw.abs() >= 135.0 {
                [0, -1]
            } else if yaw > 0.0 {
                [-1, 0]
            } else {
                [1, 0]
            };
            let n = |i: usize, d: i32| args.get(i).and_then(|v| v.parse().ok()).unwrap_or(d);
            let (left, width, height) = (n(0, 64).max(1), n(1, 1).clamp(1, 9), n(2, 2).clamp(2, 9));
            start(g, s, rt, Proc::Tunnel { dir, left, width, height }, format!("Baritone: tunnelling {left} blocks, {width}x{height}"));
        }
        "find" => {
            let Some(feet) = feet else {
                return;
            };
            let Some(word) = args.first() else {
                s.say("Usage: #find <block>");
                return;
            };
            let names = block_names(word);
            let facts = g.res.facts();
            let mut hits: Vec<P> = Vec::new();
            for dx in -64..=64 {
                for dz in -64..=64 {
                    for dy in -32..=32 {
                        let p = [feet[0] + dx, feet[1] + dy, feet[2] + dz];
                        let state = g.world.block(p[0], p[1], p[2]);
                        if !facts.is_air(state) && name_matches(&names, &facts.get(state).name) {
                            hits.push(p);
                        }
                    }
                }
            }
            let c = center(feet);
            hits.sort_by(|a, b| core::dist(c, center(*a)).total_cmp(&core::dist(c, center(*b))));
            s.say(format!("{} found nearby", hits.len()));
            for p in hits.iter().take(5) {
                s.say(format!("  {} {} {}", p[0], p[1], p[2]));
            }
        }
        "set" | "setting" => {
            let (Some(name), true) = (args.first(), args.len() >= 2) else {
                s.say("Usage: #set <setting> <value>; #settings lists them");
                return;
            };
            let value = args[1..].join(" ");
            let Some(i) = s.index("Baritone") else {
                return;
            };
            let line = match s.modules[i].sets.iter_mut().find(|x| x.name.eq_ignore_ascii_case(name)) {
                Some(st) => match st.val.parse(&value) {
                    Ok(()) => format!("Baritone {} = {}", st.name, st.val.show()),
                    Err(e) => format!("Baritone {}: {e}", st.name),
                },
                None => format!("No setting {name}"),
            };
            s.dirty = true;
            s.say(line);
        }
        "debug" => {
            let line = debug_line(g, rt);
            s.say(line);
        }
        "settings" => {
            if let Some(i) = s.index("Baritone") {
                let list: Vec<String> = s.modules[i].sets.iter().map(|st| format!("{} = {}", st.name, st.val.show())).collect();
                for l in list {
                    s.say(l);
                }
            }
        }
        "build" | "schematic" | "sel" | "selection" => {
            s.say("Building schematics isn't in Asteroid Client yet");
        }
        other => s.say(format!("Unknown Baritone command {other}: #help lists them")),
    }
}

// ---------------------------------------------------------------- the builder
//
// `#build <file> [x y z]`: builds a schematic (Litematica `.litematic`, Sponge `.schem`,
// or a vanilla structure `.nbt`) with its lowest north-west corner at x y z (where you
// stand by default). Layer by layer from the bottom: wrong blocks are mined, missing
// ones placed facing the way the schematic says (stairs, logs, furnaces, torches...),
// with the items from the inventory, or in Creative from nothing. The path never
// breaks a block the build already got right. Files live in `schematics/` in the game
// folder; dropping one on the window puts it there.

use horizon_core::nbt::Tag;
use horizon_world::registry::BlockStateId;

const DONT_CARE: u32 = u32::MAX;
/// The hotbar slot the builder puts its blocks in (8 holds throwaway blocks).
const BUILD_SLOT: usize = 7;

struct Schematic {
    name: String,
    size: P,
    /// A block state per cell, x fastest, then z, then y; DONT_CARE outside every region.
    cells: Vec<u32>,
    /// Cells that aren't air.
    solid: usize,
}

impl Schematic {
    fn at(&self, r: P) -> u32 {
        if (0..3).any(|a| r[a] < 0 || r[a] >= self.size[a]) {
            return DONT_CARE;
        }
        self.cells[((r[1] * self.size[2] + r[2]) * self.size[0] + r[0]) as usize]
    }
}

fn nbt_int(t: Option<&Tag>) -> Option<i32> {
    match t? {
        Tag::Int(v) => Some(*v),
        Tag::Short(v) => Some(i32::from(*v)),
        Tag::Byte(v) => Some(i32::from(*v)),
        Tag::Long(v) => Some(*v as i32),
        _ => None,
    }
}
fn nbt_xyz(t: Option<&Tag>) -> Option<P> {
    let t = t?;
    Some([nbt_int(t.get("x"))?, nbt_int(t.get("y"))?, nbt_int(t.get("z"))?])
}
fn nbt_list3(t: Option<&Tag>) -> Option<P> {
    match t? {
        Tag::List(l) if l.len() == 3 => Some([nbt_int(l.first())?, nbt_int(l.get(1))?, nbt_int(l.get(2))?]),
        Tag::IntArray(l) if l.len() == 3 => Some([l[0], l[1], l[2]]),
        _ => None,
    }
}

/// `minecraft:oak_stairs[facing=east,half=top]` as a palette entry.
fn state_tag(text: &str) -> Tag {
    let (name, props) = match text.split_once('[') {
        Some((n, rest)) => (n, rest.trim_end_matches(']')),
        None => (text, ""),
    };
    let mut entries = vec![("Name", Tag::String(name.into()))];
    if !props.is_empty() {
        let p: Vec<(&str, Tag)> = props
            .split(',')
            .filter_map(|kv| kv.split_once('='))
            .map(|(k, v)| (k.trim(), Tag::String(v.trim().into())))
            .collect();
        entries.push(("Properties", Tag::compound(p)));
    }
    Tag::compound(entries)
}

fn read_schematic(g: &Game<'_>, path: &std::path::Path) -> Result<Schematic, String> {
    use std::io::Read;
    let raw = std::fs::read(path).map_err(|e| format!("can't read {}: {e}", path.display()))?;
    let mut data = Vec::new();
    if raw.starts_with(&[0x1f, 0x8b]) {
        flate2::read::GzDecoder::new(&raw[..])
            .read_to_end(&mut data)
            .map_err(|e| format!("can't unpack it: {e}"))?;
    } else {
        data = raw;
    }
    let (root, _) = horizon_core::nbt::read_named(&data, horizon_core::nbt::Limits::saved())
        .map_err(|e| format!("not a schematic ({e})"))?;
    let registry = &g.pack.assets.registry;
    let facts = g.res.facts();
    let air = registry.default_state("minecraft:air").map_or(0, |a| a.0);
    // Schematics write vanilla's `Name` and `Properties`; Horizon's saved states are
    // `id` and `properties`.
    let id_of = |tag: &Tag| {
        let horizon = match (tag.get("Name"), tag.get("Properties")) {
            (Some(name), props) => {
                let mut entries = vec![("id", name.clone())];
                if let Some(p) = props {
                    entries.push(("properties", p.clone()));
                }
                Tag::compound(entries)
            }
            _ => tag.clone(),
        };
        registry.saved_state_id(&horizon).map_or(air, |id| id.0)
    };
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let mut cells: Vec<u32>;
    let size: P;
    let root = &root.tag;
    if let Some(Tag::Compound(regions)) = root.get("Regions") {
        // Litematica: regions, each with a palette and tightly packed indices.
        let mut list = Vec::new();
        let (mut lo, mut hi) = ([i32::MAX; 3], [i32::MIN; 3]);
        for r in regions.values() {
            let (Some(pos), Some(sz)) = (nbt_xyz(r.get("Position")), nbt_xyz(r.get("Size"))) else {
                continue;
            };
            if sz.contains(&0) {
                continue;
            }
            let min = [0, 1, 2].map(|a| pos[a] + if sz[a] < 0 { sz[a] + 1 } else { 0 });
            let abs = sz.map(i32::abs);
            for a in 0..3 {
                lo[a] = lo[a].min(min[a]);
                hi[a] = hi[a].max(min[a] + abs[a]);
            }
            list.push((min, abs, r));
        }
        if list.is_empty() {
            return Err("it has no regions".to_owned());
        }
        size = [0, 1, 2].map(|a| hi[a] - lo[a]);
        check_size(size)?;
        cells = vec![DONT_CARE; (size[0] * size[1] * size[2]) as usize];
        for (min, sz, r) in list {
            let (Some(Tag::List(palette)), Some(Tag::LongArray(longs))) = (r.get("BlockStatePalette"), r.get("BlockStates")) else {
                continue;
            };
            let ids: Vec<u32> = palette.iter().map(id_of).collect();
            let bits = ((usize::BITS - ids.len().saturating_sub(1).leading_zeros()) as usize).max(2);
            let mask = (1u64 << bits) - 1;
            let (sx, sz_, sy) = (sz[0] as usize, sz[2] as usize, sz[1] as usize);
            for i in 0..sx * sy * sz_ {
                let start = i * bits;
                let (li, off) = (start / 64, start % 64);
                let Some(&w) = longs.get(li) else {
                    break;
                };
                let mut v = (w as u64) >> off;
                if off + bits > 64
                    && let Some(&w2) = longs.get(li + 1)
                {
                    v |= (w2 as u64) << (64 - off);
                }
                let id = ids.get((v & mask) as usize).copied().unwrap_or(air);
                let (x, z, y) = ((i % sx) as i32, ((i / sx) % sz_) as i32, (i / (sx * sz_)) as i32);
                let p = [min[0] + x - lo[0], min[1] + y - lo[1], min[2] + z - lo[2]];
                cells[((p[1] * size[2] + p[2]) * size[0] + p[0]) as usize] = id;
            }
        }
    } else if let Some(Tag::List(blocks)) = root.get("blocks") {
        // A vanilla structure (`structure_block` / `.nbt`): listed blocks; the rest is left alone.
        size = nbt_list3(root.get("size")).ok_or("a structure without a size")?;
        check_size(size)?;
        let palette = match (root.get("palette"), root.get("palettes")) {
            (Some(Tag::List(p)), _) => p.clone(),
            (_, Some(Tag::List(ps))) => match ps.first() {
                Some(Tag::List(p)) => p.clone(),
                _ => Vec::new(),
            },
            _ => Vec::new(),
        };
        let ids: Vec<u32> = palette.iter().map(id_of).collect();
        cells = vec![DONT_CARE; (size[0] * size[1] * size[2]) as usize];
        for b in blocks {
            let (Some(p), Some(state)) = (nbt_list3(b.get("pos")), nbt_int(b.get("state"))) else {
                continue;
            };
            if (0..3).all(|a| p[a] >= 0 && p[a] < size[a]) {
                cells[((p[1] * size[2] + p[2]) * size[0] + p[0]) as usize] = ids.get(state as usize).copied().unwrap_or(air);
            }
        }
    } else {
        // Sponge `.schem`, version 2 (at the root) or 3 (under `Schematic`, blocks under `Blocks`).
        let s = match root.get("Schematic") {
            Some(t @ Tag::Compound(_)) => t,
            _ => root,
        };
        let w = nbt_int(s.get("Width")).ok_or("not a .litematic, .schem or structure .nbt file")?;
        let h = nbt_int(s.get("Height")).ok_or("a .schem without a height")?;
        let l = nbt_int(s.get("Length")).ok_or("a .schem without a length")?;
        size = [w & 0xFFFF, h & 0xFFFF, l & 0xFFFF];
        check_size(size)?;
        let holder = match s.get("Blocks") {
            Some(t @ Tag::Compound(_)) => t,
            _ => s,
        };
        let (Some(Tag::Compound(palette)), Some(Tag::ByteArray(data))) =
            (holder.get("Palette"), holder.get("BlockData").or_else(|| holder.get("Data")))
        else {
            return Err("a .schem without a palette or block data".to_owned());
        };
        let mut ids = vec![air; palette.len()];
        for (name, idx) in palette {
            if let Some(i) = nbt_int(Some(idx))
                && let Some(slot) = ids.get_mut(i as usize)
            {
                *slot = id_of(&state_tag(&name.to_string_lossy()));
            }
        }
        cells = vec![DONT_CARE; (size[0] * size[1] * size[2]) as usize];
        let (mut i, mut at) = (0usize, 0usize);
        while at < data.len() && i < cells.len() {
            // Varints, x fastest, then z, then y: the same order as `cells`.
            let (mut v, mut shift) = (0u32, 0);
            loop {
                let b = data[at];
                at += 1;
                v |= u32::from(b & 0x7F) << shift;
                shift += 7;
                if b & 0x80 == 0 || at >= data.len() || shift > 28 {
                    break;
                }
            }
            cells[i] = ids.get(v as usize).copied().unwrap_or(air);
            i += 1;
        }
    }
    let solid = cells.iter().filter(|&&c| c != DONT_CARE && !facts.is_air(BlockStateId(c))).count();
    let name = match root.get("Metadata").and_then(|m| m.get("Name")) {
        Some(Tag::String(n)) if !n.to_string_lossy().trim().is_empty() => n.to_string_lossy(),
        _ => stem,
    };
    Ok(Schematic { name, size, cells, solid })
}

fn check_size(size: P) -> Result<(), String> {
    if size.iter().any(|v| *v <= 0) {
        return Err("it's empty".to_owned());
    }
    if size.iter().map(|v| *v as u64).product::<u64>() > 32_000_000 {
        return Err(format!("it's too big ({} x {} x {})", size[0], size[1], size[2]));
    }
    Ok(())
}

/// `schematics/` in the game folder, made when missing.
fn schematics_dir() -> std::path::PathBuf {
    let dir = super::Game::game_dir().join("schematics");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

const SCHEMATIC_KINDS: [&str; 4] = ["litematic", "schem", "schematic", "nbt"];

fn schematic_files() -> Vec<std::path::PathBuf> {
    let mut out: Vec<_> = std::fs::read_dir(schematics_dir())
        .map(|d| {
            d.flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|e| SCHEMATIC_KINDS.contains(&e.to_string_lossy().to_ascii_lowercase().as_str())))
                .collect()
        })
        .unwrap_or_default();
    out.sort();
    out
}

/// The schematic file `word` names: a path, or a file in `schematics/` (any extension,
/// any case, or the start of a name when only one file starts with it).
fn find_schematic(word: &str) -> Result<std::path::PathBuf, String> {
    let direct = std::path::PathBuf::from(word);
    if direct.is_file() {
        return Ok(direct);
    }
    let want = word.to_ascii_lowercase();
    let files = schematic_files();
    let stem = |p: &std::path::PathBuf| p.file_stem().map(|s| s.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    let full = |p: &std::path::PathBuf| p.file_name().map(|s| s.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    if let Some(p) = files.iter().find(|p| full(p) == want || stem(p) == want) {
        return Ok(p.clone());
    }
    let starts: Vec<_> = files.iter().filter(|p| stem(p).starts_with(&want)).collect();
    match starts.as_slice() {
        [one] => Ok((*one).clone()),
        [] => Err(format!("No schematic called {word} in {} (#schematics lists them)", schematics_dir().display())),
        many => Err(format!(
            "{word} could be {}",
            many.iter().map(|p| stem(p)).collect::<Vec<_>>().join(", ")
        )),
    }
}

/// A file dropped on the window (`drop_pack_file`): a schematic is copied into
/// `schematics/` and not handed on as a pack. True when it was one.
pub fn dropped_file(g: &mut Game<'_>, path: &std::path::Path) -> bool {
    let kind = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    if !SCHEMATIC_KINDS.contains(&kind.as_str()) {
        return false;
    }
    let Some(file) = path.file_name() else {
        return false;
    };
    let to = schematics_dir().join(file);
    let name = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let line = match std::fs::copy(path, &to) {
        Ok(_) => match read_schematic(g, &to) {
            Ok(s) => format!(
                "[Asteroid] Schematic {} added ({} x {} x {}, {} blocks). Stand where it goes and type #build {name}",
                s.name, s.size[0], s.size[1], s.size[2], s.solid
            ),
            Err(e) => format!("[Asteroid] Copied {name} to schematics, but it doesn't read: {e}"),
        },
        Err(e) => format!("[Asteroid] Couldn't copy {name} into schematics: {e}"),
    };
    g.native_chat(&line);
    true
}

// What placing a block in the right state takes.

fn dir_of(name: &str) -> Option<P> {
    Some(match name {
        "north" => [0, 0, -1],
        "south" => [0, 0, 1],
        "east" => [1, 0, 0],
        "west" => [-1, 0, 0],
        "up" => [0, 1, 0],
        "down" => [0, -1, 0],
        _ => return None,
    })
}
fn neg(d: P) -> P {
    [-d[0], -d[1], -d[2]]
}

#[derive(Default)]
struct How {
    /// Where the block to click lies from the target, in order of preference, and
    /// where on a side face to click (0..1 up the target), when it matters.
    supports: Vec<(P, Option<f64>)>,
    /// Which way the player has to look as they place it.
    look: Option<P>,
    yaw: Option<f32>,
}

const SIDES4: [P; 4] = [[0, 0, -1], [0, 0, 1], [1, 0, 0], [-1, 0, 0]];
const ALL6: [P; 6] = [[0, -1, 0], [0, 0, -1], [0, 0, 1], [1, 0, 0], [-1, 0, 0], [0, 1, 0]];

/// Blocks with a `facing` that face the way the player looks when placed (else away).
fn faces_look(name: &str) -> bool {
    name.ends_with("_stairs") || name.ends_with("_door") || name.ends_with("_fence_gate") || name.ends_with("_bed")
        || name == "observer"
}

fn how_to_place(name: &str, prop: &dyn Fn(&str) -> Option<String>) -> How {
    let name = name.strip_prefix("minecraft:").unwrap_or(name);
    let mut how = How::default();
    let facing = prop("facing").and_then(|f| dir_of(&f));
    let half_top = matches!(prop("half").as_deref(), Some("top")) || matches!(prop("type").as_deref(), Some("top"));
    let has_half = prop("half").is_some_and(|h| h == "top" || h == "bottom")
        || prop("type").is_some_and(|t| t == "top" || t == "bottom" || t == "double");
    let vertical_first = |how: &mut How, top: bool| {
        let y = if top { 0.75 } else { 0.25 };
        how.supports.push((if top { [0, 1, 0] } else { [0, -1, 0] }, None));
        for d in SIDES4 {
            how.supports.push((d, Some(y)));
        }
    };
    let three_d = matches!(name, "piston" | "sticky_piston" | "dispenser" | "dropper" | "barrel" | "observer" | "crafter")
        || name.ends_with("command_block");
    if let Some(axis) = prop("axis").filter(|_| name != "nether_portal") {
        // Logs, pillars, basalt, chains: the axis of the face clicked.
        let ds: [P; 2] = match axis.as_str() {
            "x" => [[1, 0, 0], [-1, 0, 0]],
            "z" => [[0, 0, 1], [0, 0, -1]],
            _ => [[0, -1, 0], [0, 1, 0]],
        };
        how.supports.extend(ds.map(|d| (d, None)));
    } else if let Some(face) = prop("face") {
        // Buttons, levers, grindstones.
        match (face.as_str(), facing) {
            ("wall", Some(f)) => {
                how.supports.push((neg(f), None));
                how.look = Some(neg(f));
            }
            ("ceiling", f) => {
                how.supports.push(([0, 1, 0], None));
                how.look = f;
            }
            (_, f) => {
                how.supports.push(([0, -1, 0], None));
                how.look = f;
            }
        }
    } else if name == "hopper" {
        match facing {
            Some(f) if f[1] == 0 => how.supports.push((f, None)),
            _ => how.supports.push(([0, -1, 0], None)),
        }
    } else if name == "cocoa" {
        if let Some(f) = facing {
            how.supports.push((f, None));
        }
    } else if (name.contains("wall_") || name == "ladder" || name == "tripwire_hook" || name.ends_with("_wall_fan"))
        && let Some(f) = facing
    {
        // Wall torches, wall signs and banners, heads on walls, ladders: against the block behind.
        how.supports.push((neg(f), None));
        how.look = Some(neg(f));
    } else if matches!(name, "end_rod" | "lightning_rod" | "amethyst_cluster" | "large_amethyst_bud" | "medium_amethyst_bud" | "small_amethyst_bud")
        || name.ends_with("shulker_box")
    {
        // Facing the face clicked.
        if let Some(f) = facing {
            how.supports.push((neg(f), None));
        }
    } else if three_d {
        // Facing (or away from) the way the player looks, up and down too.
        if let Some(f) = facing {
            how.look = Some(if name == "observer" { f } else { neg(f) });
        }
    } else if name.ends_with("_trapdoor") {
        vertical_first(&mut how, half_top);
        // A top-half trapdoor with air above has no vertical block to click. Keep
        // the one side wall whose clicked face equals the schematic's facing too:
        // horizontal clicks force facing from the face, so this stays correct.
        how.supports.retain(|(d, _)| d[1] != 0 || facing.is_some_and(|f| neg(f) == *d));
        if let Some(f) = facing {
            how.look = Some(neg(f));
        }
    } else if let Some(f) = facing.filter(|f| f[1] == 0) {
        how.look = Some(if name == "anvil" || name.ends_with("_anvil") {
            // An anvil faces a quarter turn from the player: look a quarter turn back.
            [f[2], 0, -f[0]]
        } else if faces_look(name) {
            f
        } else {
            neg(f)
        });
    }
    if has_half && how.supports.is_empty() {
        vertical_first(&mut how, half_top);
    }
    if let Some(r) = prop("rotation").and_then(|r| r.parse::<f32>().ok()) {
        // Standing signs, banners and heads: 16 steps, 0 facing south.
        how.yaw = Some(r * 22.5 - 180.0);
        if how.supports.is_empty() {
            how.supports.push(([0, -1, 0], None));
        }
    }
    if how.supports.is_empty() {
        how.supports.extend(ALL6.map(|d| (d, None)));
    }
    how
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Placed {
    /// Clicked: the block should be there next tick.
    Clicked,
    /// Turned to face the way the block wants: the click comes next tick, once the
    /// server has the new view (it places by the view it last heard, not this tick's).
    Aimed,
    /// No support it names is there, solid and in reach.
    NoSupport,
}

/// How far the builder places from. A host accepts a click up to the block reach + 1.0: most of
/// that is used, to place from where it stands instead of walking to every cell.
fn build_reach(g: &Game<'_>) -> f64 {
    g.reach() + 0.5
}

/// Places the selected item at `target` the way `how` says.
fn place_as(g: &mut Game<'_>, target: P, slot: usize, how: &How) -> Placed {
    let Some(eye) = g.eye_position() else {
        return Placed::NoSupport;
    };
    let reach = build_reach(g);
    for (d, y) in &how.supports {
        let support = add(target, *d);
        if !core::solid(g, support) {
            continue;
        }
        let face = neg(*d);
        let mut point = [0, 1, 2].map(|a| f64::from(support[a]) + 0.5 + f64::from(face[a]) * 0.5);
        if d[1] == 0
            && let Some(y) = y
        {
            point[1] = f64::from(target[1]) + y;
        }
        if core::dist(eye, point) > reach {
            continue;
        }
        return place_on(g, slot, how, eye, support, face, point);
    }
    // Name the EMPTY target cell as the hit. Horizon's placement writes at the
    // clicked cell when it is replaceable (air is), and a Horizon host accepts a
    // guest's named block position in survival too (only reach is checked), so
    // a floating block lands on `target`. Plain blocks pass can_survive in air;
    // support-dependent blocks fall back to the real-support path above.
    if core::replaceable(g, target)
        && core::dist(eye, mid(target)) <= reach
    {
        let face = neg(how.supports.first().map_or([0, -1, 0], |(d, _)| *d));
        // Plain blocks need no orientation from the view: a synthetic hit on the
        // empty cell places them this tick, with no aim tick in between.
        if how.look.is_none() && how.yaw.is_none() {
            g.selected = slot;
            g.forced_hit = Some(super::Hit { pos: target, face, point: mid(target), inside: false });
            core::click(g, true);
            return Placed::Clicked;
        }
        return place_on(g, slot, how, eye, target, face, mid(target));
    }
    Placed::NoSupport
}

/// Aims (two-step) and right-clicks once with `forced_hit` on `support`/`face`.
fn place_on(
    g: &mut Game<'_>, slot: usize, how: &How,
    eye: [f64; 3], support: P, face: P, point: [f64; 3],
) -> Placed {
    let (mut yaw, mut pitch) = core::angles(eye, point);
    if let Some(l) = how.look {
        if l[1] == 0 {
            yaw = (-f64::from(l[0])).atan2(f64::from(l[2])).to_degrees() as f32;
            pitch = 0.0;
        } else {
            pitch = if l[1] > 0 { -89.0 } else { 89.0 };
        }
    }
    if let Some(y) = how.yaw {
        yaw = y;
    }
    let ready = g.selected == slot && core::wrap(yaw - g.yaw).abs() < 1.0 && (pitch - g.pitch).abs() < 1.0;
    g.selected = slot;
    g.yaw += core::wrap(yaw - g.yaw);
    g.pitch = pitch;
    if !ready {
        return Placed::Aimed;
    }
    g.forced_hit = Some(super::Hit { pos: support, face, point, inside: false });
    core::click(g, true);
    Placed::Clicked
}

// The build itself.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Need {
    Done,
    Place,
    Break,
}

struct Build {
    schem: std::rc::Rc<Schematic>,
    origin: P,
    /// The lowest layer (schematic y) with work left.
    layer: i32,
    /// What the current layers still need, and when they were last read.
    todo: Vec<(P, Need)>,
    scanned_at: u64,
    target: Option<(P, Need, u64)>,
    /// Cells left for now, until a tick.
    skip: HashMap<P, u64>,
    tries: HashMap<P, u32>,
    /// Cells waiting for an item the inventory lacks, and which.
    missing: HashMap<P, String>,
    /// The schematic as it was asked for, to ask for it again.
    word: String,
    placed: u32,
    /// Times everything left was waiting and was tried again at once.
    rounds: u32,
}

thread_local! {
    /// The build in progress, for the path search: it never breaks a block the build got right.
    static GUARD: RefCell<Option<(P, std::rc::Rc<Schematic>)>> = const { RefCell::new(None) };
}

fn sub(a: P, b: P) -> P {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

/// A block the build already placed right (same block, any state).
fn guarded(g: &Game<'_>, p: P) -> bool {
    GUARD.with(|c| {
        let c = c.borrow();
        let Some((origin, schem)) = c.as_ref() else {
            return false;
        };
        let d = schem.at(sub(p, *origin));
        if d == DONT_CARE {
            return false;
        }
        let facts = g.res.facts();
        let want = BlockStateId(d);
        if facts.is_air(want) {
            return false;
        }
        let w = g.world.block(p[0], p[1], p[2]);
        w.0 == d || facts.get(w).name == facts.get(want).name
    })
}

/// Blocks a schematic can hold that can't be placed as such (the other half of a
/// door or a bed, fluids, portals, fire...): left as they come.
fn unplaceable(g: &Game<'_>, state: BlockStateId) -> bool {
    let facts = g.res.facts();
    let f = facts.get(state);
    if f.fluid != horizon_client::blocks::Fluid::None || &*f.item == "minecraft:air" {
        return true;
    }
    let props = g.pack.assets.registry.state(state).map(|s| &s.properties);
    let p = |k: &str| props.and_then(|m| m.get(k)).map(|v| v.as_str());
    // The upper half of a door or tall plant, a bed's head, a piston's head.
    matches!(p("half"), Some("upper")) || matches!(p("part"), Some("head")) || f.name.ends_with("piston_head")
}

fn need_at(g: &Game<'_>, s: &State, schem: &Schematic, origin: P, p: P) -> Need {
    let d = schem.at(sub(p, origin));
    if d == DONT_CARE {
        return Need::Done;
    }
    let facts = g.res.facts();
    let want = BlockStateId(d);
    let w = g.world.block(p[0], p[1], p[2]);
    let wf = facts.get(w);
    let clearable = |g: &Game<'_>| {
        !facts.is_air(w) && wf.fluid == horizon_client::blocks::Fluid::None && wf.hardness >= 0.0 && !guarded(g, p)
    };
    if facts.is_air(want) {
        return if s.b("Baritone", "BuildClear") && clearable(g) { Need::Break } else { Need::Done };
    }
    if w.0 == d || unplaceable(g, want) {
        return Need::Done;
    }
    let wantf = facts.get(want);
    if wf.name == wantf.name {
        // A bottom slab where a double one goes: place the second half on it.
        let props = g.pack.assets.registry.state(want).map(|s| &s.properties);
        if props.and_then(|m| m.get("type")).is_some_and(|t| t == "double") {
            return Need::Place;
        }
        return if s.b("Baritone", "BuildStrict") && wf.hardness >= 0.0 { Need::Break } else { Need::Done };
    }
    if facts.is_air(w) || wf.replaceable || wf.fluid != horizon_client::blocks::Fluid::None {
        return Need::Place;
    }
    if s.b("Baritone", "BuildClear") && wf.hardness >= 0.0 { Need::Break } else { Need::Done }
}

/// Reads the lowest layers with work left (more while all of a layer's work waits).
fn build_scan(g: &Game<'_>, s: &State, b: &mut Build, tick: u64) {
    b.todo.clear();
    b.scanned_at = tick;
    let size = b.schem.size;
    let mut y = b.layer;
    let mut lowest_open = None;
    let mut held = None;
    while y < size[1] {
        let mut here = Vec::new();
        for z in 0..size[2] {
            for x in 0..size[0] {
                let p = add(b.origin, [x, y, z]);
                if !loaded(g, p) {
                    continue;
                }
                let need = need_at(g, s, &b.schem, b.origin, p);
                if need != Need::Done {
                    here.push((p, need));
                }
            }
        }
        if here.is_empty() {
            if lowest_open.is_none() {
                b.layer = y + 1;
            }
            y += 1;
            continue;
        }
        lowest_open.get_or_insert(y);
        let waiting = here.iter().all(|(p, _)| b.skip.get(p).is_some_and(|until| *until > tick));
        // Up to three layers past one whose work all waits; one that only lacks items holds up none.
        if !here.iter().all(|(p, _)| b.missing.contains_key(p)) {
            held.get_or_insert(y);
        }
        b.todo.extend(here);
        if !waiting || held.is_some_and(|h| y >= h + 3) {
            break;
        }
        y += 1;
    }
}

/// The hotbar slot holding `item`: moved there from the inventory, or in Creative made
/// there. None this tick (a move under way, or none to be had).
fn build_item(g: &mut Game<'_>, s: &State, item: &str) -> Option<usize> {
    if let Some(i) = core::hotbar_find(g, |i| i == item) {
        return Some(i);
    }
    if let Some(i) = core::inventory_find(g, |i| i == item)
        && core::inventory_menu(g)
    {
        core::swap_slot(g, i, BUILD_SLOT);
        return None;
    }
    if g.creative && s.b("Baritone", "BuildCreativeItems") && g.items().get(item).is_some() {
        g.inventory[BUILD_SLOT] = Some(horizon_client::items::ItemStack::new(item, 64));
        g.send_creative_slots();
        return Some(BUILD_SLOT);
    }
    None
}

fn build_tick(g: &mut Game<'_>, s: &mut State, rt: &mut Rt, mut b: Build) {
    let tick = rt.tick;
    let Some(feet) = feet_cell(g, &mut rt.t) else {
        rt.build = Some(b);
        return;
    };
    if rt.wait > 0 {
        rt.wait -= 1;
    }
    // Is the current target done, or stuck?
    if let Some((p, _, since)) = b.target {
        let need = need_at(g, s, &b.schem, b.origin, p);
        if need == Need::Done {
            if b.target.is_some_and(|t| t.1 == Need::Place) {
                b.placed += 1;
                // Progress means earlier stalls are behind us: don't let a long
                // build burn its lifetime retry budget on transient hiccups.
                b.rounds = 0;
            }
            stop_hands(g, rt);
            b.target = None;
            b.missing.remove(&p);
            b.todo.retain(|(q, _)| *q != p);
        } else if tick > since + 400 {
            // Twenty seconds without getting it: another first.
            if s.b("Baritone", "DebugLog") {
                build_log(g, &format!("gave up on {p:?} for now ({need:?}) from {feet:?}"));
            }
            stop_hands(g, rt);
            b.skip.insert(p, tick + 600);
            b.target = None;
            clear_path(rt);
        } else {
            b.target = Some((p, need, since));
        }
    }
    if b.target.is_none() && (b.todo.is_empty() || tick >= b.scanned_at + 40) {
        build_scan(g, s, &mut b, tick);
        if b.todo.is_empty() {
            rt.build = None;
            GUARD.with(|c| *c.borrow_mut() = None);
            finish(g, s, rt, format!("Built {} ({} blocks placed)", b.schem.name, b.placed));
            return;
        }
    }
    if b.target.is_none() {
        // The nearest cell with work that isn't waiting; one to place needs a block beside it.
        let eye = [f64::from(feet[0]) + 0.5, f64::from(feet[1]) + 1.62, f64::from(feet[2]) + 0.5];
        let pick = b
            .todo
            .iter()
            .filter(|(p, _)| b.skip.get(p).is_none_or(|until| *until <= tick))
            .filter(|(p, need)| {
                *need == Need::Break
                    || ALL6.iter().any(|d| core::solid(g, add(*p, *d)))
                    || place_on_self(g, &b, *p)
                    // place_as falls back to a hit on the empty cell itself, so
                    // a floating cell needs no neighbour to click on.
                    || *need == Need::Place
            })
            .min_by(|a, c| core::dist(eye, mid(a.0)).total_cmp(&core::dist(eye, mid(c.0))))
            .copied();
        match pick {
            Some((p, need)) => b.target = Some((p, need, tick)),
            None => {
                // Everything read last time waits: is there work further up?
                if b.scanned_at < tick {
                    build_scan(g, s, &mut b, tick);
                    if b.todo.iter().any(|(p, _)| b.skip.get(p).is_none_or(|until| *until <= tick)) {
                        rt.build = Some(b);
                        return;
                    }
                }
                // A cell with nothing solid beside it can't be placed against. Park those
                // for a while instead of letting one floating block stall the whole build.
                let mut parked = 0;
                for (p, need) in &b.todo {
                    if *need == Need::Place
                        && b.skip.get(p).is_none_or(|until| *until <= tick)
                        && !ALL6.iter().any(|d| core::solid(g, add(*p, *d)))
                        && !place_on_self(g, &b, *p)
                    {
                        b.skip.insert(*p, tick + 120);
                        parked += 1;
                    }
                }
                if parked > 0 {
                    b.todo.retain(|(p, _)| b.skip.get(p).is_none_or(|until| *until <= tick));
                    rt.status = format!("building {}: {} blocks need support, skipping them", b.schem.name, parked);
                    rt.build = Some(b);
                    return;
                }
                if !b.todo.is_empty() && b.todo.iter().all(|(p, _)| b.missing.contains_key(p)) {
                    let msg = format!(
                        "Built {} ({} blocks placed) except {}: the inventory needs {}. Get them, then #build {} {} {} {}",
                        b.schem.name, b.placed, b.todo.len(), missing_line(&b.missing), b.word, b.origin[0], b.origin[1], b.origin[2]
                    );
                    rt.build = None;
                    GUARD.with(|c| *c.borrow_mut() = None);
                    finish(g, s, rt, msg);
                    return;
                }
                // Only blocks set aside are left: try them again now, a few rounds at most.
                b.rounds += 1;
                if b.rounds > 5 {
                    let sample: Vec<String> = b.todo.iter().take(5).map(|(p, n)| format!("{p:?}:{n:?}")).collect();
                    let msg = format!(
                        "Built {} ({} blocks placed), except {} it couldn't reach or place: {}",
                        b.schem.name,
                        b.placed,
                        b.todo.len(),
                        sample.join(" ")
                    );
                    rt.build = None;
                    GUARD.with(|c| *c.borrow_mut() = None);
                    finish(g, s, rt, msg);
                    return;
                }
                b.skip.retain(|p, _| b.missing.contains_key(p) || !b.todo.iter().any(|(q, _)| q == p));
                b.tries.clear();
                rt.status = format!("building {}: trying {} blocks again", b.schem.name, b.todo.len());
                press(g, rt, &[]);
                rt.build = Some(b);
                return;
            }
        }
    }
    let Some((target, need, _)) = b.target else {
        rt.build = Some(b);
        return;
    };
    rt.status = format!(
        "building {}: layer {}/{}, {} here, {} placed",
        b.schem.name,
        target[1] - b.origin[1] + 1,
        b.schem.size[1],
        b.todo.len(),
        b.placed
    );
    let pos = g.player.as_ref().map(|p| [p.position.x, p.position.y, p.position.z]).unwrap_or_default();
    let eye = g.eye_position().unwrap_or(pos);
    let close = core::dist(eye, mid(target)) <= build_reach(g);
    let in_body = body_in(pos, target);
    if close && (need == Need::Break || !in_body) && on_ground(g) {
        clear_path(rt);
        press(g, rt, &[]);
        match need {
            Need::Break => {
                if !mine(g, s, rt, target) {
                    stop_hands(g, rt);
                }
            }
            Need::Place => {
                stop_hands(g, rt);
                if rt.wait > 0 {
                    rt.build = Some(b);
                    return;
                }
                let want = BlockStateId(b.schem.at(sub(target, b.origin)));
                let item = g.res.facts().get(want).item.to_string();
                let Some(slot) = build_item(g, s, &item) else {
                    if core::inventory_find(g, |i| i == item).is_none() {
                        // Every cell read that wants this item waits, not only this one.
                        for (p, need) in &b.todo {
                            let want = BlockStateId(b.schem.at(sub(*p, b.origin)));
                            if *need == Need::Place && *g.res.facts().get(want).item == *item {
                                b.missing.insert(*p, item.clone());
                                b.skip.insert(*p, tick + 600);
                            }
                        }
                        b.target = None;
                    }
                    rt.build = Some(b);
                    return;
                };
                if rt.slot.is_none() {
                    rt.slot = Some(g.selected);
                }
                let name = g.res.facts().get(want).name.to_string();
                let props: Vec<(String, String)> = g
                    .pack
                    .assets
                    .registry
                    .state(want)
                    .map(|st| st.properties.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect())
                    .unwrap_or_default();
                let prop = |k: &str| props.iter().find(|(kk, _)| kk == k).map(|(_, v)| v.clone());
                let placed = if place_on_self(g, &b, target) {
                    // The second half of a double slab: on top of the first.
                    if core::use_on(g, target, [0, 1, 0], slot) { Placed::Clicked } else { Placed::NoSupport }
                } else {
                    place_as(g, target, slot, &how_to_place(&name, &prop))
                };
                if s.b("Baritone", "DebugLog") {
                    build_log(g, &format!("place {name} at {target:?}: {placed:?} (from {feet:?})"));
                }
                if placed == Placed::Aimed {
                    rt.build = Some(b);
                    return;
                }
                let tries = b.tries.entry(target).or_insert(0);
                *tries += 1;
                let clicked = placed == Placed::Clicked;
                if !clicked || *tries > 4 {
                    b.skip.insert(target, tick + if clicked { 120 } else { 40 });
                    b.target = None;
                }
                rt.wait = 1;
            }
            Need::Done => {}
        }
        rt.build = Some(b);
        return;
    }
    stop_hands(g, rt);
    // The search measures from the middle of a cell and the player can stand up to 0.71 off it:
    // ask for that much less, or it can arrive and still be too far away to place anything.
    let goal = Goal::Reach(target, (build_reach(g) - 0.72).max(2.5));
    if rt.path.last().is_none_or(|l| !goal.reached(g, &mut rt.t, l.pos)) && rt.plan.is_none() {
        clear_path(rt);
    }
    if walk(g, s, rt, &goal) {
        if s.b("Baritone", "DebugLog") {
            build_log(g, &format!("no way to reach {target:?} from {feet:?}"));
        }
        rt.fails = 0;
        clear_path(rt);
        b.skip.insert(target, tick + 120);
        b.target = None;
    }
    rt.build = Some(b);
}

fn build_log(g: &Game<'_>, line: &str) {
    use std::io::Write;
    let dir = g.native_data_dir(core::ID);
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("baritone-debug.log")) {
        let _ = writeln!(f, "build: {line}");
    }
}

/// A double slab whose bottom half is already there.
fn place_on_self(g: &Game<'_>, b: &Build, p: P) -> bool {
    let d = b.schem.at(sub(p, b.origin));
    if d == DONT_CARE {
        return false;
    }
    let w = g.world.block(p[0], p[1], p[2]);
    let facts = g.res.facts();
    w.0 != d && facts.get(w).name == facts.get(BlockStateId(d)).name
}

fn missing_line(m: &HashMap<P, String>) -> String {
    let mut n: HashMap<&str, usize> = HashMap::new();
    for item in m.values() {
        *n.entry(item.trim_start_matches("minecraft:")).or_insert(0) += 1;
    }
    let mut v: Vec<_> = n.into_iter().collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    v.iter().take(8).map(|(item, n)| format!("{n} {item}")).collect::<Vec<_>>().join(", ")
}

/// Outlines of what the build still does nearby: cyan to place, red to clear, and the
/// schematic's box.
fn build_hud(g: &Game<'_>, rt: &Rt, cam: &core::Cam, batch: &mut HudBatch) {
    let Some(b) = rt.build.as_ref() else {
        return;
    };
    let lo = b.origin.map(f64::from);
    let hi = [0, 1, 2].map(|a| lo[a] + f64::from(b.schem.size[a]));
    cam.box_edges(g, batch, lo, hi, 0x80_A0_A0_FF);
    let eye = g.eye_position().unwrap_or(lo);
    let mut near: Vec<&(P, Need)> = b.todo.iter().collect();
    near.sort_by(|a, c| core::dist(eye, mid(a.0)).total_cmp(&core::dist(eye, mid(c.0))));
    for (p, need) in near.into_iter().take(96) {
        let min = p.map(f64::from);
        let color = if *need == Need::Break { 0xC0_FF_40_40 } else { 0xC0_40_E0_FF };
        cam.box_edges(g, batch, min, [min[0] + 1.0, min[1] + 1.0, min[2] + 1.0], color);
    }
}

fn list_schematics(s: &mut State) {
    let files = schematic_files();
    if files.is_empty() {
        s.say(format!("No schematics yet: put .litematic files in {} or drop one on the window", schematics_dir().display()));
        return;
    }
    s.say(format!("Schematics ({}): #build <name> [x y z]", files.len()));
    for f in files.iter().take(20) {
        if let Some(name) = f.file_name() {
            s.say(format!("  {}", name.to_string_lossy()));
        }
    }
}

// ---------------------------------------------------------------- flying a #goto
//
// With ElytraFly on (an elytra worn) or BoatFly on (in a boat), `#goto` flies: straight
// toward the goal at a height that clears the ground ahead, then down onto it. The
// modules take the way to go from `FLY_INPUT` in place of the keys, so a boat is never
// left by the Shift a descent would take.

/// "elytra" or "boat" when `#goto` should fly.
fn fly_mode(g: &Game<'_>, s: &State) -> Option<&'static str> {
    if s.on("BoatFly") && g.riding.is_some_and(|id| g.boats.iter().any(|b| b.id == id)) {
        return Some("boat");
    }
    if s.on("ElytraFly") {
        let gliding = g.player.as_ref().is_some_and(|p| p.fall_flying);
        let worn = g.armor.iter().flatten().any(|st| &*st.item == "minecraft:elytra");
        if gliding || worn {
            return Some("elytra");
        }
    }
    None
}

/// Where a goal is to fly to: x, z (block centres) and the feet's height, when it has one.
fn fly_target(g: &Game<'_>, goal: &Goal) -> Option<([f64; 2], Option<f64>)> {
    let at = |b: P| ([f64::from(b[0]) + 0.5, f64::from(b[2]) + 0.5], Some(f64::from(b[1])));
    match goal {
        Goal::Block(b) | Goal::Near(b, _) | Goal::Reach(b, _) => Some(at(*b)),
        Goal::Beside(list) => list.first().map(|b| at(add(*b, [0, 1, 0]))),
        Goal::Xz(x, z) => Some(([f64::from(*x) + 0.5, f64::from(*z) + 0.5], None)),
        Goal::Y(y) => g.player.as_ref().map(|p| ([p.position.x, p.position.z], Some(f64::from(*y)))),
        Goal::Surface => None,
    }
}

/// The top of the highest block in the column at x, z, looking from 30 above `from` down.
fn ground_top(g: &Game<'_>, x: f64, z: f64, from: i32) -> i32 {
    let (bx, bz) = (x.floor() as i32, z.floor() as i32);
    if !loaded(g, [bx, from, bz]) {
        return from;
    }
    for y in (from - 96..=from + 30).rev() {
        let state = g.world.block(bx, y, bz);
        let facts = g.res.facts();
        if !facts.is_air(state) && (core::solid(g, [bx, y, bz]) || facts.get(state).fluid != horizon_client::blocks::Fluid::None) {
            return y + 1;
        }
    }
    from - 96
}

/// One tick of flight. Some(true) once there, Some(false) on the way, None when it can't.
/// Stops dead on arrival: the boat or the player keeps no speed to drift on with.
fn fly_halt(g: &mut Game<'_>) {
    if let Some(id) = g.riding
        && let Some(b) = g.boats.iter().position(|b| b.id == id)
    {
        g.boats.update(b, |b| {
            b.velocity.x = 0.0;
            b.velocity.z = 0.0;
            b.velocity.y = b.velocity.y.min(0.0);
        });
    }
    if let Some(p) = g.player.as_mut() {
        p.velocity.x = 0.0;
        p.velocity.z = 0.0;
    }
}

fn fly_tick(g: &mut Game<'_>, rt: &mut Rt, goal: &Goal, mode: &str, speed: f64, floor: f64) -> Option<bool> {
    // A boat never goes below its floor, so a goal under it is reached at the floor.
    let (target, ty) = fly_target(g, goal)?;
    let ty = ty.map(|y| y.max(floor));
    let p = g.player.as_ref()?;
    let pos = [p.position.x, p.position.y, p.position.z];
    let (gliding, ground) = (p.fall_flying, p.ground.on_ground);
    let (dx, dz) = (target[0] - pos[0], target[1] - pos[2]);
    let dist = (dx * dx + dz * dz).sqrt();
    let near_y = ty.is_none_or(|y| (pos[1] - y).abs() < 1.3);
    if dist < 1.0 && near_y && (mode == "boat" || ground || ty.is_none()) {
        return Some(true);
    }
    // An elytra opens in the air: jump, then press jump again while falling.
    if mode == "elytra" && !gliding {
        core::FLY_INPUT.with(|c| c.set(None));
        rt.status = format!("taking off for {}", goal.label());
        if ground || rt.tick % 2 == 0 {
            press(g, rt, &[KeyCode::Space]);
        } else {
            press(g, rt, &[]);
        }
        return Some(false);
    }
    press(g, rt, &[]);
    let dir = if dist > 0.6 { (dx / dist, dz / dist) } else { (0.0, 0.0) };
    // The highest ground under the next stretch of the way.
    let from = pos[1].floor() as i32;
    let ahead = dist.min(28.0);
    let mut top = ground_top(g, pos[0], pos[2], from);
    for k in 1..=14 {
        let d = ahead * f64::from(k) / 14.0;
        top = top.max(ground_top(g, pos[0] + dir.0 * d, pos[2] + dir.1 * d, from));
    }
    let clearance = if mode == "boat" { 3.0 } else { 5.0 };
    let cruise = f64::from(top) + clearance;
    let want = match ty {
        // Over the goal: down to it (or onto what is there).
        Some(y) if dist < 4.0 => y.max(f64::from(ground_top(g, target[0], target[1], from))),
        Some(y) if dist < 12.0 => cruise.min(y + clearance).max(y),
        _ => cruise,
    };
    let mut v: i8 = if pos[1] < want - 0.4 {
        1
    } else if pos[1] > want + 0.6 {
        -1
    } else {
        0
    };
    // A wall right ahead at the body's height: up first.
    let mut go = dir;
    let blocked = (1..=2).any(|d| {
        let c = [(pos[0] + dir.0 * f64::from(d)).floor() as i32, pos[1].floor() as i32, (pos[2] + dir.1 * f64::from(d)).floor() as i32];
        core::solid(g, c) || core::solid(g, add(c, [0, 1, 0]))
    });
    if blocked {
        let solid_at = |g: &Game<'_>, x: f64, y: f64, z: f64| core::solid(g, [x.floor() as i32, y.floor() as i32, z.floor() as i32]);
        let ceiling = solid_at(g, pos[0], pos[1] + 2.0, pos[2]);
        if !ceiling {
            go = (0.0, 0.0);
            v = 1;
        } else {
            // A wall ahead and a roof over the head (under trees, in a cave mouth): slide
            // sideways, to whichever side is open, until there is sky to climb into.
            let sides = [(-dir.1, dir.0), (dir.1, -dir.0), (-dir.0, -dir.1)];
            go = sides
                .into_iter()
                .find(|d| !solid_at(g, pos[0] + d.0 * 1.5, pos[1], pos[2] + d.1 * 1.5) && !solid_at(g, pos[0] + d.0 * 1.5, pos[1] + 1.0, pos[2] + d.1 * 1.5))
                .unwrap_or((0.0, 0.0));
            v = if go == (0.0, 0.0) { -1 } else { 0 };
        }
    }
    // Slow down near the goal: never more than half the way left in one tick.
    let k = (dist / (speed.max(0.1) * 2.0)).min(1.0);
    go = (go.0 * k, go.1 * k);
    core::FLY_INPUT.with(|c| c.set(Some((go.0, go.1, v))));
    if dist > 0.6 {
        yaw_to(g, [target[0], pos[1], target[1]], pos);
    }
    rt.status = format!("flying to {} ({mode}, {:.0} blocks)", goal.label(), dist);
    Some(false)
}

// ---------------------------------------------------------------- bulk build
// A host can write a whole schematic in one server tick with Horizon's bulk
// edit API. The job is handed from the client thread to the server thread by a
// mutex queue; anything the edit misses is filled by the normal click builder.

/// What `#buildfast` asked for, until the level it is for ticks.
struct BulkJob {
    name: String,
    dimension: String,
    edit: mod_api::BlockEdit,
    expected: u64,
}
static BULK_JOB: Mutex<Option<BulkJob>> = Mutex::new(None);
static BULK_RESULT: Mutex<Option<(String, u64, Result<u64, String>)>> = Mutex::new(None);

/// After each level of the world's own server ticks. Every level comes through here in turn, so
/// the job waits for its own: the blocks belong to the dimension the player was in.
pub fn bulk_level_tick(g: &mut Game<'_>, level: mod_api::LevelRef) {
    if level.dimension() != g.dim.key() {
        return;
    }
    let dimension = g.dim.id().to_string();
    let job = match BULK_JOB.lock() {
        Ok(mut slot) if slot.as_ref().is_some_and(|j| j.dimension == dimension) => slot.take(),
        _ => None,
    };
    // Taken out whether it works or not: an edit the game refuses once is refused each tick.
    let Some(job) = job else { return };
    let result = g.edit_blocks(&dimension, &job.edit);
    if let Ok(mut slot) = BULK_RESULT.lock() {
        *slot = Some((job.name, job.expected, result));
    }
}

/// Build a vertical-run edit from the schematic's decoded cells. Block entities
/// get their vanilla defaults; the click pass fixes any cell the edit misses.
fn bulk_edit(g: &Game<'_>, schem: &Schematic, origin: P) -> mod_api::BlockEdit {
    let facts = g.res.facts();
    let mut palette: Vec<mod_api::BlockState> = Vec::new();
    // None for a state the game's API can't name: the click pass builds those cells.
    let mut index: HashMap<u32, Option<u32>> = HashMap::new();
    let mut columns: HashMap<(i32, i32), Vec<(i32, u32)>> = HashMap::new();
    for y in 0..schem.size[1] {
        for z in 0..schem.size[2] {
            for x in 0..schem.size[0] {
                let id = schem.at([x, y, z]);
                let state = horizon_world::registry::BlockStateId(id);
                if id == DONT_CARE || facts.is_air(state) {
                    continue;
                }
                let entry = *index.entry(id).or_insert_with(|| {
                    palette.push(super::api_values::TryIntoApi::try_into_api(&state).ok()?);
                    Some((palette.len() - 1) as u32)
                });
                if let Some(p) = entry {
                    columns.entry((origin[0] + x, origin[2] + z)).or_default().push((origin[1] + y, p));
                }
            }
        }
    }
    let mut runs = Vec::new();
    for ((x, z), mut cells) in columns {
        cells.sort_unstable();
        let mut i = 0;
        while i < cells.len() {
            let (y0, block) = cells[i];
            let mut end = y0 + 1;
            i += 1;
            while i < cells.len() && cells[i] == (end, block) {
                end += 1;
                i += 1;
            }
            runs.push(mod_api::BlockRun { x, z, y: y0, height: (end - y0) as u32, surface: None, block, only: None });
        }
    }
    mod_api::BlockEdit { palette, filters: Vec::new(), runs }
}

/// `#buildfast`: one bulk edit on the host, then the click pass for any gaps.
pub fn build_fast(g: &Game<'_>, s: &mut State, rt: &mut Rt, feet: P, word: &str, origin: P) {
    if !g.has_singleplayer_server() {
        s.say("#buildfast writes to your own world; on a server use #build");
        return;
    }
    let path = match find_schematic(word) {
        Ok(p) => p,
        Err(e) => { s.say(format!("Can't build it: {e}")); return; }
    };
    let schem = match read_schematic(g, &path).map(std::rc::Rc::new) {
        Ok(sc) => sc,
        Err(e) => { s.say(format!("Can't build it: {e}")); return; }
    };
    let edit = bulk_edit(g, &schem, origin);
    let expected = edit.runs.iter().map(|r| u64::from(r.height)).sum();
    let id = schem.name.clone();
    if let Ok(mut slot) = BULK_JOB.lock() {
        *slot = Some(BulkJob { name: id.clone(), dimension: g.dim.id().to_string(), edit, expected });
    }
    if let Ok(mut slot) = BULK_RESULT.lock() { *slot = None; }
    GUARD.with(|c| *c.borrow_mut() = Some((origin, schem.clone())));
    rt.build = Some(Build {
        schem,
        origin,
        layer: 0,
        todo: Vec::new(),
        scanned_at: rt.tick.saturating_sub(40),
        target: None,
        skip: HashMap::new(),
        tries: HashMap::new(),
        rounds: 0,
        missing: HashMap::new(),
                word: word.to_string(),
        placed: 0,
    });
    rt.process = Some(Proc::Build);
    rt.status = format!("bulk building {id}: {expected} blocks");
    s.say(format!("Building {id} ({expected} blocks) from {} {} {}", origin[0], origin[1], origin[2]));
    s.say("Bulk edit queued for the host; the normal builder will fill any gaps.");
    let _ = feet;
}
