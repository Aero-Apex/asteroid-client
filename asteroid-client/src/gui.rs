// Asteroid Client's ClickGUI: a panel with the categories and the general pages
// down the side, modules as rows with a switch, and each module's settings
// opening under its row. Drawn at a finer scale than the game's GUI, so far more
// fits; every control is laid out here and clicked through the list it leaves.
use super::Game;
use crate::game::asteroid_core::{self as core, CATS, Focus, State, Val};
use horizon_client::hud::HudBatch;
use std::cell::{Cell, RefCell};

const PAGE_CONFIGS: usize = CATS.len();
const PAGE_THEME: usize = CATS.len() + 1;
const PAGE_KEYS: usize = CATS.len() + 2;
const PAGE_FRIENDS: usize = CATS.len() + 3;
const PAGE_PRIVACY: usize = CATS.len() + 4;
const GENERAL: [&str; 5] = ["Configs", "Theme", "Keybinds", "Friends", "Privacy"];

#[derive(Clone, Debug)]
enum Hit {
    /// Fold/unfold the Corz-style sidebar.
    Collapse,
    Page(usize),
    Toggle(usize),
    Expand(usize),
    Bool(usize, usize),
    /// Module, setting, track x and width.
    Slider(usize, usize, f32, f32),
    Choice(usize, usize),
    Text(usize, usize),
    Bind(usize),
    Visible(usize),
    Focus(Focus),
    ConfigLoad(String),
    ConfigSave(String),
    ConfigDelete(String),
    ConfigNew,
    FriendRemove(String),
    FriendAdd,
    Move,
    Inside,
    /// Opens the block picker for a module's block list.
    Picker(usize, usize),
    /// A block in the picker: on or off the list.
    PickBlock(String),
    /// A picker button: "ores", "valuables", "clear" or "done".
    PickPreset(&'static str),
}

thread_local! {
    static HITS: RefCell<Vec<([f32; 4], Hit)>> = const { RefCell::new(Vec::new()) };
    /// The drawing scale of the last frame.
    static K: Cell<f32> = const { Cell::new(0.5) };
    /// Every block with an item, with the item its icon shows (built once).
    static BLOCKS: RefCell<Vec<(String, String)>> = const { RefCell::new(Vec::new()) };
}

/// Settings that hold a list of blocks: these get the block picker instead of a text box.
fn is_block_list(module: &str, setting: &str) -> bool {
    matches!((module, setting), ("Xray", "Ores") | ("BlockESP", "Blocks") | ("Baritone", "Throwaway") | ("StashFinder", "Blocks"))
}

fn all_blocks(g: &Game<'_>) -> Vec<(String, String)> {
    BLOCKS.with(|b| {
        let mut b = b.borrow_mut();
        if b.is_empty() {
            let registry = &g.pack.assets.registry;
            let facts = g.res.facts();
            let mut seen = std::collections::BTreeMap::new();
            for i in 0..registry.len() {
                let id = horizon_world::registry::BlockStateId(i as u32);
                let Some(st) = registry.state(id) else {
                    continue;
                };
                if seen.contains_key(st.name.as_str()) || facts.is_air(id) {
                    continue;
                }
                let item = facts.get(id).item.to_string();
                if item == "minecraft:air" {
                    continue;
                }
                seen.insert(st.name.to_string(), item);
            }
            *b = seen.into_iter().collect();
        }
        b.clone()
    })
}

fn list_of(s: &State, m: usize, j: usize) -> Vec<String> {
    match &s.modules[m].sets[j].val {
        Val::Text(t) => t.split(',').map(|x| x.trim().to_owned()).filter(|x| !x.is_empty()).collect(),
        _ => Vec::new(),
    }
}
fn set_list(s: &mut State, m: usize, j: usize, list: &[String]) {
    if let Some(Val::Text(t)) = s.modules.get_mut(m).and_then(|md| md.sets.get_mut(j)).map(|st| &mut st.val) {
        *t = list.join(",");
        s.dirty = true;
    }
}
fn is_ore(name: &str) -> bool {
    name.ends_with("_ore") || name == "minecraft:ancient_debris"
}

/// The block picker: a window over the panel with every block as a tile (its icon and
/// name), the chosen ones lit, a search box and quick choices.
#[allow(clippy::too_many_arguments)]
fn picker(ui: &mut Ui<'_, '_>, s: &mut State, px: f32, py: f32, pw: f32, ph: f32, m: usize, j: usize) {
    // Everything under the window is out of reach while it is open.
    ui.round(px, py, pw, ph, 8.0, 0xB0_000000);
    ui.hit(px, py, pw, ph, Hit::Inside);
    let (x, y, w, h) = (px + 18.0, py + 16.0, pw - 36.0, ph - 32.0);
    ui.round(x - 1.0, y - 1.0, w + 2.0, h + 2.0, 8.0, 0xFF_2A2830);
    ui.round(x, y, w, h, 7.0, 0xFF_17161B);
    ui.hit(x, y, w, h, Hit::Inside);
    let chosen = list_of(s, m, j);
    let module = s.modules[m].name;
    let what = if module == "Xray" { "ores" } else { "blocks" };
    ui.text(&format!("{module}: choose {what}"), x + 12.0, y + 10.0, 0xFF_F4F2F6, 1.25);
    ui.text(
        &format!("{} chosen. Click a block to add or remove it.", chosen.len()),
        x + 12.0,
        y + 24.0,
        0x9A_95A6,
        0.75,
    );
    let search = s.gui.picker_search.clone();
    ui.field(s, &search, "Search blocks", x + w - 170.0, y + 8.0, 158.0, 18.0, Focus::Picker);
    // Quick choices.
    let mut bx = x + 12.0;
    for (label, key, strong) in [("All ores", "ores", false), ("Valuables", "valuables", false), ("Clear", "clear", false), ("Done", "done", true)] {
        let bw = ui.width(label, 1.0) + 16.0;
        let at = if key == "done" { x + w - 12.0 - bw } else { bx };
        ui.button(label, at, y + 36.0, bw, 16.0, strong, Hit::PickPreset(key));
        bx += bw + 6.0;
    }
    // The tiles: chosen first, then ores, then the rest, filtered by the search.
    let want = s.gui.picker_search.to_lowercase();
    let mut blocks: Vec<(String, String)> = all_blocks(ui.g)
        .into_iter()
        .filter(|(name, _)| want.is_empty() || name.to_lowercase().contains(&want))
        .collect();
    blocks.sort_by_key(|(name, _)| (!chosen.contains(name), !is_ore(name), name.clone()));
    let (gx, gy, gw, gh) = (x + 12.0, y + 60.0, w - 24.0, h - 72.0);
    let (tw, th) = (118.0, 22.0);
    let cols = ((gw + 4.0) / (tw + 4.0)).floor().max(1.0) as usize;
    let rows = blocks.len().div_ceil(cols);
    let content = rows as f32 * (th + 4.0);
    s.gui.picker_scroll = s.gui.picker_scroll.clamp(0.0, (content - gh).max(0.0));
    let scroll = s.gui.picker_scroll;
    let tile_w = (gw - (cols - 1) as f32 * 4.0) / cols as f32;
    let recording = crate::game::asteroid_stream::recording();
    for (i, (name, item)) in blocks.iter().enumerate() {
        let (c, r) = (i % cols, i / cols);
        let tx = gx + c as f32 * (tile_w + 4.0);
        let ty = gy + r as f32 * (th + 4.0) - scroll;
        if ty < gy - 0.5 || ty + th > gy + gh + 0.5 {
            continue;
        }
        let on = chosen.contains(name);
        let hover = ui.over(tx, ty, tile_w, th);
        let bg = if on { 0xFF00_0000 | mix(0x24_2230, ui.accent, 0.45) } else if hover { 0xFF_24222B } else { 0xFF_1E1C24 };
        ui.round(tx, ty, tile_w, th, 4.0, bg);
        if on {
            ui.round(tx, ty + 4.0, 2.5, th - 8.0, 1.25, 0xFF00_0000 | ui.accent);
        }
        // The block's own icon, as in an inventory slot.
        let k = ui.k;
        if recording || !ui.g.native_item(ui.batch, item, [(tx + 4.0) * k, (ty + 3.0) * k], 16.0 * k) {
            ui.rect(tx + 4.0, ty + 3.0, 16.0, 16.0, 0xFF_3A3742);
        }
        let label = name.trim_start_matches("minecraft:").replace('_', " ");
        let label = ui.clip(&label, tile_w - 28.0, 0.75);
        ui.text(&label, tx + 24.0, ty + 8.0, if on { 0xFF_FFFF } else { 0xC9_C5D0 }, 0.75);
        ui.hit(tx, ty, tile_w, th, Hit::PickBlock(name.clone()));
    }
    if blocks.is_empty() {
        ui.text("No block matches the search", gx, gy + 4.0, 0x9A_95A6, 1.0);
    }
    if content > gh {
        let bar = (gh * gh / content).max(16.0);
        let at = gy + (gh - bar) * (scroll / (content - gh).max(1.0));
        ui.round(x + w - 6.0, at, 3.0, bar, 1.5, 0x40FF_FFFF);
    }
}

fn mix(a: u32, b: u32, t: f32) -> u32 {
    let c = |shift: u32| {
        let (x, y) = (((a >> shift) & 255) as f32, ((b >> shift) & 255) as f32);
        ((x + (y - x) * t) as u32) << shift
    };
    c(16) | c(8) | c(0)
}

/// Drawing in the panel's units.
struct Ui<'a, 'g> {
    g: &'a Game<'g>,
    batch: &'a mut HudBatch,
    k: f32,
    mouse: (f32, f32),
    accent: u32,
    alpha: u32,
    hits: Vec<([f32; 4], Hit)>,
}
impl Ui<'_, '_> {
    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, c: u32) {
        core::fill(self.g, self.batch, x * self.k, y * self.k, w * self.k, h * self.k, c);
    }
    fn round(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, c: u32) {
        let r = r.min(w / 2.0).min(h / 2.0);
        let rows = (r * self.k * self.batch.scale).ceil().clamp(1.0, 10.0) as i32;
        let step = r / rows as f32;
        for i in 0..rows {
            let dy = (i as f32 + 0.5) * step;
            let inset = r - (r * r - (r - dy) * (r - dy)).max(0.0).sqrt();
            self.rect(x + inset, y + i as f32 * step, w - inset * 2.0, step, c);
            self.rect(x + inset, y + h - (i + 1) as f32 * step, w - inset * 2.0, step, c);
        }
        self.rect(x, y + r, w, h - r * 2.0, c);
    }
    fn text(&mut self, s: &str, x: f32, y: f32, rgb: u32, size: f32) {
        core::text_k(self.g, self.batch, s, x * self.k, y * self.k, rgb, size * self.k);
    }
    fn width(&self, s: &str, size: f32) -> f32 {
        crate::game::asteroid_core::text_width(self.g, s) * size
    }
    fn clip(&self, s: &str, max: f32, size: f32) -> String {
        core::clip_text(self.g, s, max / size)
    }
    fn over(&self, x: f32, y: f32, w: f32, h: f32) -> bool {
        self.mouse.0 >= x && self.mouse.0 < x + w && self.mouse.1 >= y && self.mouse.1 < y + h
    }
    fn hit(&mut self, x: f32, y: f32, w: f32, h: f32, what: Hit) {
        self.hits.push(([x, y, w, h], what));
    }
    fn switch(&mut self, x: f32, y: f32, on: bool) {
        let (w, h) = (24.0, 12.0);
        let track = if on { 0xFF00_0000 | self.accent } else { 0xFF_3A3742 };
        self.round(x, y, w, h, 6.0, track);
        let knob = if on { x + w - 11.0 } else { x + 1.0 };
        self.round(knob, y + 1.0, 10.0, 10.0, 5.0, 0xFFF4_F2F6);
    }
    fn button(&mut self, label: &str, x: f32, y: f32, w: f32, h: f32, strong: bool, what: Hit) {
        let hover = self.over(x, y, w, h);
        let c = if strong { 0xFF00_0000 | self.accent } else { 0xFF_2A2830 };
        self.rect(x, y, w, h, c);
        // The hover is a 1 px outline, not a fade.
        if hover {
            let o = 0xFF_F4F2F6;
            self.rect(x, y, w, 1.0, o);
            self.rect(x, y + h - 1.0, w, 1.0, o);
            self.rect(x, y, 1.0, h, o);
            self.rect(x + w - 1.0, y, 1.0, h, o);
        }
        let tw = self.width(label, 1.0);
        self.text(label, x + (w - tw) / 2.0, y + (h - 8.0) / 2.0, 0xF4_F2F6, 1.0);
        self.hit(x, y, w, h, what);
    }
    /// A text box: `value`, or the buffer with a caret while it has the focus.
    fn field(&mut self, s: &State, value: &str, hint: &str, x: f32, y: f32, w: f32, h: f32, me: Focus) {
        let on = s.gui.focus == me;
        self.rect(x, y, w, h, if on { 0xFF_2E2B36 } else { 0xFF_1E1C24 });
        if on {
            self.rect(x, y + h - 1.0, w, 1.0, 0xFF00_0000 | self.accent);
        }
        let shown = if on {
            let caret = if s.ticks % 12 < 6 { "_" } else { " " };
            format!("{}{caret}", s.gui.buffer)
        } else {
            value.to_owned()
        };
        let empty = shown.trim().is_empty();
        let (t, c) = if empty && !on { (hint.to_owned(), 0x9A_95A6) } else { (shown, 0xF4_F2F6) };
        // The end of what is typed stays in view.
        let mut cut = t.as_str();
        while self.width(cut, 1.0) > w - 8.0 && !cut.is_empty() {
            let mut it = cut.chars();
            it.next();
            cut = it.as_str();
        }
        let cut = cut.to_owned();
        self.text(&cut, x + 4.0, y + (h - 8.0) / 2.0, c, 1.0);
        self.hit(x, y, w, h, Hit::Focus(me));
    }
}

