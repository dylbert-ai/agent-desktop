//! Routes physical input to a wlroots-style compositor (labwc, sway, river)
//! through its virtual keyboard and pointer protocols. GNOME/Mutter does not
//! offer these, so the existing RemoteDesktop path stays in charge there.
use std::sync::OnceLock;

use agent_desktop_core::{AdapterError, DeliverySemantics, MouseButton, MouseEvent, MouseEventKind};
use agent_desktop_wlroots::{Session, WlrError};
use serde_json::json;

use super::keyboard::keysym_step::KeysymStep;

/// True when the Wayland compositor offers the wlroots input protocols.
pub(crate) fn active() -> bool {
    static ACTIVE: OnceLock<bool> = OnceLock::new();
    *ACTIVE.get_or_init(|| {
        Session::connect().is_ok_and(|s| {
            [
                "zwlr_foreign_toplevel_manager_v1",
                "zwp_virtual_keyboard_manager_v1",
                "zwlr_virtual_pointer_manager_v1",
            ]
            .iter()
            .all(|want| s.globals().iter().any(|g| g.0 == *want))
        })
    })
}

fn fail(error: &WlrError, started: bool) -> AdapterError {
    let disposition = if started {
        DeliverySemantics::uncertain()
    } else {
        DeliverySemantics::not_delivered()
    };
    AdapterError::internal(format!("wlroots input failed: {error}"))
        .with_details(json!({"cause": "wlroots_session", "physical_delivery_started": started}))
        .with_disposition(disposition)
}

pub(crate) fn send_keysyms(chunks: &[Vec<KeysymStep>]) -> Result<u32, AdapterError> {
    let mut session = Session::connect().map_err(|e| fail(&e, false))?;
    let mut delivered = 0u32;
    for chunk in chunks.iter().filter(|c| !c.is_empty()) {
        let steps: Vec<(u32, bool)> = chunk.iter().map(|s| (s.keysym, s.down)).collect();
        let n = session.send_keysyms(&steps).map_err(|e| fail(&e, delivered > 0))?;
        delivered += n as u32;
    }
    Ok(delivered)
}

pub(crate) fn mouse_event(event: &MouseEvent) -> Result<u32, AdapterError> {
    let mut session = Session::connect().map_err(|e| fail(&e, false))?;
    let (x, y) = (event.point.x.round() as i32, event.point.y.round() as i32);
    let button = match event.button {
        MouseButton::Left => "left",
        MouseButton::Right => "right",
        MouseButton::Middle => "middle",
    };
    let result = match &event.kind {
        MouseEventKind::Move => session.move_to(x, y).map(|()| 1),
        MouseEventKind::Click { count } => session
            .click(x, y, button, (*count).clamp(1, 3))
            .map(|()| *count),
        MouseEventKind::Wheel { delta_y, .. } => session
            .move_to(x, y)
            .map(|()| std::thread::sleep(std::time::Duration::from_millis(120)))
            .and_then(|()| session.scroll((delta_y / 15.0).round() as i32))
            .map(|()| 1),
        MouseEventKind::Down | MouseEventKind::Up => {
            return Err(AdapterError::not_supported("standalone pointer down/up"));
        }
    };
    result.map_err(|e| fail(&e, false))
}

pub(crate) fn drag(params: &agent_desktop_core::DragParams) -> Result<u32, AdapterError> {
    let mut session = Session::connect().map_err(|e| fail(&e, false))?;
    let at = |p: &agent_desktop_core::Point| (p.x.round() as i32, p.y.round() as i32);
    let ms = params.duration_ms.unwrap_or(400);
    let ticks = (ms / 20).clamp(2, 60) as u32;
    session
        .drag(at(&params.from), at(&params.to), ticks, ms / u64::from(ticks))
        .map_err(|e| fail(&e, true))?;
    Ok(2)
}
