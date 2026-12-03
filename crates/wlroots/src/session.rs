use std::fmt;
use std::os::fd::{AsFd, FromRawFd, OwnedFd};

use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::{wl_output, wl_registry, wl_seat};
use wayland_client::{event_created_child, Connection, Dispatch, EventQueue, QueueHandle};
use wayland_protocols::xdg::xdg_output::zv1::client::{zxdg_output_manager_v1, zxdg_output_v1};
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::{
    zwp_virtual_keyboard_manager_v1, zwp_virtual_keyboard_v1,
};
use wayland_protocols_wlr::foreign_toplevel::v1::client::{
    zwlr_foreign_toplevel_handle_v1 as handle, zwlr_foreign_toplevel_manager_v1 as manager,
};
use wayland_protocols_wlr::output_power_management::v1::client::{zwlr_output_power_manager_v1, zwlr_output_power_v1};
use wayland_protocols_wlr::virtual_pointer::v1::client::{
    zwlr_virtual_pointer_manager_v1, zwlr_virtual_pointer_v1,
};

use crate::keymap::{parse_combo, Keymap, Sym};

#[derive(Debug)]
pub struct WlrError(pub String);

impl fmt::Display for WlrError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for WlrError {}

fn err<E: fmt::Display>(what: &str) -> impl FnOnce(E) -> WlrError + '_ {
    move |e| WlrError(format!("{what}: {e}"))
}

#[derive(Clone, Debug)]
pub struct Toplevel {
    pub index: usize,
    pub title: String,
    pub app_id: String,
    pub activated: bool,
    pub minimized: bool,
    pub maximized: bool,
    pub fullscreen: bool,
    pub closed: bool,
}

struct Tl {
    handle: handle::ZwlrForeignToplevelHandleV1,
    pub info: Toplevel,
    pending: Toplevel,
}