fn scale_of(batch: &HudBatch) -> f32 {
    // Two screen pixels to a font pixel, where the GUI scale leaves room for that.
    (2.0 / batch.scale).min(1.0)
}

// ---------------------------------------------------------- Corz-style GUI
// A faithful layout of the CorzClient ClickGUI: a top bar, an icon sidebar, a
// two-column module grid with a key bind on every row, and a settings panel to
// the right. All of it is drawn by Asteroid with its own helpers; no Corz
// asset, font or code is used.

thread_local! {
    static CORZ_SET_SCROLL: Cell<f32> = const { Cell::new(0.0) };
}
const CORZ: u32 = 0xFF_FF5A24;

/// Draw the Asteroid Client logo from its packed ARGB pixels.
fn draw_logo(ui: &mut Ui<'_, '_>, x: f32, y: f32, s: f32) {
    use crate::game::asteroid_logo::{PIXELS, SIZE};
    for (i, c) in PIXELS.iter().enumerate() {
        if c >> 24 == 0 {
            continue;
        }
        let (cx, cy) = ((i % SIZE) as f32, (i / SIZE) as f32);
        ui.rect(x + cx * s, y + cy * s, s + 0.2, s + 0.2, *c);
    }
}

/// A small pixel-art player head for the GUI footer.
fn draw_head(ui: &mut Ui<'_, '_>, x: f32, y: f32, s: f32) {
    let skin = 0xFF_D9A278;
    let hair = 0xFF_4A2F25;
    let dark = 0xFF_241A16;
    ui.rect(x + 2.0 * s, y, 12.0 * s, 3.0 * s, hair);
    ui.rect(x, y + 3.0 * s, 16.0 * s, 10.0 * s, skin);
    ui.rect(x, y + 2.0 * s, 2.0 * s, 8.0 * s, hair);
    ui.rect(x + 14.0 * s, y + 2.0 * s, 2.0 * s, 8.0 * s, hair);
    ui.rect(x + 4.0 * s, y + 6.0 * s, 2.0 * s, 2.0 * s, dark);
    ui.rect(x + 10.0 * s, y + 6.0 * s, 2.0 * s, 2.0 * s, dark);
    ui.rect(x + 6.0 * s, y + 10.0 * s, 4.0 * s, 1.0 * s, 0xFF_9B6A52);
}

