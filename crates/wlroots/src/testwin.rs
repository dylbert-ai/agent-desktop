//! A tiny Wayland window that reports the keyboard, pointer and activation
//! events it receives as JSON lines. It lets a person or agent verify that
//! focus, typing and clicking really reach a window, with no other tools.

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd};
use std::time::{Duration, Instant};

use serde_json::json;
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::{
    wl_buffer, wl_compositor, wl_keyboard, wl_pointer, wl_registry, wl_seat, wl_shm, wl_shm_pool, wl_surface,
};
use wayland_client::{Connection, Dispatch, QueueHandle, WEnum};
use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};

use crate::session::WlrError;

struct Tw {
    surface: Option<wl_surface::WlSurface>,
    shm: Option<wl_shm::WlShm>,
    configured: bool,
    drawn: bool,
    activated: bool,
    keymap: HashMap<u32, String>,
    typed: String,
    keys: u32,
    clicks: u32,
    kb: Option<wl_keyboard::WlKeyboard>,
    ptr: Option<wl_pointer::WlPointer>,
    log: Vec<serde_json::Value>,
}

fn emit(st: &mut Tw, v: serde_json::Value) {
    println!("{v}");
    let _ = std::io::stdout().flush();
    st.log.push(v);
}

fn parse_keymap(text: &str) -> HashMap<u32, String> {
    let mut codes: HashMap<String, u32> = HashMap::new();
    let mut out = HashMap::new();
    for line in text.lines() {
        let l = line.trim();
        if let Some(rest) = l.strip_prefix('<') {
            if let Some((name, tail)) = rest.split_once('>') {
                if let Some(num) = tail.trim().strip_prefix('=') {
                    if let Ok(n) = num.trim().trim_end_matches(';').trim().parse::<u32>() {
                        codes.insert(name.to_string(), n);
                    }
                }
            }
        }
        if let Some(rest) = l.strip_prefix("key <") {
            if let Some((name, tail)) = rest.split_once('>') {
                if let (Some(code), Some(open)) = (codes.get(name), tail.find("[")) {
                    let inner = tail[open + 1..].split(']').next().unwrap_or("").trim();
                    let sym = inner.split(',').next().unwrap_or("").trim().to_string();
                    out.insert(*code - 8, sym);
                }
            }
        }
    }
    out
}

