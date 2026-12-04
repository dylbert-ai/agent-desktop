//! Window focus and screen capture on wlroots-style compositors (labwc, sway,
//! river). Windows keep their accessibility identity; the compositor's
//! foreign-toplevel list is matched to them by title and app id.
use std::process::Command;

use agent_desktop_core::{
    ProcessId, WindowFilter, WindowState,
    AdapterError, Deadline, DeliverySemantics, ErrorCode, ImageBuffer, ImageFormat,
    ScreenshotTarget, WindowInfo,
};
use agent_desktop_wlroots::{Session, Toplevel};
use serde_json::json;

/// Whether an accessibility app name and a compositor app id name one app.
/// `gnome-terminal-server` and `org.gnome.Terminal` share only the id's last
/// dotted segment, so that counts too.
fn same_app(app: &str, app_id: &str) -> bool {
    let (a, id) = (norm(app), norm(app_id));
    if a.is_empty() || id.is_empty() {
        return false;
    }
    if id.contains(&a) || a.contains(&id) {
        return true;
    }
    let last = norm(app_id.rsplit('.').next().unwrap_or(""));
    last.len() >= 4 && a.contains(&last)
}

fn norm(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .collect::<String>()
        .to_lowercase()
}

/// The one toplevel that is this accessibility window, or why none is.
pub(crate) fn match_toplevel(window: &WindowInfo, tops: &[Toplevel]) -> Result<usize, String> {
    let live: Vec<&Toplevel> = tops.iter().filter(|t| !t.closed).collect();
    // A `wl-<index>` id names its compositor window outright.
    if let Some(n) = window.id.strip_prefix("wl-").and_then(|n| n.parse::<usize>().ok()) {
        if let Some(t) = live.iter().find(|t| t.index == n && t.title == window.title) {
            return Ok(t.index);
        }
    }
    let by_title: Vec<&Toplevel> = live
        .iter()
        .copied()
        .filter(|t| !window.title.is_empty() && t.title == window.title)
        .collect();
    let narrow = |set: Vec<&Toplevel>| -> Vec<usize> {
        let with_app: Vec<usize> = set
            .iter()
            .filter(|t| same_app(&window.app, &t.app_id))
            .map(|t| t.index)
            .collect();
        if with_app.is_empty() {
            set.iter().map(|t| t.index).collect()
        } else {
            with_app
        }
    };
    let hits = if by_title.is_empty() {
        let by_app: Vec<&Toplevel> = live
            .iter()
            .copied()
            .filter(|t| same_app(&window.app, &t.app_id))
            .collect();
        by_app.iter().map(|t| t.index).collect()
    } else {
        narrow(by_title)
    };
    match hits.as_slice() {
        [one] => Ok(*one),
        [] => Err(format!(
            "no compositor window matches '{}' ({}); open: {}",
            window.title,
            window.app,
            live.iter().map(|t| format!("{}:{}", t.app_id, t.title)).collect::<Vec<_>>().join(" | ")
        )),
        _ => tie_break(window, &live, &hits)
            .ok_or_else(|| format!("{} compositor windows match '{}'", hits.len(), window.title)),
    }
}

static PEERS: std::sync::Mutex<Vec<WindowInfo>> = std::sync::Mutex::new(Vec::new());

/// Remember the accessibility windows of this run, so same-title windows can
/// be paired with compositor windows by creation order.
pub(crate) fn note_peers(known: &[WindowInfo]) {
    if let Ok(mut p) = PEERS.lock() {
        *p = known.to_vec();
    }
}

fn id_number(id: &str) -> u64 {
    id.rsplit('-').next().and_then(|n| n.parse().ok()).unwrap_or(u64::MAX)
}

/// Pair by creation order: the accessibility object numbers and the
/// compositor indexes both grow as windows open.
fn by_creation_order(window: &WindowInfo, hits: &[usize]) -> Option<usize> {
    let peers = PEERS.lock().ok()?;
    let mut same: Vec<&WindowInfo> = peers
        .iter()
        .filter(|w| w.title == window.title && w.app == window.app)
        .collect();
    same.sort_by_key(|w| id_number(&w.id));
    let pos = same.iter().position(|w| w.id == window.id)?;
    let mut sorted = hits.to_vec();
    sorted.sort_unstable();
    (same.len() == sorted.len()).then(|| sorted[pos])
}