#[derive(Default)]
struct OutInfo {
    wl: Option<wl_output::WlOutput>,
    name: String,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

#[derive(Default)]
struct State {
    toplevels: Vec<Tl>,
    outputs: Vec<OutInfo>,
    out_ids: Vec<(u32, usize)>,
    caps: u32,
    power: Vec<(usize, i64)>,
}

pub struct Session {
    conn: Connection,
    queue: EventQueue<State>,
    qh: QueueHandle<State>,
    state: State,
    seat: wl_seat::WlSeat,
    toplevel_mgr: Option<manager::ZwlrForeignToplevelManagerV1>,
    kbd_mgr: Option<zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1>,
    ptr_mgr: Option<zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1>,
    pointer: Option<zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1>,
    globals: Vec<(String, u32)>,
    keepalive: Vec<zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1>,
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(_: &mut Self, _: &wl_registry::WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<zwlr_output_power_manager_v1::ZwlrOutputPowerManagerV1, ()> for State {
    fn event(_: &mut Self, _: &zwlr_output_power_manager_v1::ZwlrOutputPowerManagerV1, _: zwlr_output_power_manager_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<zwlr_output_power_v1::ZwlrOutputPowerV1, usize> for State {
    fn event(st: &mut Self, _: &zwlr_output_power_v1::ZwlrOutputPowerV1, ev: zwlr_output_power_v1::Event, idx: &usize, _: &Connection, _: &QueueHandle<Self>) {
        match ev {
            zwlr_output_power_v1::Event::Mode { mode } => {
                let v = match mode {
                    wayland_client::WEnum::Value(zwlr_output_power_v1::Mode::On) => 1,
                    wayland_client::WEnum::Value(_) => 0,
                    _ => -1,
                };
                st.power.retain(|p| p.0 != *idx);
                st.power.push((*idx, v));
            }
            zwlr_output_power_v1::Event::Failed => {
                st.power.retain(|p| p.0 != *idx);
                st.power.push((*idx, -2));
            }
            _ => {}
        }
    }
}
impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn event(st: &mut Self, _: &wl_seat::WlSeat, ev: wl_seat::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let wl_seat::Event::Capabilities { capabilities } = ev {
            st.caps = match capabilities {
                wayland_client::WEnum::Value(v) => v.bits(),
                _ => 0,
            };
        }
    }
}
impl Dispatch<zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1, ()> for State {
    fn event(_: &mut Self, _: &zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1, _: zwp_virtual_keyboard_manager_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1, ()> for State {
    fn event(_: &mut Self, _: &zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1, _: zwp_virtual_keyboard_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1, ()> for State {
    fn event(_: &mut Self, _: &zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1, _: zwlr_virtual_pointer_manager_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1, ()> for State {
    fn event(_: &mut Self, _: &zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1, _: zwlr_virtual_pointer_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<zxdg_output_manager_v1::ZxdgOutputManagerV1, ()> for State {
    fn event(_: &mut Self, _: &zxdg_output_manager_v1::ZxdgOutputManagerV1, _: zxdg_output_manager_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<wl_output::WlOutput, ()> for State {
    fn event(_: &mut Self, _: &wl_output::WlOutput, _: wl_output::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<zxdg_output_v1::ZxdgOutputV1, usize> for State {
    fn event(state: &mut Self, _: &zxdg_output_v1::ZxdgOutputV1, event: zxdg_output_v1::Event, idx: &usize, _: &Connection, _: &QueueHandle<Self>) {
        let Some(out) = state.outputs.get_mut(*idx) else { return };
        match event {
            zxdg_output_v1::Event::LogicalPosition { x, y } => {
                out.x = x;
                out.y = y;
            }
            zxdg_output_v1::Event::LogicalSize { width, height } => {
                out.w = width;
                out.h = height;
            }
            zxdg_output_v1::Event::Name { name } => out.name = name,
            _ => {}
        }
    }
}

impl Dispatch<manager::ZwlrForeignToplevelManagerV1, ()> for State {
    fn event(state: &mut Self, _: &manager::ZwlrForeignToplevelManagerV1, event: manager::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let manager::Event::Toplevel { toplevel } = event {
            let info = Toplevel {
                index: state.toplevels.len(),
                title: String::new(),
                app_id: String::new(),
                activated: false,
                minimized: false,
                maximized: false,
                fullscreen: false,
                closed: false,
            };
            state.toplevels.push(Tl { handle: toplevel, pending: info.clone(), info });
        }
    }
    event_created_child!(State, manager::ZwlrForeignToplevelManagerV1, [
        manager::EVT_TOPLEVEL_OPCODE => (handle::ZwlrForeignToplevelHandleV1, ()),
    ]);
}

impl Dispatch<handle::ZwlrForeignToplevelHandleV1, ()> for State {
    fn event(state: &mut Self, proxy: &handle::ZwlrForeignToplevelHandleV1, event: handle::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        let Some(tl) = state.toplevels.iter_mut().find(|t| t.handle == *proxy) else { return };
        match event {
            handle::Event::Title { title } => tl.pending.title = title,
            handle::Event::AppId { app_id } => tl.pending.app_id = app_id,
            handle::Event::State { state: bytes } => {
                let vals: Vec<u32> = bytes.chunks_exact(4).map(|c| u32::from_ne_bytes([c[0], c[1], c[2], c[3]])).collect();
                tl.pending.maximized = vals.contains(&0);
                tl.pending.minimized = vals.contains(&1);
                tl.pending.activated = vals.contains(&2);
                tl.pending.fullscreen = vals.contains(&3);
            }
            handle::Event::Done => tl.info = tl.pending.clone(),
            handle::Event::Closed => {
                tl.pending.closed = true;
                tl.info.closed = true;
            }
            _ => {}
        }
    }
}

fn now_ms() -> u32 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: ts is a valid out pointer for the duration of the call.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    (ts.tv_sec as u64 * 1000 + ts.tv_nsec as u64 / 1_000_000) as u32
}

impl Session {
    pub fn connect() -> Result<Self, WlrError> {
        let conn = Connection::connect_to_env().map_err(err("cannot connect to the Wayland display (is WAYLAND_DISPLAY set?)"))?;
        let (list, mut queue) = registry_queue_init::<State>(&conn).map_err(err("registry"))?;
        let qh = queue.handle();
        let mut state = State::default();
        let globals: Vec<(String, u32)> = list.contents().with_list(|l| l.iter().map(|g| (g.interface.clone(), g.version)).collect());
        let seat: wl_seat::WlSeat = list.bind(&qh, 1..=7, ()).map_err(err("wl_seat missing"))?;
        let toplevel_mgr = list.bind::<manager::ZwlrForeignToplevelManagerV1, _, _>(&qh, 1..=3, ()).ok();
        let kbd_mgr = list.bind::<zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1, _, _>(&qh, 1..=1, ()).ok();
        let ptr_mgr = list.bind::<zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1, _, _>(&qh, 1..=2, ()).ok();
        let xdg_mgr = list.bind::<zxdg_output_manager_v1::ZxdgOutputManagerV1, _, _>(&qh, 1..=3, ()).ok();
        if let Some(xdg) = &xdg_mgr {
            let outs: Vec<(u32, u32)> = list
                .contents()
                .with_list(|l| l.iter().filter(|g| g.interface == "wl_output").map(|g| (g.name, g.version)).collect());
            for (name, version) in outs {
                let wl: wl_output::WlOutput = list.registry().bind(name, version.min(4), &qh, ());
                let idx = state.outputs.len();
                state.outputs.push(OutInfo { wl: Some(wl.clone()), ..Default::default() });
                state.out_ids.push((name, idx));
                xdg.get_xdg_output(&wl, &qh, idx);
            }
        }
        queue.roundtrip(&mut state).map_err(err("roundtrip"))?;
        queue.roundtrip(&mut state).map_err(err("roundtrip"))?;
        Ok(Self { conn, queue, qh, state, seat, toplevel_mgr, kbd_mgr, ptr_mgr, pointer: None, globals, keepalive: Vec::new() })
    }

    /// Interface names and versions the compositor advertises.
    pub fn globals(&self) -> &[(String, u32)] {
        &self.globals
    }

    /// Read (and optionally set) output power. -2 = failed/unsupported.
    pub fn power(&mut self, set: Option<bool>) -> Result<Vec<String>, WlrError> {
        let conn_globals = self.globals.iter().any(|g| g.0 == "zwlr_output_power_manager_v1");
        if !conn_globals {
            return Err(WlrError("no zwlr_output_power_manager_v1".into()));
        }
        let (list, _q) = {
            let (l, q) = registry_queue_init::<State>(&self.conn).map_err(err("registry"))?;
            (l, q)
        };
        let mgr = list
            .bind::<zwlr_output_power_manager_v1::ZwlrOutputPowerManagerV1, _, _>(&self.qh, 1..=1, ())
            .map_err(err("power manager bind"))?;
        let mut objs = vec![];
        for (i, o) in self.state.outputs.iter().enumerate() {
            if let Some(wl) = &o.wl {
                objs.push((i, mgr.get_output_power(wl, &self.qh, i)));
            }
        }
        self.roundtrip()?;
        self.roundtrip()?;
        let mut out = vec![];
        for (i, _) in &objs {
            out.push(format!("{}: mode before = {}", self.state.outputs[*i].name, mode_name(&self.state.power, *i)));
        }
        if let Some(on) = set {
            for (_, p) in &objs {
                p.set_mode(if on { zwlr_output_power_v1::Mode::On } else { zwlr_output_power_v1::Mode::Off });
            }
            self.roundtrip()?;
            self.roundtrip()?;
            for (i, _) in &objs {
                out.push(format!("{}: mode after = {}", self.state.outputs[*i].name, mode_name(&self.state.power, *i)));
            }
        }
        for (_, p) in objs {
            p.destroy();
        }
        self.roundtrip()?;
        Ok(out)
    }

    pub fn outputs(&self) -> Vec<(String, i32, i32, i32, i32)> {
        self.state.outputs.iter().map(|o| (o.name.clone(), o.x, o.y, o.w, o.h)).collect()
    }

    fn roundtrip(&mut self) -> Result<(), WlrError> {
        self.queue.roundtrip(&mut self.state).map(|_| ()).map_err(err("roundtrip"))
    }

    pub fn toplevels(&mut self) -> Result<Vec<Toplevel>, WlrError> {
        if self.toplevel_mgr.is_none() {
            return Err(WlrError("compositor has no zwlr_foreign_toplevel_manager_v1".into()));
        }
        self.roundtrip()?;
        Ok(self.state.toplevels.iter().filter(|t| !t.info.closed).map(|t| t.info.clone()).collect())
    }

    /// Match by exact index, then app_id equality, then a case-insensitive
    /// substring of title or app_id. Punctuation is ignored, so "gnome-terminal"
    /// matches "org.gnome.Terminal".
    fn find(&mut self, query: &str) -> Result<usize, WlrError> {
        let list = self.toplevels()?;
        if let Ok(i) = query.parse::<usize>() {
            if let Some(t) = list.iter().find(|t| t.index == i) {
                return Ok(t.index);
            }
        }
        let norm = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase();
        let q = norm(query);
        let exact: Vec<&Toplevel> = list.iter().filter(|t| norm(&t.app_id) == q).collect();
        let hits: Vec<&Toplevel> = if exact.is_empty() {
            list.iter().filter(|t| norm(&t.title).contains(&q) || norm(&t.app_id).contains(&q)).collect()
        } else {
            exact
        };
        match hits.as_slice() {
            [one] => Ok(one.index),
            [] => Err(WlrError(format!(
                "no window matches '{query}'; open windows: {}",
                list.iter().map(|t| format!("{}:{}:{}", t.index, t.app_id, t.title)).collect::<Vec<_>>().join(" | ")
            ))),
            many => Err(WlrError(format!(
                "'{query}' matches {} windows ({}); use the index",
                many.len(),
                many.iter().map(|t| format!("{}:{}", t.index, t.app_id)).collect::<Vec<_>>().join(", ")
            ))),
        }
    }

    pub fn focus(&mut self, query: &str, allow_click: bool) -> Result<Toplevel, WlrError> {
        let (log, ok) = self.focus_diag(query, allow_click)?;
        let i = self.find(query)?;
        if ok {
            return Ok(self.state.toplevels[i].info.clone());
        }
        Err(WlrError(format!("window never reported activated; something holds exclusive input: close any open launcher/overview overlay (try `key Escape` first, then tap outside it) or unlock the screen, and check `power`. A layer-shell overlay with exclusive keyboard focus makes every window refuse focus. {}", log.join(" ; "))))
    }
    fn wait_active(&mut self, i: usize, polls: u32) -> Result<bool, WlrError> {
        for _ in 0..polls {
            self.roundtrip()?;
            if self.state.toplevels[i].info.activated {
                return Ok(true);
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        Ok(false)
    }

    /// Try focus strategies in order and log each one. Strategy 2 keeps a
    /// virtual keyboard alive so the seat has a keyboard while activating.
    /// Strategy 3 clicks the output centre and only runs when `allow_click`.
    pub fn focus_diag(&mut self, query: &str, allow_click: bool) -> Result<(Vec<String>, bool), WlrError> {
        let i = self.find(query)?;
        self.roundtrip()?;
        if let Ok(p) = self.pointer() {
            // wake a blanked/idle output with a 1px jiggle
            p.motion(now_ms(), 1.0, 0.0);
            p.frame();
            p.motion(now_ms(), -1.0, 0.0);
            p.frame();
            let _ = self.roundtrip();
            std::thread::sleep(std::time::Duration::from_millis(300));
        }
        let mut log = vec![format!("seat_caps={} (1=pointer,2=keyboard,4=touch)", self.state.caps)];
        let h = self.state.toplevels[i].handle.clone();
        log.push(format!("before: {}", self.describe(i)));
        h.unset_minimized();
        h.activate(&self.seat);
        let ok = self.wait_active(i, 10)?;
        log.push(format!("1 activate: activated={ok} {}", self.describe(i)));
        if ok {
            return Ok((log, true));
        }
        let map = {
            let mut m = Keymap::new();
            m.code(Sym::Char('a'));
            m
        };
        let kbd = self.keyboard(&map)?;
        kbd.modifiers(0, 0, 0, 0);
        self.keepalive.push(kbd);
        self.roundtrip()?;
        self.roundtrip()?;
        log.push(format!("seat_caps_after_vkbd={}", self.state.caps));
        h.activate(&self.seat);
        let ok = self.wait_active(i, 10)?;
        log.push(format!("2 activate with live virtual keyboard: activated={ok} {}", self.describe(i)));
        if ok {
            return Ok((log, true));
        }
        if allow_click {
            let (x0, y0, w, hh) = self.layout_extent()?;
            self.click(x0 + w / 2, y0 + hh / 2, "left", 1)?;
            let ok = self.wait_active(i, 10)?;
            log.push(format!("3 click output centre: activated={ok} {}", self.describe(i)));
            if ok {
                return Ok((log, true));
            }
        }
        Ok((log, false))
    }

    fn describe(&self, i: usize) -> String {
        let t = &self.state.toplevels[i].info;
        format!("window {}:{} activated={} maximized={} minimized={}", t.index, t.app_id, t.activated, t.maximized, t.minimized)
    }

    pub fn close_window(&mut self, query: &str) -> Result<Toplevel, WlrError> {
        let i = self.find(query)?;
        let info = self.state.toplevels[i].info.clone();
        self.state.toplevels[i].handle.close();
        self.roundtrip()?;
        Ok(info)
    }

    fn keyboard(&mut self, map: &Keymap) -> Result<zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1, WlrError> {
        let mgr = self.kbd_mgr.as_ref().ok_or_else(|| WlrError("compositor has no zwp_virtual_keyboard_manager_v1".into()))?;
        let kbd = mgr.create_virtual_keyboard(&self.seat, &self.qh, ());
        let text = map.to_xkb_text();
        let bytes = text.as_bytes();
        let size = bytes.len() as u32 + 1;
        // SAFETY: memfd_create returns a fresh fd that we own on success.
        let raw = unsafe { libc::memfd_create(c"agent-desktop-keymap".as_ptr(), libc::MFD_CLOEXEC) };
        if raw < 0 {
            return Err(WlrError("memfd_create failed".into()));
        }
        // SAFETY: raw is a valid, owned fd.
        let fd = unsafe { OwnedFd::from_raw_fd(raw) };
        let mut data = bytes.to_vec();
        data.push(0);
        // SAFETY: data and fd outlive the call; length matches the buffer.
        let n = unsafe { libc::write(raw, data.as_ptr().cast(), data.len()) };
        if n < 0 || n as usize != data.len() {
            return Err(WlrError("keymap write failed".into()));
        }
        kbd.keymap(1, fd.as_fd(), size);
        self.roundtrip()?;
        Ok(kbd)
    }

    /// Type text into the focused window with a per-call keymap.
    pub fn type_text(&mut self, text: &str, delay_ms: u64) -> Result<usize, WlrError> {
        let mut map = Keymap::new();
        let codes: Vec<u32> = text.chars().map(|c| map.code(Sym::Char(c))).collect();
        if codes.is_empty() {
            return Ok(0);
        }
        if map.len() > 240 {
            return Err(WlrError("too many distinct characters in one call".into()));
        }
        let kbd = self.keyboard(&map)?;
        for code in &codes {
            kbd.key(now_ms(), *code, 1);
            self.roundtrip()?;
            kbd.key(now_ms(), *code, 0);
            self.roundtrip()?;
            if delay_ms > 0 {
                std::thread::sleep(std::time::Duration::from_millis(delay_ms));
            }
        }
        kbd.destroy();
        self.roundtrip()?;
        Ok(codes.len())
    }

    /// Send raw keysym press/release steps (the agent-desktop keysym path).
    /// Returns the number of key events delivered.
    pub fn send_keysyms(&mut self, steps: &[(u32, bool)]) -> Result<usize, WlrError> {
        if steps.is_empty() {
            return Ok(0);
        }
        let mut map = Keymap::new();
        let codes: Vec<(u32, bool)> = steps.iter().map(|(sym, down)| (map.code(Sym::Raw(*sym)), *down)).collect();
        if map.len() > 240 {
            return Err(WlrError("too many distinct keysyms in one call".into()));
        }
        let kbd = self.keyboard(&map)?;
        // Toolkits read Ctrl/Alt/Shift from the modifier state, not from the
        // modifier key events, so a modifier step also updates that state.
        let bit = |sym: u32| match sym {
            0xffe1 | 0xffe2 => 1u32,
            0xffe3 | 0xffe4 => 4,
            0xffe9 | 0xffea => 8,
            0xffeb | 0xffec => 64,
            _ => 0,
        };
        let mut mask = 0u32;
        for ((code, down), (sym, _)) in codes.iter().zip(steps.iter()) {
            let b = bit(*sym);
            kbd.key(now_ms(), *code, u32::from(*down));
            if b != 0 {
                if *down { mask |= b } else { mask &= !b }
                kbd.modifiers(mask, 0, 0, 0);
            }
            self.roundtrip()?;
            let hold = if b == 0 && *down && mask != 0 { 40 } else { 4 };
            std::thread::sleep(std::time::Duration::from_millis(hold));
        }
        kbd.modifiers(0, 0, 0, 0);
        kbd.destroy();
        self.roundtrip()?;
        Ok(codes.len())
    }

    /// Press a combo such as `ctrl+shift+t`, `Return` or `alt+F4`.
    pub fn key(&mut self, spec: &str) -> Result<(), WlrError> {
        let combo = parse_combo(spec).map_err(WlrError)?;
        let mut map = Keymap::new();
        let mods: Vec<u32> = combo.modifiers.iter().map(|m| map.code(Sym::Named(m))).collect();
        let key = map.code(combo.key);
        let kbd = self.keyboard(&map)?;
        let mut mask = 0u32;
        for name in &combo.modifiers {
            mask |= crate::keymap::modifier_mask(name);
        }
        for m in &mods {
            kbd.key(now_ms(), *m, 1);
        }
        kbd.modifiers(mask, 0, 0, 0);
        self.roundtrip()?;
        kbd.key(now_ms(), key, 1);
        self.roundtrip()?;
        std::thread::sleep(std::time::Duration::from_millis(40));
        kbd.key(now_ms(), key, 0);
        for m in mods.iter().rev() {
            kbd.key(now_ms(), *m, 0);
        }
        kbd.modifiers(0, 0, 0, 0);
        self.roundtrip()?;
        kbd.destroy();
        self.roundtrip()
    }

    pub fn layout_size(&self) -> Option<(i32, i32)> {
        self.layout_extent().ok().map(|e| (e.2, e.3))
    }

    pub fn layout_extent(&self) -> Result<(i32, i32, i32, i32), WlrError> {
        let outs: Vec<&OutInfo> = self.state.outputs.iter().filter(|o| o.w > 0 && o.h > 0).collect();
        if outs.is_empty() {
            return Err(WlrError("no output geometry (compositor lacks zxdg_output_manager_v1)".into()));
        }
        let x0 = outs.iter().map(|o| o.x).min().unwrap_or(0);
        let y0 = outs.iter().map(|o| o.y).min().unwrap_or(0);
        let x1 = outs.iter().map(|o| o.x + o.w).max().unwrap_or(0);
        let y1 = outs.iter().map(|o| o.y + o.h).max().unwrap_or(0);
        Ok((x0, y0, x1 - x0, y1 - y0))
    }

    fn pointer(&mut self) -> Result<zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1, WlrError> {
        if let Some(p) = &self.pointer {
            return Ok(p.clone());
        }
        let mgr = self.ptr_mgr.as_ref().ok_or_else(|| WlrError("compositor has no zwlr_virtual_pointer_manager_v1".into()))?;
        let p = mgr.create_virtual_pointer(Some(&self.seat), &self.qh, ());
        self.pointer = Some(p.clone());
        Ok(p)
    }

    /// Move to global layout coordinates (logical pixels).
    pub fn move_to(&mut self, x: i32, y: i32) -> Result<(), WlrError> {
        let (x0, y0, w, h) = self.layout_extent()?;
        let p = self.pointer()?;
        let ax = (x - x0).clamp(0, w - 1) as u32;
        let ay = (y - y0).clamp(0, h - 1) as u32;
        p.motion_absolute(now_ms(), ax, ay, w as u32, h as u32);
        p.frame();
        self.roundtrip()
    }

    /// Click at global coordinates. `button`: left, right, middle. `count`: 1 or 2.
    pub fn click(&mut self, x: i32, y: i32, button: &str, count: u32) -> Result<(), WlrError> {
        let code: u32 = match button {
            "left" => 0x110,
            "right" => 0x111,
            "middle" => 0x112,
            other => return Err(WlrError(format!("unknown button {other}"))),
        };
        self.move_to(x, y)?;
        std::thread::sleep(std::time::Duration::from_millis(30));
        let p = self.pointer()?;
        for _ in 0..count.max(1) {
            p.button(now_ms(), code, wayland_client::protocol::wl_pointer::ButtonState::Pressed);
            p.frame();
            self.roundtrip()?;
            std::thread::sleep(std::time::Duration::from_millis(40));
            p.button(now_ms(), code, wayland_client::protocol::wl_pointer::ButtonState::Released);
            p.frame();
            self.roundtrip()?;
            std::thread::sleep(std::time::Duration::from_millis(60));
        }
        Ok(())
    }

    /// Ask the compositor to maximize (or restore) a window and wait for it.
    pub fn set_maximized(&mut self, query: &str, on: bool) -> Result<Toplevel, WlrError> {
        let i = self.find(query)?;
        let h = self.state.toplevels[i].handle.clone();
        if on {
            h.unset_minimized();
            h.set_maximized();
        } else {
            h.unset_maximized();
        }
        for _ in 0..30 {
            self.roundtrip()?;
            if self.state.toplevels[i].info.maximized == on {
                std::thread::sleep(std::time::Duration::from_millis(400));
                self.roundtrip()?;
                return Ok(self.state.toplevels[i].info.clone());
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        Err(WlrError(format!("window did not become maximized={on}")))
    }

    /// Press at `from`, move to `to` in `ticks` steps of `tick_ms`, release.
    pub fn drag(&mut self, from: (i32, i32), to: (i32, i32), ticks: u32, tick_ms: u64) -> Result<(), WlrError> {
        use wayland_client::protocol::wl_pointer::ButtonState;
        let sleep = |ms: u64| std::thread::sleep(std::time::Duration::from_millis(ms));
        self.move_to(from.0, from.1)?;
        sleep(80);
        let p = self.pointer()?;
        p.button(now_ms(), 0x110, ButtonState::Pressed);
        p.frame();
        self.roundtrip()?;
        sleep(120);
        let ticks = ticks.max(1);
        for k in 1..=ticks {
            let f = f64::from(k) / f64::from(ticks);
            let x = from.0 + ((f64::from(to.0 - from.0)) * f).round() as i32;
            let y = from.1 + ((f64::from(to.1 - from.1)) * f).round() as i32;
            self.move_to(x, y)?;
            sleep(tick_ms);
        }
        sleep(150);
        let p = self.pointer()?;
        p.button(now_ms(), 0x110, ButtonState::Released);
        p.frame();
        self.roundtrip()
    }

    /// Vertical wheel scroll in 15-unit steps; positive scrolls down.
    pub fn scroll(&mut self, steps: i32) -> Result<(), WlrError> {
        use wayland_client::protocol::wl_pointer::{Axis, AxisSource};
        let p = self.pointer()?;
        let one = steps.signum();
        // One frame per wheel notch: toolkits fold a multi-notch frame into a
        // single step.
        for _ in 0..steps.unsigned_abs() {
            p.axis_source(AxisSource::Wheel);
            p.axis_discrete(now_ms(), Axis::VerticalScroll, f64::from(one) * 15.0, one);
            p.frame();
            self.roundtrip()?;
            std::thread::sleep(std::time::Duration::from_millis(40));
        }
        // Keep the pointer alive a moment: a browser animates the scroll and
        // drops the gesture when the device disappears under it.
        std::thread::sleep(std::time::Duration::from_millis(400));
        Ok(())
    }

    /// Create the virtual pointer and keep it alive for `ms` (diagnostics).
    pub fn hold_pointer(&mut self, ms: u64) -> Result<(), WlrError> {
        self.pointer()?;
        self.roundtrip()?;
        std::thread::sleep(std::time::Duration::from_millis(ms));
        Ok(())
    }

    pub fn display_name(&self) -> String {
        self.conn.backend().display_id().protocol_id().to_string()
    }
}


fn mode_name(p: &[(usize, i64)], i: usize) -> &'static str {
    match p.iter().find(|x| x.0 == i).map(|x| x.1) {
        Some(1) => "on",
        Some(0) => "off",
        Some(-2) => "failed",
        _ => "unknown",
    }
}