fn sym_char(sym: &str) -> Option<char> {
    if let Some(hex) = sym.strip_prefix('U') {
        if let Ok(n) = u32::from_str_radix(hex, 16) {
            return char::from_u32(n);
        }
    }
    match sym {
        "space" => Some(' '),
        "Return" => Some('\n'),
        "Tab" => Some('\t'),
        _ if sym.chars().count() == 1 => sym.chars().next(),
        _ => None,
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Tw {
    fn event(_: &mut Self, _: &wl_registry::WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<wl_compositor::WlCompositor, ()> for Tw {
    fn event(_: &mut Self, _: &wl_compositor::WlCompositor, _: wl_compositor::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<wl_shm::WlShm, ()> for Tw {
    fn event(_: &mut Self, _: &wl_shm::WlShm, _: wl_shm::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<wl_shm_pool::WlShmPool, ()> for Tw {
    fn event(_: &mut Self, _: &wl_shm_pool::WlShmPool, _: wl_shm_pool::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<wl_buffer::WlBuffer, ()> for Tw {
    fn event(_: &mut Self, _: &wl_buffer::WlBuffer, _: wl_buffer::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<wl_surface::WlSurface, ()> for Tw {
    fn event(st: &mut Self, _: &wl_surface::WlSurface, ev: wl_surface::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match ev {
            wl_surface::Event::Enter { .. } => emit(st, json!({"ev": "surface_enter"})),
            wl_surface::Event::Leave { .. } => emit(st, json!({"ev": "surface_leave"})),
            _ => {}
        }
    }
}
impl Dispatch<xdg_wm_base::XdgWmBase, ()> for Tw {
    fn event(_: &mut Self, base: &xdg_wm_base::XdgWmBase, event: xdg_wm_base::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            base.pong(serial);
        }
    }
}
impl Dispatch<xdg_surface::XdgSurface, ()> for Tw {
    fn event(st: &mut Self, xs: &xdg_surface::XdgSurface, event: xdg_surface::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let xdg_surface::Event::Configure { serial } = event {
            xs.ack_configure(serial);
            st.configured = true;
            emit(st, json!({"ev": "xdg_configure", "serial": serial}));
        }
    }
}
impl Dispatch<xdg_toplevel::XdgToplevel, ()> for Tw {
    fn event(st: &mut Self, _: &xdg_toplevel::XdgToplevel, event: xdg_toplevel::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let xdg_toplevel::Event::Configure { states, width, height } = event {
            let raw: Vec<u32> = states.chunks_exact(4).map(|c| u32::from_ne_bytes([c[0], c[1], c[2], c[3]])).collect();
            emit(st, json!({"ev": "toplevel_configure", "w": width, "h": height, "states": raw}));
            let act = states.chunks_exact(4).any(|c| u32::from_ne_bytes([c[0], c[1], c[2], c[3]]) == 4);
            if act != st.activated {
                st.activated = act;
                emit(st, json!({"ev": "activated", "value": act}));
            }
        }
    }
}
impl Dispatch<wl_seat::WlSeat, ()> for Tw {
    fn event(st: &mut Self, seat: &wl_seat::WlSeat, event: wl_seat::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        if let wl_seat::Event::Capabilities { capabilities: WEnum::Value(c) } = event {
            if c.contains(wl_seat::Capability::Keyboard) && st.kb.is_none() {
                st.kb = Some(seat.get_keyboard(qh, ()));
            }
            if c.contains(wl_seat::Capability::Pointer) && st.ptr.is_none() {
                st.ptr = Some(seat.get_pointer(qh, ()));
            }
        }
    }
}
impl Dispatch<wl_keyboard::WlKeyboard, ()> for Tw {
    fn event(st: &mut Self, _: &wl_keyboard::WlKeyboard, event: wl_keyboard::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            wl_keyboard::Event::Keymap { fd, size, .. } => {
                let mut f = std::fs::File::from(fd);
                let _ = f.seek(SeekFrom::Start(0));
                let mut buf = vec![0u8; size as usize];
                if f.read_exact(&mut buf).is_ok() {
                    let text = String::from_utf8_lossy(&buf).trim_end_matches('\0').to_string();
                    st.keymap = parse_keymap(&text);
                    emit(st, json!({"ev": "keymap", "keys": st.keymap.len()}));
                }
            }
            wl_keyboard::Event::Enter { .. } => emit(st, json!({"ev": "kb_enter"})),
            wl_keyboard::Event::Leave { .. } => emit(st, json!({"ev": "kb_leave"})),
            wl_keyboard::Event::Key { key, state, .. } => {
                let pressed = matches!(state, WEnum::Value(wl_keyboard::KeyState::Pressed));
                let sym = st.keymap.get(&key).cloned().unwrap_or_default();
                if pressed {
                    st.keys += 1;
                    if let Some(c) = sym_char(&sym) {
                        st.typed.push(c);
                    }
                }
                emit(st, json!({"ev": "key", "code": key, "sym": sym, "pressed": pressed}));
            }
            _ => {}
        }
    }
}
impl Dispatch<wl_pointer::WlPointer, ()> for Tw {
    fn event(st: &mut Self, _: &wl_pointer::WlPointer, event: wl_pointer::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            wl_pointer::Event::Enter { surface_x, surface_y, .. } => emit(st, json!({"ev": "ptr_enter", "x": surface_x, "y": surface_y})),
            wl_pointer::Event::Button { button, state, .. } => {
                let pressed = matches!(state, WEnum::Value(wl_pointer::ButtonState::Pressed));
                if pressed {
                    st.clicks += 1;
                }
                emit(st, json!({"ev": "ptr_button", "button": button, "pressed": pressed}));
            }
            wl_pointer::Event::Axis { value, .. } => emit(st, json!({"ev": "ptr_axis", "value": value})),
            _ => {}
        }
    }
}

fn draw(st: &mut Tw, qh: &QueueHandle<Tw>, w: i32, h: i32) -> Result<(), WlrError> {
    let size = (w * h * 4) as usize;
    // SAFETY: memfd_create returns a fresh fd we own on success.
    let raw = unsafe { libc::memfd_create(c"agent-desktop-wlr-test".as_ptr(), libc::MFD_CLOEXEC) };
    if raw < 0 {
        return Err(WlrError("memfd_create failed".into()));
    }
    // SAFETY: raw is a valid, owned fd.
    let fd = unsafe { OwnedFd::from_raw_fd(raw) };
    let mut f = std::fs::File::from(fd.try_clone().map_err(|e| WlrError(e.to_string()))?);
    let px = 0xFF2E7D32u32.to_le_bytes();
    let mut data = Vec::with_capacity(size);
    for _ in 0..(w * h) {
        data.extend_from_slice(&px);
    }
    f.write_all(&data).map_err(|e| WlrError(e.to_string()))?;
    let _ = fd.as_raw_fd();
    let shm = st.shm.clone().ok_or_else(|| WlrError("no wl_shm".into()))?;
    let pool = shm.create_pool(fd.as_fd(), size as i32, qh, ());
    let buf = pool.create_buffer(0, w, h, w * 4, wl_shm::Format::Argb8888, qh, ());
    let surf = st.surface.clone().ok_or_else(|| WlrError("no surface".into()))?;
    surf.attach(Some(&buf), 0, 0);
    surf.damage_buffer(0, 0, w, h);
    surf.commit();
    st.drawn = true;
    Ok(())
}

/// Opens the test window and reports events for `ms` milliseconds.
pub fn run(ms: u64) -> Result<serde_json::Value, WlrError> {
    let conn = Connection::connect_to_env().map_err(|e| WlrError(format!("connect: {e}")))?;
    let (list, mut queue) = registry_queue_init::<Tw>(&conn).map_err(|e| WlrError(format!("registry: {e}")))?;
    let qh = queue.handle();
    let compositor: wl_compositor::WlCompositor = list.bind(&qh, 1..=4, ()).map_err(|e| WlrError(format!("wl_compositor: {e}")))?;
    let shm: wl_shm::WlShm = list.bind(&qh, 1..=1, ()).map_err(|e| WlrError(format!("wl_shm: {e}")))?;
    let wm: xdg_wm_base::XdgWmBase = list.bind(&qh, 1..=3, ()).map_err(|e| WlrError(format!("xdg_wm_base: {e}")))?;
    let _seat: wl_seat::WlSeat = list.bind(&qh, 1..=7, ()).map_err(|e| WlrError(format!("wl_seat: {e}")))?;
    let mut st = Tw {
        surface: None, shm: Some(shm), configured: false, drawn: false, activated: false, keymap: HashMap::new(),
        typed: String::new(), keys: 0, clicks: 0, kb: None, ptr: None, log: Vec::new(),
    };
    let surface = compositor.create_surface(&qh, ());
    st.surface = Some(surface.clone());
    let xs = wm.get_xdg_surface(&surface, &qh, ());
    let top = xs.get_toplevel(&qh, ());
    top.set_title("agent-desktop-wlr test window".into());
    top.set_app_id("agent-desktop-wlr-test".into());
    surface.commit();
    emit(&mut st, json!({"ev": "window_created", "app_id": "agent-desktop-wlr-test"}));
    let deadline = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < deadline {
        queue.dispatch_pending(&mut st).map_err(|e| WlrError(e.to_string()))?;
        if st.configured && !st.drawn {
            draw(&mut st, &qh, 320, 200)?;
        }
        conn.flush().map_err(|e| WlrError(e.to_string()))?;
        if let Some(guard) = queue.prepare_read() {
            let mut p = libc::pollfd { fd: guard.connection_fd().as_raw_fd(), events: libc::POLLIN, revents: 0 };
            // SAFETY: p is a valid pollfd for one descriptor.
            let n = unsafe { libc::poll(&mut p, 1, 100) };
            if n > 0 {
                guard.read().map_err(|e| WlrError(e.to_string()))?;
            }
        }
    }
    Ok(json!({"typed": st.typed, "keys_pressed": st.keys, "clicks": st.clicks, "activated": st.activated}))
}