/// One module tile in the Corz grid. Returns its height.
fn corz_row(ui: &mut Ui<'_, '_>, s: &State, m: usize, x: f32, y: f32, w: f32) -> f32 {
    let md = &s.modules[m];
    let h = 62.0;
    let hover = ui.over(x, y, w, h);
    let bg = if md.on { 0xFF_261B17 } else if hover { 0xFF_1E1B22 } else { 0xFF_17151B };
    ui.round(x, y, w, h, 6.0, bg);
    if md.on {
        ui.rect(x, y + 8.0, 2.5, h - 16.0, CORZ);
    }
    ui.text(md.name, x + 12.0, y + 9.0, if md.on { 0xFF_FFFF } else { 0xEAE6EE }, 1.1);
    let mut ax = x + 12.0 + ui.width(md.name, 1.1) + 6.0;
    // The circled "i" info marker.
    ui.round(ax, y + 11.0, 9.0, 9.0, 4.5, 0xFF_3A3540);
    ui.text("i", ax + 2.7, y + 12.0, 0xD8_D4DE, 0.75);
    ax += 13.0;
    // A red diamond marks the risky modules, like the original.
    if matches!(md.name, "KillAura" | "Criticals" | "AutoTrap" | "Reach" | "CrystalAura"
        | "AutoTotem" | "AutoClicker" | "AutoCart" | "WindChargeDeflect" | "Hitboxes") {
        ui.text("◆", ax, y + 10.0, 0xFF_FF3B30, 0.9);
    }
    // A little keyboard glyph before the bind.
    ui.round(x + 12.0, y + 37.0, 12.0, 9.0, 2.0, 0xFF_34303A);
    ui.rect(x + 15.0, y + 40.0, 6.0, 1.0, 0x80_D8D4DE);
    let bind = if md.bind.is_empty() { "None".to_owned() } else { core::key_label(&md.bind) };
    ui.text(&format!("KeyBind: {bind}"), x + 29.0, y + 35.0, 0x9A_95A6, 0.8);
    ui.switch(x + w - 46.0, y + 24.0, md.on);
    ui.hit(x + w - 52.0, y, 52.0, h, Hit::Toggle(m));
    ui.hit(x, y, w - 52.0, h, Hit::Expand(m));
    h
}

/// The right-hand settings panel for the expanded module.
fn corz_settings(ui: &mut Ui<'_, '_>, s: &mut State, m: usize, x: f32, y: f32, w: f32, h: f32) {
    let md = &s.modules[m];
    ui.round(x, y, w, h, 6.0, 0xFF_141218);
    ui.rect(x, y, w, 1.0, CORZ);
    ui.text(md.name, x + 10.0, y + 9.0, 0xFF_F5F2F7, 1.15);
    let desc = ui.clip(md.desc, w - 20.0, 0.75);
    ui.text(&desc, x + 10.0, y + 24.0, 0x9A_95A6, 0.75);
    let (top, bottom) = (y + 40.0, y + h - 6.0);
    let mut ry = top - CORZ_SET_SCROLL.get();
    for (j, st) in md.sets.iter().enumerate() {
        let sh = 26.0;
        if ry + sh < top || ry > bottom {
            ry += sh;
            continue;
        }
        ui.text(st.name, x + 10.0, ry + 7.0, 0xD8_D4DE, 0.9);
        let (vx, vw) = (x + w * 0.46, w * 0.5);
        match &st.val {
            Val::Bool(b) => {
                ui.switch(x + w - 36.0, ry + 6.0, *b);
                ui.hit(x + 10.0, ry, w - 20.0, sh, Hit::Bool(m, j));
            }
            Val::Num(v, min, max, _) => {
                let t = ((*v - *min) / (*max - *min).max(1e-9)).clamp(0.0, 1.0) as f32;
                ui.round(vx, ry + 10.0, vw - 36.0, 4.0, 2.0, 0xFF_34303A);
                ui.round(vx, ry + 10.0, ((vw - 36.0) * t).max(4.0), 4.0, 2.0, CORZ);
                let shown = st.val.show();
                ui.text(&shown, vx + vw - 30.0, ry + 6.0, 0xF0_EEF4, 0.85);
                ui.hit(vx - 4.0, ry, vw, sh, Hit::Slider(m, j, vx, vw - 36.0));
            }
            Val::Choice(..) => {
                let label = format!("‹ {} ›", st.val.show());
                ui.button(&label, vx, ry + 3.0, vw, 18.0, false, Hit::Choice(m, j));
            }
            Val::Text(t) if is_block_list(md.name, st.name) => {
                ui.button("Choose blocks", vx, ry + 3.0, vw, 18.0, false, Hit::Picker(m, j));
            }
            Val::Text(t) => {
                let value = t.clone();
                ui.field(s, &value, "", vx, ry + 3.0, vw, 18.0, Focus::Set(m, j));
            }
        }
        ry += sh;
    }
    let content = ry + CORZ_SET_SCROLL.get() - top;
    let room = bottom - top;
    CORZ_SET_SCROLL.set(CORZ_SET_SCROLL.get().clamp(0.0, (content - room).max(0.0)));
}

