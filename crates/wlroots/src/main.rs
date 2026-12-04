use agent_desktop_wlroots::{Session, Toplevel, WlrError};
use serde_json::{json, Value};
use std::process::Command;

fn tl_json(t: &Toplevel) -> Value {
    json!({"index": t.index, "title": t.title, "app_id": t.app_id, "focused": t.activated,
           "minimized": t.minimized, "maximized": t.maximized, "fullscreen": t.fullscreen})
}

fn usage() -> WlrError {
    WlrError("usage: agent-desktop-wlr <probe|testwin [MS]|act Q TEXT [--click]|diag Q [--click]|utype TEXT|ukey COMBO|uclick X Y|uscroll X Y N|power [on|off]|globals|list|focus Q [--click]|close Q|max Q|unmax Q|type TEXT|key COMBO|click X Y [left|right|middle] [--double]|move X Y|scroll N|screenshot PATH [X,Y WxH]>".into())
}

fn num(s: Option<&String>) -> Result<i32, WlrError> {
    s.and_then(|v| v.parse().ok()).ok_or_else(usage)
}

fn run(args: &[String]) -> Result<Value, WlrError> {
    let cmd = args.first().ok_or_else(usage)?;
    if cmd == "screenshot" {
        let path = args.get(1).ok_or_else(usage)?;
        let mut c = Command::new("grim");
        if let (Some(pos), Some(size)) = (args.get(2), args.get(3)) {
            c.arg("-g").arg(format!("{pos} {size}"));
        }
        let out = c.arg(path).output().map_err(|e| WlrError(format!("grim not runnable: {e}")))?;
        if !out.status.success() {
            return Err(WlrError(format!("grim failed: {}", String::from_utf8_lossy(&out.stderr).trim())));
        }
        return Ok(json!({"path": path}));
    }
    if cmd == "testwin" {
        let ms = args.get(1).and_then(|v| v.parse().ok()).unwrap_or(20000);
        return agent_desktop_wlroots::testwin::run(ms).map(|v| json!({"summary": v}));
    }
    if cmd.starts_with('u') && ["utype", "ukey", "uclick", "uscroll"].contains(&cmd.as_str()) {
        // size from the compositor when reachable, else 1024x768
        let (w, h) = Session::connect().ok().and_then(|s| s.layout_size()).unwrap_or((1024, 768));
        let mut u = agent_desktop_wlroots::uinput::Uinput::open(w, h)?;
        return match cmd.as_str() {
            "utype" => Ok(json!({"typed": u.type_text(args.get(1).ok_or_else(usage)?)?})),
            "uscroll" => {
                u.scroll(num(args.get(1))?, num(args.get(2))?, num(args.get(3))?)?;
                Ok(json!({"scrolled": [args[1], args[2], args[3]]}))
            }
            "ukey" => {
                u.press(args.get(1).ok_or_else(usage)?)?;
                Ok(json!({"pressed": args[1]}))
            }
            _ => {
                u.click(num(args.get(1))?, num(args.get(2))?, args.get(3).map(String::as_str).unwrap_or("left"))?;
                Ok(json!({"clicked": [args[1], args[2]]}))
            }
        };
    }
    let mut s = Session::connect()?;
    match cmd.as_str() {
        "probe" => {
            let want = ["zwlr_foreign_toplevel_manager_v1", "zwp_virtual_keyboard_manager_v1", "zwlr_virtual_pointer_manager_v1", "zxdg_output_manager_v1", "zwlr_screencopy_manager_v1"];
            let have: Vec<Value> = want
                .iter()
                .map(|w| json!({"interface": w, "version": s.globals().iter().find(|g| g.0 == *w).map(|g| g.1)}))
                .collect();
            let outs: Vec<Value> = s.outputs().iter().map(|o| json!({"name": o.0, "x": o.1, "y": o.2, "w": o.3, "h": o.4})).collect();
            Ok(json!({"protocols": have, "outputs": outs}))
        }
        "power" => {
            let set = match args.get(1).map(String::as_str) {
                Some("on") => Some(true),
                Some("off") => Some(false),
                _ => None,
            };
            Ok(json!({"power": s.power(set)?}))
        }
        "globals" => Ok(json!({"globals": s.globals().iter().map(|g| format!("{} v{}", g.0, g.1)).collect::<Vec<_>>()})),
        "list" => Ok(json!({"windows": s.toplevels()?.iter().map(tl_json).collect::<Vec<_>>()})),
        "focus" => Ok(json!({"window": tl_json(&s.focus(args.get(1).ok_or_else(usage)?, args.iter().any(|a| a == "--click"))?)})),
        "unmax" | "max" => {
            let on = cmd == "max";
            Ok(json!({"window": tl_json(&s.set_maximized(args.get(1).ok_or_else(usage)?, on)?)}))
        }
        "act" => {
            // focus + type in ONE process so a virtual keyboard stays alive
            let click = args.iter().any(|a| a == "--click");
            let w = s.focus(args.get(1).ok_or_else(usage)?, click)?;
            let n = s.type_text(args.get(2).ok_or_else(usage)?, 4)?;
            Ok(json!({"window": tl_json(&w), "typed": n}))
        }
        "diag" => {
            let (log, ok) = s.focus_diag(args.get(1).ok_or_else(usage)?, args.iter().any(|a| a == "--click"))?;
            Ok(json!({"activated": ok, "log": log}))
        }
        "close" => Ok(json!({"closed": tl_json(&s.close_window(args.get(1).ok_or_else(usage)?)?)})),
        "type" => Ok(json!({"typed": s.type_text(args.get(1).ok_or_else(usage)?, 4)?})),
        "key" => {
            s.key(args.get(1).ok_or_else(usage)?)?;
            Ok(json!({"pressed": args[1]}))
        }
        "move" => {
            s.move_to(num(args.get(1))?, num(args.get(2))?)?;
            Ok(json!({"ok": true}))
        }
        "click" => {
            let double = args.iter().any(|a| a == "--double");
            let button = args.get(3).filter(|a| !a.starts_with("--")).map(String::as_str).unwrap_or("left");
            s.click(num(args.get(1))?, num(args.get(2))?, button, if double { 2 } else { 1 })?;
            Ok(json!({"clicked": [args[1], args[2]], "button": button, "double": double}))
        }
        "hold-pointer" => {
            s.hold_pointer(args.get(1).and_then(|v| v.parse().ok()).unwrap_or(3000))?;
            Ok(json!({"ok": true}))
        }
        "scroll" => {
            s.scroll(num(args.get(1))?)?;
            Ok(json!({"ok": true}))
        }
        _ => Err(usage()),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(v) => println!("{}", json!({"ok": true, "data": v})),
        Err(e) => {
            println!("{}", json!({"ok": false, "error": e.to_string()}));
            std::process::exit(1);
        }
    }
}