/// Several compositor windows share a title and app (two terminals): tell
/// them apart by whether the accessibility bounds fill the screen (a
/// maximized window) and, failing that, by who has focus.
fn tie_break(window: &WindowInfo, live: &[&Toplevel], hits: &[usize]) -> Option<usize> {
    if let Some(i) = by_creation_order(window, hits) {
        return Some(i);
    }
    let mut set: Vec<&Toplevel> = live.iter().copied().filter(|t| hits.contains(&t.index)).collect();
    if let Some(b) = window.bounds.as_ref().filter(|b| b.width > 0.0) {
        let big = b.width >= 1000.0;
        let by_size: Vec<&Toplevel> = set.iter().copied().filter(|t| (t.maximized || t.fullscreen) == big).collect();
        if by_size.len() == 1 {
            return Some(by_size[0].index);
        }
        if !by_size.is_empty() {
            set = by_size;
        }
    }
    let by_focus: Vec<&Toplevel> = set.iter().copied().filter(|t| t.activated == window.state.is_focused).collect();
    match by_focus.as_slice() {
        [one] => Some(one.index),
        _ => None,
    }
}

/// The accessibility window whose compositor window is the activated one.
/// Same-title windows are told apart by `match_toplevel`.
pub(crate) fn focused_known(known: &[WindowInfo]) -> Option<WindowInfo> {
    let mut session = Session::connect().ok()?;
    let tops = session.toplevels().ok()?;
    known.iter().find_map(|w| {
        let i = match_toplevel(w, &tops).ok()?;
        tops.iter().find(|t| t.index == i && t.activated)?;
        let mut out = w.clone();
        out.state.is_focused = true;
        Some(out)
    })
}

/// Compositor windows the accessibility tree does not show (apps without
/// AT-SPI, such as foot), as listable windows with id `wl-<index>`.
pub(crate) fn extra_windows(existing: &[WindowInfo], filter: &WindowFilter) -> Vec<WindowInfo> {
    let Ok(mut session) = Session::connect() else { return Vec::new() };
    let Ok(tops) = session.toplevels() else { return Vec::new() };
    extras_from(existing, filter, &tops)
}

pub(crate) fn extras_from(existing: &[WindowInfo], filter: &WindowFilter, tops: &[Toplevel]) -> Vec<WindowInfo> {
    let claimed: Vec<usize> = existing.iter().filter_map(|w| match_toplevel(w, tops).ok()).collect();
    let query = filter.app.as_deref().map(norm);
    tops.iter()
        .filter(|t| !t.closed && !claimed.contains(&t.index))
        .filter(|t| query.as_ref().is_none_or(|q| !q.is_empty() && (norm(&t.app_id).contains(q) || norm(&t.title).contains(q))))
        .filter(|t| !filter.focused_only || t.activated)
        .map(|t| WindowInfo {
            id: format!("wl-{}", t.index),
            title: t.title.clone(),
            app: t.app_id.clone(),
            pid: ProcessId::new(0),
            process_instance: None,
            bounds: None,
            state: WindowState {
                is_focused: t.activated,
                accessible: false,
                minimized: Some(t.minimized),
                visible: Some(!t.minimized),
            },
        })
        .collect()
}

/// A `wl-<index>` window is still the same compositor window.
pub(crate) fn resolve_extra(win: &WindowInfo) -> Result<WindowInfo, AdapterError> {
    let mut session = Session::connect().map_err(|e| failure(e.to_string(), false))?;
    let tops = session.toplevels().map_err(|e| failure(e.to_string(), false))?;
    let index = match_toplevel(win, &tops).map_err(|m| failure(m, false))?;
    if win.id != format!("wl-{index}") {
        return Err(failure(format!("window {} moved to wl-{index}", win.id), false));
    }
    let mut out = win.clone();
    out.state.is_focused = tops.iter().any(|t| t.index == index && t.activated);
    Ok(out)
}

/// Space the top bar reserves above a maximized window. Not discoverable
/// through foreign-toplevel; AD_WLR_TOP_OFFSET overrides the default of 26,
/// which is the quickshell bar on Dylan's tablet (1024x768 layout, maximized
/// windows report 1024x742).
fn top_offset() -> f64 {
    std::env::var("AD_WLR_TOP_OFFSET").ok().and_then(|v| v.parse().ok()).unwrap_or(26.0)
}

/// Layout origin of the activated compositor window. The foreign-toplevel
/// protocol gives no geometry, so only a fullscreen window (origin 0,0) or a
/// maximized one (origin 0 plus the top bar offset) can be placed; a floating
/// window is first maximized, since
/// the compositor will not say where it sits. Call this before reading any
/// element bounds: the window re-lays out when maximized.
pub(crate) fn prepare_activated() -> Result<(f64, f64), String> {
    let mut session = Session::connect().map_err(|e| e.to_string())?;
    let tops = session.toplevels().map_err(|e| e.to_string())?;
    let top = tops.iter().find(|t| t.activated && !t.closed).ok_or("no compositor window is activated")?.clone();
    if !top.fullscreen && !top.maximized {
        session.set_maximized(&top.index.to_string(), true).map_err(|e| e.to_string())?;
    }
    let mut session = Session::connect().map_err(|e| e.to_string())?;
    let tops = session.toplevels().map_err(|e| e.to_string())?;
    let top = tops.iter().find(|t| t.index == top.index || t.activated).ok_or("window vanished")?;
    origin_of(top, top_offset())
}