fn draw_corz(g: &Game<'_>, s: &mut State, batch: &mut HudBatch, k: f32) {
    let mouse = (g.cursor.pixel().0 / k, g.cursor.pixel().1 / k);
    let opacity = (s.n("Theme", "Opacity").clamp(40.0, 100.0) * 2.55) as u32;
    let alpha = opacity << 24;
    let (vw, vh) = (batch.width / k, batch.height / k);
    let mut ui = Ui { g, batch, k, mouse, accent: CORZ, alpha, hits: Vec::new() };
    let (pw, ph) = ((vw - 16.0).min(1240.0), (vh - 16.0).min(740.0));
    let px = ((vw - pw) / 2.0 + s.gui.offset.0).clamp(0.0, vw - pw);
    let py = ((vh - ph) / 2.0 + s.gui.offset.1).clamp(0.0, vh - ph);
    ui.round(px - 2.0, py - 2.0, pw + 4.0, ph + 4.0, 12.0, 0xFF_241E18);
    ui.round(px, py, pw, ph, 10.0, alpha | 0xFF_0B0A0E);
    ui.hit(px, py, pw, ph, Hit::Inside);
    // Top bar.
    ui.rect(px, py, pw, 48.0, alpha | 0xFF_100E13);
    ui.rect(px, py + 47.0, pw, 2.0, CORZ);
    draw_logo(&mut ui, px + 12.0, py + 10.0, 1.4);
    ui.text("Asteroid Client", px + 50.0, py + 14.0, 0xF5_F2F7, 1.2);
    ui.text("v2.3.0", px + 50.0, py + 30.0, 0x9A_95A6, 0.75);
    ui.text("Hello, You", px + 220.0, py + 18.0, 0xF5_F2F7, 1.0);
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let mins = (secs / 60) % 1440;
    ui.text(&format!("{:02}:{:02}", mins / 60, mins % 60), px + pw * 0.5 - 8.0, py + 18.0, CORZ, 1.0);
    let sx = px + pw - 290.0;
    ui.round(sx, py + 10.0, 280.0, 28.0, 14.0, 0xFF_1B1820);
    ui.rect(sx, py + 10.0, 280.0, 1.0, CORZ);
    ui.text("⌕", sx + 10.0, py + 17.0, 0xF5_F2F7, 1.0);
    let search = s.gui.search.clone();
    ui.field(s, &search, "Search modules...", sx + 28.0, py + 14.0, 214.0, 20.0, Focus::Search);
    ui.text("⌘K", sx + 246.0, py + 18.0, 0x9A_95A6, 0.75);
    ui.hit(px, py, pw, 48.0, Hit::Move);
    // Sidebar: a dark rail with a warm glow at the bottom, like the original.
    let (side, sy) = (250.0, py + 48.0);
    ui.rect(px, sy, side, ph - 48.0, alpha | 0xFF_0C0A0F);
    ui.rect(px, sy + (ph - 48.0) - 210.0, side, 210.0, 0x14_361412);
    ui.rect(px, sy + (ph - 48.0) - 140.0, side, 140.0, 0x18_4A1E0E);
    ui.rect(px, sy + (ph - 48.0) - 70.0, side, 70.0, 0x20_63220E);
    ui.rect(px + side - 2.0, sy, 2.0, ph - 48.0, CORZ);
    ui.text("MODULES", px + 16.0, sy + 14.0, 0x9A_95A6, 0.8);
    // Display names match the reference; they map to Asteroid's categories.
    let labels = ["Combat", "Movement", "DonutSMP", "Visuals", "Misc", "Network", "Bots"];
    let glyphs = ["✕", "➤", "◉", "◉", "⚙", "▥", "▣"];
    for i in 0..CATS.len() {
        let y = sy + 38.0 + i as f32 * 34.0;
        let sel = s.gui.page == i && s.gui.search.is_empty();
        if sel {
            ui.round(px + 8.0, y - 3.0, side - 16.0, 30.0, 5.0, 0xFF_2A201A);
            ui.rect(px + 8.0, y - 3.0, 3.0, 30.0, CORZ);
        } else if ui.over(px + 8.0, y - 3.0, side - 16.0, 30.0) {
            ui.round(px + 8.0, y - 3.0, side - 16.0, 30.0, 5.0, 0xFF_1B1820);
        }
        ui.text(glyphs[i], px + 16.0, y + 5.0, if sel { CORZ } else { 0xA8A3B2 }, 1.0);
        ui.text(labels[i], px + 44.0, y + 5.0, if sel { CORZ } else { 0xD8_D4DE }, 1.0);
        let list = s.in_cat(CATS[i]);
        let on = list.iter().filter(|m| s.modules[**m].on).count();
        if on > 0 {
            ui.round(px + side - 42.0, y + 5.0, 26.0, 16.0, 8.0, 0xFF_2C2730);
            ui.text(&on.to_string(), px + side - 32.0, y + 7.0, 0xD8_D4DE, 0.8);
        }
        ui.hit(px + 8.0, y - 3.0, side - 16.0, 30.0, Hit::Page(i));
    }
    let gy = sy + 38.0 + CATS.len() as f32 * 34.0 + 12.0;
    ui.text("GENERAL", px + 16.0, gy, 0x9A_95A6, 0.8);
    let gen_labels = ["Settings", "Configs", "Theme", "Socials"];
    let gen_pages = [PAGE_CONFIGS, PAGE_CONFIGS, PAGE_THEME, PAGE_FRIENDS];
    let gen_glyphs = ["⚙", "▤", "◑", "♟"];
    for j in 0..4 {
        let y = gy + 24.0 + j as f32 * 34.0;
        let sel = s.gui.page == gen_pages[j] && s.gui.search.is_empty();
        if sel {
            ui.round(px + 8.0, y - 3.0, side - 16.0, 30.0, 5.0, 0xFF_2A201A);
            ui.rect(px + 8.0, y - 3.0, 3.0, 30.0, CORZ);
        }
        ui.text(gen_glyphs[j], px + 16.0, y + 5.0, if sel { CORZ } else { 0xA8A3B2 }, 1.0);
        ui.text(gen_labels[j], px + 44.0, y + 5.0, if sel { CORZ } else { 0xD8_D4DE }, 1.0);
        ui.hit(px + 8.0, y - 3.0, side - 16.0, 30.0, Hit::Page(gen_pages[j]));
    }
    // Player footer card.
    let fy = py + ph - 56.0;
    ui.round(px + 10.0, fy, side - 20.0, 46.0, 7.0, alpha | 0xFF_151219);
    draw_head(&mut ui, px + 16.0, fy + 7.0, 1.9);
    ui.round(px + 49.0, fy + 31.0, 8.0, 8.0, 4.0, 0xFF_31C46B);
    ui.text("You", px + 48.0, fy + 8.0, 0xF5_F2F7, 1.0);
    ui.text("Asteroid Client", px + 48.0, fy + 25.0, 0x9A_95A6, 0.8);
    // Main columns.
    let (mx, my, mw, mh) = (px + side + 12.0, sy + 12.0, pw - side - 24.0, ph - 70.0);
    let expanded = s.gui.expanded;
    let (gw, sw) = if expanded.is_some() { (mw - 350.0, 340.0) } else { (mw, 0.0) };
    let searching = !s.gui.search.is_empty();
    let list: Vec<usize> = if searching {
        let want = s.gui.search.to_lowercase();
        (0..s.modules.len()).filter(|i| s.modules[*i].name.to_lowercase().contains(&want)).collect()
    } else {
        s.in_cat(CATS[s.gui.page.min(CATS.len() - 1)])
    };
    let colw = (gw - 10.0) / 2.0;
    let (top, bottom) = (my, my + mh);
    let mut ys = [top - s.gui.scroll, top - s.gui.scroll];
    for (i, m) in list.iter().enumerate() {
        let col = i % 2;
        let y = ys[col];
        let rx = mx + col as f32 * (colw + 10.0);
        if y + 62.0 >= top && y <= bottom {
            corz_row(&mut ui, s, *m, rx, y, colw);
            ui.rect(rx, y + 64.0, colw, 2.0, 0x40_5A2410);
        }
        ys[col] += 70.0;
    }
    let content = ys[0].max(ys[1]) - top + s.gui.scroll;
    s.gui.scroll = s.gui.scroll.clamp(0.0, (content - mh).max(0.0));
    if expanded.is_some() {
        if content > mh {
            let bar = (mh * mh / content).max(16.0);
            let at = top + (mh - bar) * (s.gui.scroll / (content - mh).max(1.0));
            ui.round(mx + gw + 2.0, at, 3.0, bar, 1.5, CORZ);
        }
        corz_settings(&mut ui, s, expanded.unwrap(), mx + gw + 8.0, my, sw, mh);
    }
    // Keep the grid inside the panel: rows beyond the bottom are clipped by
    // the click list only if they were drawn, so skip those explicitly.
    let hits = std::mem::take(&mut ui.hits);
    HITS.with(|h| *h.borrow_mut() = hits);
}

pub fn draw(g: &Game<'_>, s: &mut State, batch: &mut HudBatch) {
    let k = scale_of(batch);
    K.with(|c| c.set(k));
    let style = s.c("Theme", "Gui Style");
    if style.eq_ignore_ascii_case("Corz") || style.eq_ignore_ascii_case("Asteroid") {
        draw_corz(g, s, batch, k);
        return;
    }
    if s.gui.page == PAGE_CONFIGS && s.gui.configs_at != s.gui.page + 1 {
        s.gui.configs_at = s.gui.page + 1;
        s.gui.configs = core::profiles(g);
    }
    if s.gui.page != PAGE_CONFIGS {
        s.gui.configs_at = 0;
    }
    let (vw, vh) = (batch.width / k, batch.height / k);
    let mouse = (g.cursor.pixel().0 / k, g.cursor.pixel().1 / k);
    let accent = core::accent(s);
    let opacity = (s.n("Theme", "Opacity").clamp(40.0, 100.0) * 2.55) as u32;
    let alpha = opacity << 24;
    let mut ui = Ui { g, batch, k, mouse, accent, alpha, hits: Vec::new() };
    // The Corz style uses the narrow 344 px panel, a 2 px accent edge and a
    // sidebar that folds into a short icon rail, like CorzClient's ClickGUI.
    let corz = s.c("Theme", "Gui Style").eq_ignore_ascii_case("Corz");
    let folded = corz && s.gui.sidebar_collapsed;
    let (pw, ph) = (
        (vw - 16.0).min(if corz { 344.0 } else { 660.0 }),
        (vh - 16.0).min(if corz { 480.0 } else { 420.0 }),
    );
    let px = ((vw - pw) / 2.0 + s.gui.offset.0).clamp(0.0, vw - pw);
    let py = ((vh - ph) / 2.0 + s.gui.offset.1).clamp(0.0, vh - ph);
    let side = if folded { 38.0 } else if corz { 102.0 } else { 134.0 };
    let bg = if corz { 0xFF_101016 } else { 0xFF_141217 };
    let bar = if corz { 0xFF_0B0A0F } else { 0xFF_0F0E13 };
    let edge = if corz { 0xFF00_0000 | accent } else { 0xFF_2A2830 };
    let stroke = if corz { 2.0 } else { 1.0 };
    ui.round(px - stroke, py - stroke, pw + stroke * 2.0, ph + stroke * 2.0, 9.0, edge);
    ui.round(px, py, pw, ph, 8.0, alpha | bg);
    ui.hit(px, py, pw, ph, Hit::Inside);
    ui.round(px, py, side, ph, 8.0, alpha | bar);
    ui.rect(px + side - 8.0, py, 8.0, ph, alpha | bar);
    ui.rect(px + side, py, stroke, ph, edge);
    // The title moves the panel.
    if folded {
        ui.text("A", px + 12.0, py + 11.0, 0xFF_F4F2F6, 1.25);
    } else {
        ui.text("Asteroid", px + 12.0, py + 11.0, 0xFF_F4F2F6, 1.25);
        ui.text(&format!("Client {}", core::VERSION), px + 12.0, py + 25.0, 0x9A_95A6, 0.75);
    }
    ui.hit(px, py, side, 36.0, Hit::Move);
    let mut y = py + 46.0;
    if corz {
        let label = if folded { "»" } else { "«" };
        ui.button(label, px + 6.0, y, side - 12.0, 16.0, false, Hit::Collapse);
        y += 22.0;
    }
    if !folded {
        ui.text("MODULES", px + 12.0, y, 0x9A_95A6, 0.75);
        y += 14.0;
    }
    for (i, cat) in CATS.iter().enumerate() {
        let list = s.in_cat(*cat);
        let on = list.iter().filter(|m| s.modules[**m].on).count();
        let label = if folded { &cat.name()[..1] } else { cat.name() };
        let count = on.to_string();
        side_row(&mut ui, s, px, y, side, i, label, if folded { "" } else { &count });
        y += 22.0;
    }
    y += 8.0;
    if !folded {
        ui.text("GENERAL", px + 12.0, y, 0x9A_95A6, 0.75);
        y += 14.0;
    }
    for (j, name) in GENERAL.iter().enumerate() {
        let i = PAGE_CONFIGS + j;
        let extra = if i == PAGE_PRIVACY && s.on("StreamProof") { "ON".to_owned() } else { String::new() };
        let label = if folded { &name[..1] } else { name };
        side_row(&mut ui, s, px, y, side, i, label, if folded { "" } else { &extra });
        y += 22.0;
    }
    let (cx, cy, cw, ch) = (px + side + 12.0, py + 12.0, pw - side - 24.0, ph - 24.0);
    match s.gui.page {
        PAGE_CONFIGS => configs(&mut ui, s, cx, cy, cw, ch),
        PAGE_THEME => theme(&mut ui, s, cx, cy, cw, ch),
        PAGE_KEYS => keybinds(&mut ui, s, cx, cy, cw, ch),
        PAGE_FRIENDS => friends(&mut ui, s, cx, cy, cw, ch),
        PAGE_PRIVACY => privacy(&mut ui, s, cx, cy, cw, ch),
        _ => modules(&mut ui, s, cx, cy, cw, ch),
    }
    if let Some((m, j)) = s.gui.picker {
        picker(&mut ui, s, px, py, pw, ph, m, j);
    }
    let hits = std::mem::take(&mut ui.hits);
    HITS.with(|h| *h.borrow_mut() = hits);
    // A slider being dragged follows the pointer.
    if let Some((m, set, x, w)) = s.gui.drag {
        set_slider(s, m, set, x, w, mouse.0);
    }
    if let Some((fx, fy)) = s.gui.moving {
        s.gui.offset = (mouse.0 - fx, mouse.1 - fy);
    }
}

#[allow(clippy::too_many_arguments)]
fn side_row(ui: &mut Ui<'_, '_>, s: &State, px: f32, y: f32, side: f32, page: usize, name: &str, count: &str) {
    let (x, w) = (px + 6.0, side - 12.0);
    let selected = s.gui.page == page && s.gui.search.is_empty();
    if selected {
        ui.rect(x, y - 1.0, w, 18.0, 0xFF_2A2830);
        ui.rect(x, y + 2.0, 2.0, 12.0, 0xFF00_0000 | ui.accent);
    } else if ui.over(x, y - 1.0, w, 18.0) {
        ui.rect(x, y - 1.0, w, 18.0, 0xFF_1E1C24);
    }
    let c = if selected { 0xFF_F4F2F6 } else { 0xC9_C5D0 };
    ui.text(name, x + 10.0, y + 4.0, c, 1.0);
    let cw = ui.width(count, 0.75);
    ui.text(count, x + w - cw - 6.0, y + 5.0, 0x9A_95A6, 0.75);
    ui.hit(x, y - 1.0, w, 18.0, Hit::Page(page));
}

/// A heading in one colour, with a plain line under it.
fn heading(ui: &mut Ui<'_, '_>, x: f32, y: f32, first: &str, second: &str, sub: &str) {
    ui.text(&format!("{first} {second}"), x, y, 0xFF_F4F2F6, 1.5);
    ui.text(sub, x, y + 15.0, 0x9A_95A6, 0.75);
}

fn modules(ui: &mut Ui<'_, '_>, s: &mut State, x: f32, y: f32, w: f32, h: f32) {
    let searching = !s.gui.search.is_empty();
    let list: Vec<usize> = if searching {
        let want = s.gui.search.to_lowercase();
        (0..s.modules.len()).filter(|&i| s.modules[i].name.to_lowercase().contains(&want)).collect()
    } else {
        s.in_cat(CATS[s.gui.page.min(CATS.len() - 1)])
    };
    let on = list.iter().filter(|m| s.modules[**m].on).count();
    let title = if searching { "Search" } else { CATS[s.gui.page.min(CATS.len() - 1)].name() };
    heading(ui, x, y, title, "modules", &format!("{} shown, {on} enabled", list.len()));
    let search = s.gui.search.clone();
    // Below the heading: in the narrow Corz panel a search box on the same row
    // would sit on top of the title.
    ui.field(s, &search, "Search modules", x, y + 24.0, w.min(150.0), 16.0, Focus::Search);
    if s.on("StreamProof") && !crate::game::asteroid_stream::hidden_ok() {
        ui.text("Warning: Stream Proof is not hiding yet", x + w - 150.0, y + 20.0, 0xFF_C040, 0.75);
    }
    let (top, bottom) = (y + 46.0, y + h);
    let mut ry = top - s.gui.scroll;
    for m in list {
        ry += module_row(ui, s, m, x, ry, w, top, bottom);
        ry += 4.0;
    }
    let content = ry + s.gui.scroll - top;
    let room = bottom - top;
    s.gui.scroll = s.gui.scroll.clamp(0.0, (content - room).max(0.0));
    if content > room {
        // Where the list is.
        let bar = (room * room / content).max(16.0);
        let at = top + (room - bar) * (s.gui.scroll / (content - room).max(1.0));
        ui.round(x + w + 4.0, at, 3.0, bar, 1.5, 0x40FF_FFFF);
    }
}