pub(crate) fn origin_of(top: &Toplevel, top_offset: f64) -> Result<(f64, f64), String> {
    if top.fullscreen {
        Ok((0.0, 0.0))
    } else if top.maximized {
        Ok((0.0, top_offset))
    } else {
        Err(format!(
            "the compositor does not report where '{}' sits (it is neither maximized nor fullscreen), so an element position cannot be mapped to the screen; maximize it or use mouse-click with coordinates",
            top.title
        ))
    }
}

fn failure(message: String, started: bool) -> AdapterError {
    AdapterError::new(ErrorCode::ActionNotSupported, message)
        .with_details(json!({"cause": "wlroots_session", "physical_delivery_started": started}))
        .with_disposition(if started {
            DeliverySemantics::uncertain()
        } else {
            DeliverySemantics::not_delivered()
        })
}

pub(crate) fn focus(window: &WindowInfo) -> Result<DeliverySemantics, AdapterError> {
    let mut session = Session::connect().map_err(|e| failure(e.to_string(), false))?;
    let tops = session.toplevels().map_err(|e| failure(e.to_string(), false))?;
    let index = match_toplevel(window, &tops).map_err(|m| failure(m, false))?;
    session
        .focus(&index.to_string(), true)
        .map_err(|e| failure(e.to_string(), true))?;
    Ok(DeliverySemantics::delivered_unverified())
}

/// The title of the compositor's activated window, when it has one.
pub(crate) fn activated_title() -> Option<String> {
    let mut session = Session::connect().ok()?;
    let tops = session.toplevels().ok()?;
    tops.into_iter().find(|t| t.activated).map(|t| t.title)
}

fn png_size(data: &[u8]) -> Option<(u32, u32)> {
    if data.len() < 24 || &data[..8] != b"\x89PNG\r\n\x1a\n" {
        return None;
    }
    let w = u32::from_be_bytes(data[16..20].try_into().ok()?);
    let h = u32::from_be_bytes(data[20..24].try_into().ok()?);
    Some((w, h))
}