/// Draws a module and, if open, its settings; returns the height used.
#[allow(clippy::too_many_arguments)]
fn module_row(ui: &mut Ui<'_, '_>, s: &State, m: usize, x: f32, y: f32, w: f32, top: f32, bottom: f32) -> f32 {
    let md = &s.modules[m];
    let open = s.gui.expanded == Some(m);
    let row_h = 30.0;
    let set_h = 20.0;
    let total = row_h + if open { (md.sets.len() + 2) as f32 * set_h + 6.0 } else { 0.0 };
    if y + total < top || y > bottom {
        return total;
    }
    let shown = |yy: f32, hh: f32| yy >= top - 0.5 && yy + hh <= bottom + 0.5;
    // Rows that don't fit whole are skipped, as the panel can't cut a row in half.
    if shown(y, row_h) {
        let hover = ui.over(x, y, w, row_h);
        let bg = if open { 0xFF_221F28 } else if hover { 0xFF_1C1A21 } else { 0xFF_17161B };
        ui.round(x, y, w, total.min(bottom - y), 5.0, bg);
        if md.on {
            ui.round(x, y + 6.0, 2.5, row_h - 12.0, 1.25, 0xFF00_0000 | ui.accent);
        }
        ui.text(md.name, x + 9.0, y + 5.0, if md.on { 0xFF_FFFF } else { 0xD8_D4DE }, 1.0);
        let mut after = x + 9.0 + ui.width(md.name, 1.0) + 5.0;
        if s.on("StreamProof") && core::stream_leak(md.name) {
            ui.text("!", after, y + 5.0, 0xFF_C040, 1.0);
            after += 8.0;
        }
        if !md.bind.is_empty() {
            let label = format!("[{}]", core::key_label(&md.bind));
            ui.text(&label, after, y + 6.0, 0x9A_95A6, 0.75);
        }
        let desc = ui.clip(md.desc, w - 52.0, 0.75);
        ui.text(&desc, x + 9.0, y + 17.0, 0x9A_95A6, 0.75);
        ui.hit(x, y, w - 38.0, row_h, Hit::Expand(m));
        ui.switch(x + w - 32.0, y + 9.0, md.on);
        ui.hit(x + w - 38.0, y, 38.0, row_h, Hit::Toggle(m));
    }
    if !open {
        return total;
    }
    let mut ry = y + row_h;
    let (lx, vx) = (x + 12.0, x + w * 0.45);
    let vw = x + w - 10.0 - vx;
    for (j, st) in md.sets.iter().enumerate() {
        if shown(ry, set_h) {
            ui.text(st.name, lx, ry + 6.0, 0xD8_D4DE, 1.0);
            match &st.val {
                Val::Bool(b) => {
                    ui.switch(x + w - 34.0, ry + 4.0, *b);
                    ui.hit(lx, ry, w - 22.0, set_h, Hit::Bool(m, j));
                }
                Val::Num(v, min, max, _) => {
                    let (tx, tw) = (vx, vw - 38.0);
                    let t = ((*v - *min) / (*max - *min).max(1e-9)).clamp(0.0, 1.0) as f32;
                    ui.round(tx, ry + 8.0, tw, 4.0, 2.0, 0xFF_3A3742);
                    ui.round(tx, ry + 8.0, (tw * t).max(4.0), 4.0, 2.0, 0xFF00_0000 | ui.accent);
                    ui.round(tx + tw * t - 4.0, ry + 6.0, 8.0, 8.0, 4.0, 0xFFF4_F2F6);
                    ui.hit(tx - 4.0, ry, tw + 8.0, set_h, Hit::Slider(m, j, tx, tw));
                    let shown = st.val.show();
                    let vwid = ui.width(&shown, 1.0);
                    ui.round(tx + tw + 6.0, ry + 3.0, 32.0, 14.0, 3.0, 0xFF_1E1C24);
                    ui.text(&shown, tx + tw + 22.0 - vwid / 2.0, ry + 6.0, 0xF0_EEF4, 1.0);
                }
                Val::Choice(..) => {
                    let label = format!("‹ {} ›", st.val.show());
                    ui.button(&label, vx, ry + 2.0, vw, 16.0, false, Hit::Choice(m, j));
                }
                Val::Text(t) if is_block_list(md.name, st.name) => {
                    let n = t.split(',').filter(|x| !x.trim().is_empty()).count();
                    let label = format!("Choose blocks ({n})");
                    ui.button(&label, vx, ry + 2.0, vw, 16.0, false, Hit::Picker(m, j));
                }
                Val::Text(t) => {
                    let value = t.clone();
                    ui.field(s, &value, "", vx, ry + 2.0, vw, 16.0, Focus::Set(m, j));
                }
            }
        }
        ry += set_h;
    }
    if shown(ry, set_h) {
        ui.text("Bind", lx, ry + 6.0, 0xD8_D4DE, 1.0);
        let label = if s.gui.binding == Some(m) {
            "Press a key...".to_owned()
        } else if md.bind.is_empty() {
            "None".to_owned()
        } else {
            core::key_label(&md.bind)
        };
        ui.button(&label, vx, ry + 2.0, vw, 16.0, s.gui.binding == Some(m), Hit::Bind(m));
    }
    ry += set_h;
    if shown(ry, set_h) {
        ui.text("Show in the module list", lx, ry + 6.0, 0xD8_D4DE, 1.0);
        ui.switch(x + w - 34.0, ry + 4.0, md.visible);
        ui.hit(lx, ry, w - 22.0, set_h, Hit::Visible(m));
    }
    total
}

fn configs(ui: &mut Ui<'_, '_>, s: &mut State, x: f32, y: f32, w: f32, h: f32) {
    heading(ui, x, y, "Saved", "Configs", "A config keeps every module, setting and key bind. Name one after a server's address and it loads when you join.");
    let mut ry = y + 34.0;
    let name = s.gui.config_name.clone();
    ui.field(s, &name, "New config name", x, ry, w - 84.0, 20.0, Focus::Config);
    ui.button("Save new", x + w - 78.0, ry, 78.0, 20.0, true, Hit::ConfigNew);
    ry += 28.0;
    let names = s.gui.configs.clone();
    if names.is_empty() {
        ui.text("No saved configs yet", x + 2.0, ry + 4.0, 0x9A_95A6, 1.0);
    }
    for c in names {
        if ry + 24.0 > y + h {
            break;
        }
        ui.round(x, ry, w, 24.0, 5.0, 0x0DFF_FFFF);
        let label = ui.clip(&c, w - 170.0, 1.0);
        ui.text(&label, x + 8.0, ry + 8.0, 0xE8_E4EE, 1.0);
        ui.button("Load", x + w - 160.0, ry + 3.0, 50.0, 18.0, true, Hit::ConfigLoad(c.clone()));
        ui.button("Save", x + w - 106.0, ry + 3.0, 50.0, 18.0, false, Hit::ConfigSave(c.clone()));
        ui.button("Delete", x + w - 52.0, ry + 3.0, 50.0, 18.0, false, Hit::ConfigDelete(c.clone()));
        ry += 27.0;
    }
}

fn theme(ui: &mut Ui<'_, '_>, s: &mut State, x: f32, y: f32, w: f32, h: f32) {
    heading(ui, x, y, "Client", "Theme", "How the panel and the HUD look.");
    let Some(m) = s.index("Theme") else {
        return;
    };
    let mut ry = y + 34.0;
    // The accent as swatches.
    let names = core::ACCENTS;
    ui.text("Accent", x + 2.0, ry + 5.0, 0xD8_D4DE, 1.0);
    let current = s.c("Theme", "Accent");
    let set = s.modules[m].sets.iter().position(|st| st.name == "Accent").unwrap_or(0);
    for (i, (name, rgb)) in names.iter().enumerate() {
        let sx = x + 70.0 + i as f32 * 24.0;
        if *name == current {
            ui.round(sx - 2.0, ry - 2.0, 22.0, 22.0, 6.0, 0xFFF4_F2F6);
        }
        ui.round(sx, ry, 18.0, 18.0, 5.0, 0xFF00_0000 | rgb);
        ui.hit(sx, ry, 18.0, 18.0, Hit::Choice(m + 100_000 * (i + 1), set));
    }
    ry += 30.0;
    let _ = h;
    let hud = s.index("HUD");
    for (label, module, setting) in [
        ("Panel opacity", "Theme", "Opacity"),
        ("HUD style", "Theme", "HudStyle"),
        ("HUD: stat pills", "HUD", "Pills"),
        ("HUD: resources", "HUD", "Resources"),
        ("HUD: key binds", "HUD", "Keybinds"),
        ("HUD: potions", "HUD", "Potions"),
        ("HUD: module list", "HUD", "ArrayList"),
        ("HUD: rainbow", "HUD", "Rainbow"),
    ] {
        let Some(mi) = s.index(module) else {
            continue;
        };
        let Some(j) = s.modules[mi].sets.iter().position(|st| st.name == setting) else {
            continue;
        };
        ui.round(x, ry, w, 22.0, 5.0, 0x0DFF_FFFF);
        ui.text(label, x + 8.0, ry + 7.0, 0xD8_D4DE, 1.0);
        match &s.modules[mi].sets[j].val {
            Val::Bool(b) => {
                ui.switch(x + w - 32.0, ry + 5.0, *b);
                ui.hit(x, ry, w, 22.0, Hit::Bool(mi, j));
            }
            Val::Num(v, min, max, _) => {
                let (tx, tw) = (x + w * 0.45, w * 0.55 - 44.0);
                let t = ((*v - *min) / (*max - *min).max(1e-9)).clamp(0.0, 1.0) as f32;
                ui.round(tx, ry + 9.0, tw, 4.0, 2.0, 0x30FF_FFFF);
                ui.round(tx, ry + 9.0, (tw * t).max(4.0), 4.0, 2.0, 0xFF00_0000 | ui.accent);
                ui.round(tx + tw * t - 4.0, ry + 7.0, 8.0, 8.0, 4.0, 0xFFF4_F2F6);
                ui.hit(tx - 4.0, ry, tw + 8.0, 22.0, Hit::Slider(mi, j, tx, tw));
                let v = s.modules[mi].sets[j].val.show();
                ui.text(&v, tx + tw + 10.0, ry + 7.0, 0xF0_EEF4, 1.0);
            }
            Val::Choice(..) => {
                let label = format!("‹ {} ›", s.modules[mi].sets[j].val.show());
                ui.button(&label, x + w - 110.0, ry + 3.0, 104.0, 16.0, false, Hit::Choice(mi, j));
            }
            Val::Text(_) => {}
        }
        ry += 25.0;
    }
    let _ = hud;
}

fn keybinds(ui: &mut Ui<'_, '_>, s: &mut State, x: f32, y: f32, w: f32, h: f32) {
    heading(ui, x, y, "Module", "Keybinds", "Click a key to change it, then press the new one (Backspace clears it). Open a module to bind one that has none.");
    let mut ry = y + 34.0 - s.gui.scroll;
    let (top, bottom) = (y + 34.0, y + h);
    let bound: Vec<usize> = (0..s.modules.len()).filter(|&i| !s.modules[i].bind.is_empty()).collect();
    if bound.is_empty() {
        ui.text("Nothing is bound yet", x + 2.0, ry + 4.0, 0x9A_95A6, 1.0);
    }
    for m in &bound {
        if ry >= top - 0.5 && ry + 22.0 <= bottom {
            ui.round(x, ry, w, 22.0, 5.0, 0x0DFF_FFFF);
            ui.text(s.modules[*m].name, x + 8.0, ry + 7.0, 0xD8_D4DE, 1.0);
            let label = if s.gui.binding == Some(*m) { "Press a key...".to_owned() } else { core::key_label(&s.modules[*m].bind) };
            ui.button(&label, x + w - 110.0, ry + 3.0, 104.0, 16.0, s.gui.binding == Some(*m), Hit::Bind(*m));
        }
        ry += 25.0;
    }
    let content = bound.len() as f32 * 25.0;
    s.gui.scroll = s.gui.scroll.clamp(0.0, (content - (bottom - top)).max(0.0));
}

fn friends(ui: &mut Ui<'_, '_>, s: &mut State, x: f32, y: f32, w: f32, h: f32) {
    heading(ui, x, y, "Your", "Friends", "Combat modules and the player pause leave friends alone.");
    let mut ry = y + 34.0;
    let name = s.gui.friend_name.clone();
    ui.field(s, &name, "Player name", x, ry, w - 84.0, 20.0, Focus::Friend);
    ui.button("Add", x + w - 78.0, ry, 78.0, 20.0, true, Hit::FriendAdd);
    ry += 28.0;
    let list: Vec<String> = s.friends.iter().cloned().collect();
    if list.is_empty() {
        ui.text("No friends added yet", x + 2.0, ry + 4.0, 0x9A_95A6, 1.0);
    }
    for f in list {
        if ry + 22.0 > y + h {
            break;
        }
        ui.round(x, ry, w, 22.0, 5.0, 0x0DFF_FFFF);
        ui.text(&f, x + 8.0, ry + 7.0, 0xD8_D4DE, 1.0);
        ui.button("Remove", x + w - 60.0, ry + 3.0, 56.0, 16.0, false, Hit::FriendRemove(f.clone()));
        ry += 25.0;
    }
}

fn privacy(ui: &mut Ui<'_, '_>, s: &mut State, x: f32, y: f32, w: f32, _h: f32) {
    heading(ui, x, y, "Stream", "Proof", "Keeps the menu, HUD and overlays out of OBS, Discord and other recordings. You still see them.");
    let mut ry = y + 34.0;
    let Some(m) = s.index("StreamProof") else {
        return;
    };
    ui.round(x, ry, w, 24.0, 5.0, 0x0DFF_FFFF);
    ui.text("Stream Proof", x + 8.0, ry + 8.0, 0xFF_FFFF, 1.0);
    ui.switch(x + w - 32.0, ry + 6.0, s.modules[m].on);
    ui.hit(x, ry, w, 24.0, Hit::Toggle(m));
    ry += 28.0;
    let status = crate::game::asteroid_stream::status();
    let (line, color) = if !s.modules[m].on {
        ("Off: everything the mod draws can be recorded".to_owned(), 0x9A_95A6)
    } else if crate::game::asteroid_stream::hidden_ok() {
        ("Hidden: Windows confirms the overlay is left out of captures".to_owned(), 0x60_E090)
    } else {
        (format!("Warning: {status}"), 0xFF_C040)
    };
    let line = ui.clip(&line, w - 4.0, 1.0);
    ui.text(&line, x + 2.0, ry + 2.0, color, 1.0);
    ry += 18.0;
    ui.text("Warning: Viewers can still see these while they are on:", x + 2.0, ry, 0xFF_C040, 1.0);
    ry += 13.0;
    let on: Vec<&str> = s.modules.iter().filter(|md| md.on && core::stream_leak(md.name)).map(|md| md.name).collect();
    let text = if on.is_empty() { "None of them is on".to_owned() } else { on.join(", ") };
    let text = ui.clip(&text, w - 4.0, 1.0);
    ui.text(&text, x + 2.0, ry, 0xD8_D4DE, 1.0);
    ry += 13.0;
    ui.text("They change the game's own picture or your view, which a recording shows. So does your cursor.", x + 2.0, ry, 0x9A_95A6, 0.75);
    ry += 20.0;
    heading(ui, x, ry, "Hide", "Name", "The name shown for you on your screen: chat, tab list, name tag, HUD.");
    ry += 30.0;
    let Some(n) = s.index("NameChanger") else {
        return;
    };
    ui.round(x, ry, w, 24.0, 5.0, 0x0DFF_FFFF);
    ui.text("Name Changer", x + 8.0, ry + 8.0, 0xFF_FFFF, 1.0);
    ui.switch(x + w - 32.0, ry + 6.0, s.modules[n].on);
    ui.hit(x + w - 40.0, ry, 40.0, 24.0, Hit::Toggle(n));
    let j = s.modules[n].sets.iter().position(|st| st.name == "Name").unwrap_or(0);
    let value = s.t("NameChanger", "Name").to_owned();
    ui.field(s, &value, "Name", x + 100.0, ry + 3.0, w - 150.0, 18.0, Focus::Set(n, j));
}

fn set_slider(s: &mut State, m: usize, set: usize, x: f32, w: f32, mouse: f32) {
    let t = f64::from(((mouse - x) / w.max(1.0)).clamp(0.0, 1.0));
    if let Some(Val::Num(v, min, max, step)) = s.modules.get_mut(m).and_then(|md| md.sets.get_mut(set)).map(|st| &mut st.val) {
        let raw = *min + (*max - *min) * t;
        let snapped = ((raw / *step).round() * *step).clamp(*min, *max);
        if (snapped - *v).abs() > 1e-9 {
            *v = snapped;
            s.dirty = true;
        }
    }
}

/// Ends typing, keeping what was typed.
fn commit(g: &Game<'_>, s: &mut State) {
    let text = std::mem::take(&mut s.gui.buffer);
    match std::mem::take(&mut s.gui.focus) {
        Focus::Set(m, j) => {
            if let Some(st) = s.modules.get_mut(m).and_then(|md| md.sets.get_mut(j)) {
                let _ = st.val.parse(text.trim());
                s.dirty = true;
            }
        }
        Focus::Search => s.gui.search = text,
        Focus::Config => s.gui.config_name = text,
        Focus::Friend => s.gui.friend_name = text,
        Focus::Picker => s.gui.picker_search = text,
        Focus::None => {}
    }
    let _ = g;
}