/// Captures the screen with grim, which speaks wlr-screencopy.
pub(crate) fn capture(target: &ScreenshotTarget, _deadline: Deadline) -> Result<ImageBuffer, AdapterError> {
    let mut command = Command::new("grim");
    if let ScreenshotTarget::ExactWindow(window) = target {
        let mut session = Session::connect().map_err(|e| failure(e.to_string(), false))?;
        let tops = session.toplevels().map_err(|e| failure(e.to_string(), false))?;
        let i = match_toplevel(window, &tops).map_err(|m| failure(m, false))?;
        let mut top = tops.iter().find(|t| t.index == i).ok_or_else(|| failure("window vanished".into(), false))?.clone();
        if !top.fullscreen && !top.maximized {
            // The compositor will not say where a floating window sits, so
            // maximize it first (the same step element actions take).
            session.set_maximized(&top.index.to_string(), true).map_err(|e| failure(e.to_string(), false))?;
            let mut again = Session::connect().map_err(|e| failure(e.to_string(), false))?;
            let tops = again.toplevels().map_err(|e| failure(e.to_string(), false))?;
            top = tops.iter().find(|t| t.index == i).ok_or_else(|| failure("window vanished".into(), false))?.clone();
            session = again;
        }
        let top = &top;
        let offset = top_offset();
        let (ox, oy) = origin_of(top, offset).map_err(|m| failure(m, false))?;
        let (x0, y0, w, h) = session.layout_extent().map_err(|e| failure(e.to_string(), false))?;
        let (x, y) = (x0 + ox as i32, y0 + oy as i32);
        let (mut cw, mut ch) = (w - ox as i32, h - oy as i32);
        if let Some(b) = &window.bounds {
            // The window's own reported size wins when it is smaller than the
            // free area (an on-screen keyboard shrinks a maximized window).
            if b.width >= 1.0 && b.height >= 1.0 {
                cw = cw.min(b.width.round() as i32);
                ch = ch.min(b.height.round() as i32);
            }
        }
        command.arg("-g").arg(format!("{x},{y} {cw}x{ch}"));
    }
    let index = match target {
        ScreenshotTarget::Screen(i) | ScreenshotTarget::Display { index: i, .. } => Some(*i),
        _ => None,
    };
    if let Some(i) = index {
        let session = Session::connect().map_err(|e| failure(e.to_string(), false))?;
        let outs = session.outputs();
        let name = outs
            .get(i)
            .map(|o| o.0.clone())
            .filter(|n| !n.is_empty())
            .ok_or_else(|| failure(format!("no output at index {i}"), false))?;
        command.arg("-o").arg(name);
    }
    let out = command
        .arg("-")
        .output()
        .map_err(|e| failure(format!("grim is not runnable ({e}); install grim for screenshots"), false))?;
    if !out.status.success() {
        return Err(failure(
            format!("grim failed: {}", String::from_utf8_lossy(&out.stderr).trim()),
            false,
        ));
    }
    let (width, height) = png_size(&out.stdout)
        .ok_or_else(|| failure("grim returned data that is not a PNG".into(), false))?;
    Ok(ImageBuffer {
        data: out.stdout,
        format: ImageFormat::Png,
        width,
        height,
        scale_factor: 1.0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_desktop_core::WindowState;

    fn top(index: usize, app_id: &str, title: &str) -> Toplevel {
        Toplevel {
            index,
            title: title.into(),
            app_id: app_id.into(),
            activated: false,
            minimized: false,
            maximized: false,
            fullscreen: false,
            closed: false,
        }
    }

    fn win(app: &str, title: &str) -> WindowInfo {
        WindowInfo {
            id: "w".into(),
            title: title.into(),
            app: app.into(),
            pid: 1.into(),
            process_instance: None,
            bounds: None,
            state: WindowState::default(),
        }
    }

    #[test]
    fn matches_by_title_then_app() {
        let tops = [top(0, "org.gnome.Terminal", "tablet: ~"), top(1, "firefox", "Docs")];
        assert_eq!(match_toplevel(&win("gnome-terminal", "tablet: ~"), &tops), Ok(0));
        assert_eq!(match_toplevel(&win("Firefox", "other"), &tops), Ok(1));
        assert!(match_toplevel(&win("zzz", "none"), &tops).is_err());
    }

    #[test]
    fn same_title_is_split_by_app() {
        let tops = [top(0, "foot", "shell"), top(1, "org.gnome.Terminal", "shell")];
        assert_eq!(match_toplevel(&win("foot", "shell"), &tops), Ok(0));
        assert!(match_toplevel(&win("unknown", "shell"), &tops).is_err());
    }

    #[test]
    fn same_title_same_app_is_split_by_size() {
        let mut a = top(4, "org.gnome.Terminal", "t");
        a.maximized = true;
        let b = top(5, "org.gnome.Terminal", "t");
        let tops = [a, b];
        let mut small = win("gnome-terminal", "t");
        small.bounds = Some(agent_desktop_core::Rect { x: 0.0, y: 0.0, width: 556.0, height: 329.0 });
        assert_eq!(match_toplevel(&small, &tops), Ok(5));
        let mut big = small.clone();
        big.bounds = Some(agent_desktop_core::Rect { x: 0.0, y: 0.0, width: 1024.0, height: 742.0 });
        assert_eq!(match_toplevel(&big, &tops), Ok(4));
        assert!(match_toplevel(&win("gnome-terminal", "t"), &tops).is_err());
    }

    #[test]
    fn lists_unclaimed_toplevels() {
        let tops = vec![top(0, "foot", "~"), top(1, "org.gnome.Nautilus", "Files")];
        let known = vec![win("Nautilus", "Files")];
        let f = WindowFilter { focused_only: false, app: None };
        let ex = extras_from(&known, &f, &tops);
        assert_eq!(ex.len(), 1);
        assert_eq!(ex[0].app, "foot");
        let q = WindowFilter { focused_only: false, app: Some("foot".into()) };
        assert_eq!(extras_from(&[], &q, &tops).len(), 1);
    }

    #[test]
    fn origin_needs_maximized_or_fullscreen() {
        let mut t = top(0, "foot", "~");
        assert!(origin_of(&t, 0.0).is_err());
        t.maximized = true;
        assert_eq!(origin_of(&t, 26.0), Ok((0.0, 26.0)));
        t.fullscreen = true;
        assert_eq!(origin_of(&t, 26.0), Ok((0.0, 0.0)));
    }

    #[test]
    fn reads_png_size() {
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.extend_from_slice(&[0, 0, 0, 13]);
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&1024u32.to_be_bytes());
        png.extend_from_slice(&768u32.to_be_bytes());
        assert_eq!(png_size(&png), Some((1024, 768)));
        assert_eq!(png_size(b"nope"), None);
    }
}