/// A mouse button over the panel.
pub fn click(g: &Game<'_>, s: &mut State, right: bool) {
    let k = K.with(|c| c.get());
    let (mx, my) = (g.cursor.pixel().0 / k, g.cursor.pixel().1 / k);
    let found = HITS.with(|h| {
        h.borrow()
            .iter()
            .rev()
            .find(|(r, _)| mx >= r[0] && mx < r[0] + r[2] && my >= r[1] && my < r[1] + r[3])
            .map(|(_, what)| what.clone())
    });
    let keep_focus = matches!(&found, Some(Hit::Focus(f)) if *f == s.gui.focus);
    if s.gui.focus != Focus::None && !keep_focus {
        commit(g, s);
    }
    let Some(what) = found else {
        return;
    };
    match what {
        Hit::Collapse => {
            s.gui.sidebar_collapsed = !s.gui.sidebar_collapsed;
            s.dirty = true;
        }
        Hit::Page(p) => {
            s.gui.page = p;
            s.gui.scroll = 0.0;
            s.gui.search.clear();
            s.gui.expanded = None;
        }
        Hit::Toggle(m) => s.toggle(m),
        Hit::Expand(m) => {
            if right {
                s.toggle(m);
            } else {
                s.gui.expanded = if s.gui.expanded == Some(m) { None } else { Some(m) };
            }
        }
        Hit::Bool(m, j) => {
            s.modules[m].sets[j].val.step(1);
            s.dirty = true;
        }
        Hit::Slider(m, j, x, w) => {
            s.gui.drag = Some((m, j, x, w));
            set_slider(s, m, j, x, w, mx);
        }
        Hit::Choice(m, j) if m >= 100_000 => {
            // A theme swatch: the module index and the swatch in one.
            let (swatch, module) = (m / 100_000 - 1, m % 100_000);
            if let Some(Val::Choice(i, _)) = s.modules.get_mut(module).and_then(|md| md.sets.get_mut(j)).map(|st| &mut st.val) {
                *i = swatch;
                s.dirty = true;
            }
        }
        Hit::Choice(m, j) => {
            s.modules[m].sets[j].val.step(if right { -1 } else { 1 });
            s.dirty = true;
        }
        Hit::Text(..) | Hit::Inside => {}
        Hit::Bind(m) => s.gui.binding = Some(m),
        Hit::Visible(m) => {
            s.modules[m].visible = !s.modules[m].visible;
            s.dirty = true;
        }
        Hit::Focus(f) => {
            if s.gui.focus != f {
                s.gui.buffer = match &f {
                    Focus::Set(m, j) => s.modules[*m].sets[*j].val.stored(),
                    Focus::Search => s.gui.search.clone(),
                    Focus::Config => s.gui.config_name.clone(),
                    Focus::Friend => s.gui.friend_name.clone(),
                    Focus::Picker => s.gui.picker_search.clone(),
                    Focus::None => String::new(),
                };
                s.gui.focus = f;
            }
        }
        Hit::ConfigNew => {
            let name = core::profile_key(s.gui.config_name.trim());
            if !name.is_empty() {
                match core::save_profile(g, s, &name) {
                    Ok(()) => s.say(format!("Saved the config {name}")),
                    Err(e) => s.say(format!("Could not save it: {e}")),
                }
                s.gui.config_name.clear();
                s.gui.configs = core::profiles(g);
            }
        }
        Hit::ConfigSave(name) => match core::save_profile(g, s, &name) {
            Ok(()) => s.say(format!("Saved the config {name}")),
            Err(e) => s.say(format!("Could not save it: {e}")),
        },
        Hit::ConfigLoad(name) => {
            if core::load_profile(g, s, &name) {
                s.say(format!("Loaded the config {name}"));
            }
        }
        Hit::ConfigDelete(name) => {
            core::delete_profile(g, &name);
            s.gui.configs = core::profiles(g);
            s.say(format!("Deleted the config {name}"));
        }
        Hit::FriendAdd => {
            let name = s.gui.friend_name.trim().to_owned();
            if !name.is_empty() {
                s.friends.insert(name);
                s.gui.friend_name.clear();
                s.dirty = true;
            }
        }
        Hit::FriendRemove(name) => {
            s.friends.remove(&name);
            s.dirty = true;
        }
        Hit::Move => {
            let o = s.gui.offset;
            s.gui.moving = Some((mx - o.0, my - o.1));
        }
        Hit::Picker(m, j) => {
            s.gui.picker = Some((m, j));
            s.gui.picker_search.clear();
            s.gui.picker_scroll = 0.0;
        }
        Hit::PickBlock(name) => {
            if let Some((m, j)) = s.gui.picker {
                let mut list = list_of(s, m, j);
                match list.iter().position(|x| *x == name) {
                    Some(i) => {
                        list.remove(i);
                    }
                    None => list.push(name),
                }
                set_list(s, m, j, &list);
            }
        }
        Hit::PickPreset(key) => {
            let Some((m, j)) = s.gui.picker else {
                return;
            };
            match key {
                "done" => {
                    s.gui.picker = None;
                    s.gui.picker_search.clear();
                }
                "clear" => set_list(s, m, j, &[]),
                _ => {
                    let mut list = list_of(s, m, j);
                    for (name, _) in all_blocks(g) {
                        let pick = if key == "ores" {
                            is_ore(&name)
                        } else {
                            matches!(
                                name.trim_start_matches("minecraft:"),
                                "diamond_ore" | "deepslate_diamond_ore" | "emerald_ore" | "deepslate_emerald_ore" | "ancient_debris"
                                    | "gold_ore" | "deepslate_gold_ore" | "nether_gold_ore"
                            )
                        };
                        if pick && !list.contains(&name) {
                            list.push(name);
                        }
                    }
                    set_list(s, m, j, &list);
                }
            }
        }
    }
}

/// A mouse button let go.
pub fn release(s: &mut State) {
    s.gui.drag = None;
    s.gui.moving = None;
}

pub fn wheel(s: &mut State, steps: f32) {
    if s.gui.picker.is_some() {
        s.gui.picker_scroll -= steps * 26.0;
    } else {
        s.gui.scroll -= steps * 24.0;
    }
}

/// The character a key types, for the panel's text boxes.
fn typed(key: &str, shift: bool) -> Option<char> {
    let name = key.strip_prefix("key.keyboard.")?;
    let mut it = name.chars();
    if let (Some(c), None) = (it.next(), it.next()) {
        if c.is_ascii_alphabetic() {
            return Some(if shift { c.to_ascii_uppercase() } else { c });
        }
        if c.is_ascii_digit() {
            return Some(c);
        }
    }
    Some(match (name, shift) {
        ("space", _) => ' ',
        ("minus", false) => '-',
        ("minus", true) => '_',
        ("semicolon", _) => ':',
        ("comma", _) => ',',
        ("period", _) => '.',
        ("slash", _) => '/',
        _ => return None,
    })
}

/// A key while the panel is open; true when the panel used it.
pub fn key(g: &Game<'_>, s: &mut State, key: &str, pressed: bool) -> bool {
    if key.ends_with("shift") && (key.contains("left") || s.gui.focus != Focus::None) {
        s.gui.shift = pressed;
    }
    if !pressed {
        return false;
    }
    if let Some(m) = s.gui.binding.take() {
        let name = s.modules[m].name;
        match key {
            "key.keyboard.escape" => {}
            "key.keyboard.delete" | "key.keyboard.backspace" => {
                s.modules[m].bind.clear();
                s.say(format!("{name} unbound"));
            }
            k => {
                s.modules[m].bind = k.to_owned();
                s.say(format!("{name} bound to {}", core::key_label(k)));
            }
        }
        s.dirty = true;
        return true;
    }
    if s.gui.focus != Focus::None {
        match key {
            "key.keyboard.escape" => {
                s.gui.buffer.clear();
                s.gui.focus = Focus::None;
            }
            "key.keyboard.enter" | "key.keyboard.keypad.enter" => commit(g, s),
            "key.keyboard.backspace" => {
                s.gui.buffer.pop();
                if s.gui.focus == Focus::Search {
                    s.gui.search = s.gui.buffer.clone();
                    s.gui.scroll = 0.0;
                }
                if s.gui.focus == Focus::Picker {
                    s.gui.picker_search = s.gui.buffer.clone();
                    s.gui.picker_scroll = 0.0;
                }
            }
            k => {
                if let Some(c) = typed(k, s.gui.shift) {
                    s.gui.buffer.push(c);
                    if s.gui.focus == Focus::Search {
                        s.gui.search = s.gui.buffer.clone();
                        s.gui.scroll = 0.0;
                    }
                    if s.gui.focus == Focus::Picker {
                        s.gui.picker_search = s.gui.buffer.clone();
                        s.gui.picker_scroll = 0.0;
                    }
                }
            }
        }
        return true;
    }
    if key == "key.keyboard.escape" {
        if s.gui.picker.take().is_some() {
            return true;
        }
        s.gui.open = false;
        return true;
    }
    false
}
