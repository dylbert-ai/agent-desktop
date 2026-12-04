//! Kernel-level input fallback via /dev/uinput (US layout). Used when the
//! compositor does not route virtual-keyboard events to the focused window.
use crate::WlrError;
use std::fs::OpenOptions;
use std::io::Write;
use std::os::fd::AsRawFd;

const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;
const EV_REL: u16 = 2;
const EV_ABS: u16 = 3;

fn keycode(name: &str) -> Option<(u16, bool)> {
    // returns (code, needs_shift)
    let lower = "abcdefghijklmnopqrstuvwxyz";
    let rows: [(&str, [u16; 26]); 1] = [(
        lower,
        [30, 48, 46, 32, 18, 33, 34, 35, 23, 36, 37, 38, 50, 49, 24, 25, 16, 19, 31, 20, 22, 47, 17, 45, 21, 44],
    )];
    if name.chars().count() == 1 {
        let c = name.chars().next()?;
        if let Some(p) = lower.find(c.to_ascii_lowercase()) {
            if c.is_ascii_alphabetic() {
                return Some((rows[0].1[p], c.is_ascii_uppercase()));
            }
        }
        let digits = "1234567890";
        if let Some(p) = digits.find(c) {
            return Some((2 + p as u16, false));
        }
        let shifted_digits = "!@#$%^&*()";
        if let Some(p) = shifted_digits.find(c) {
            return Some((2 + p as u16, true));
        }
        let plain = [('-', 12), ('=', 13), ('[', 26), (']', 27), (';', 39), ('\'', 40), ('`', 41), ('\\', 43), (',', 51), ('.', 52), ('/', 53), (' ', 57), ('\n', 28), ('\t', 15)];
        if let Some((_, k)) = plain.iter().find(|(ch, _)| *ch == c) {
            return Some((*k, false));
        }
        let sh = [('_', 12), ('+', 13), ('{', 26), ('}', 27), (':', 39), ('"', 40), ('~', 41), ('|', 43), ('<', 51), ('>', 52), ('?', 53)];
        if let Some((_, k)) = sh.iter().find(|(ch, _)| *ch == c) {
            return Some((*k, true));
        }
        return None;
    }
    let n = name.to_lowercase();
    let k = match n.as_str() {
        "return" | "enter" => 28,
        "tab" => 15,
        "escape" | "esc" => 1,
        "backspace" => 14,
        "space" => 57,
        "up" => 103,
        "down" => 108,
        "left" => 105,
        "right" => 106,
        "home" => 102,
        "end" => 107,
        "pageup" => 104,
        "pagedown" => 109,
        "delete" => 111,
        f if f.starts_with('f') && f[1..].parse::<u16>().is_ok() => {
            let i: u16 = f[1..].parse().ok()?;
            match i {
                1..=10 => 58 + i,
                11 => 87,
                12 => 88,
                _ => return None,
            }
        }
        _ => return None,
    };
    Some((k, false))
}

fn modcode(name: &str) -> Option<u16> {
    match name.to_lowercase().as_str() {
        "ctrl" | "control" => Some(29),
        "shift" => Some(42),
        "alt" => Some(56),
        "super" | "meta" | "logo" | "win" => Some(125),
        _ => None,
    }
}

pub struct Uinput {
    f: std::fs::File,
    w: i32,
    h: i32,
}

fn io<T>(r: std::io::Result<T>, what: &str) -> Result<T, WlrError> {
    r.map_err(|e| WlrError(format!("uinput {what}: {e}")))
}

impl Uinput {
    pub fn open(w: i32, h: i32) -> Result<Self, WlrError> {
        let f = io(OpenOptions::new().read(true).write(true).open("/dev/uinput"), "open /dev/uinput")?;
        let fd = f.as_raw_fd();
        let ctl = |req: u64, arg: i32| -> Result<(), WlrError> {
            // SAFETY: plain integer-argument ioctl on a valid fd.
            let r = unsafe { libc::ioctl(fd, req as _, arg) };
            if r < 0 {
                Err(WlrError(format!("uinput ioctl {req:#x}: {}", std::io::Error::last_os_error())))
            } else {
                Ok(())
            }
        };
        ctl(0x40045564, EV_KEY as i32)?;
        ctl(0x40045564, EV_REL as i32)?;
        ctl(0x40045564, EV_ABS as i32)?;
        for k in 1..=255 {
            ctl(0x40045565, k)?;
        }
        for k in 0x110..=0x112 {
            ctl(0x40045565, k)?;
        }
        ctl(0x40045567, 0)?;
        ctl(0x40045567, 1)?;
        ctl(0x40045566, 8)?; // REL_WHEEL
        // legacy uinput_user_dev: name[80], id(4*u16), ff_max u32, absmax/min/fuzz/flat [64] i32
        let mut buf = vec![0u8; 80 + 8 + 4 + 4 * 64 * 4];
        let name = b"agent-desktop-wlr";
        buf[..name.len()].copy_from_slice(name);
        buf[80..82].copy_from_slice(&3u16.to_le_bytes()); // BUS_USB
        buf[82..84].copy_from_slice(&0x1234u16.to_le_bytes());
        buf[84..86].copy_from_slice(&0x5678u16.to_le_bytes());
        buf[86..88].copy_from_slice(&1u16.to_le_bytes());
        let absmax = 92;
        buf[absmax..absmax + 4].copy_from_slice(&(w - 1).max(1).to_le_bytes());
        buf[absmax + 4..absmax + 8].copy_from_slice(&(h - 1).max(1).to_le_bytes());
        let mut me = Self { f, w, h };
        io(me.f.write_all(&buf), "write dev")?;
        ctl(0x5501, 0)?;
        std::thread::sleep(std::time::Duration::from_millis(600)); // let the compositor see the new device
        Ok(me)
    }

    fn ev(&mut self, t: u16, c: u16, v: i32) -> Result<(), WlrError> {
        let mut b = [0u8; 24];
        b[16..18].copy_from_slice(&t.to_le_bytes());
        b[18..20].copy_from_slice(&c.to_le_bytes());
        b[20..24].copy_from_slice(&v.to_le_bytes());
        io(self.f.write_all(&b), "write event")
    }
    fn syn(&mut self) -> Result<(), WlrError> {
        self.ev(EV_SYN, 0, 0)
    }
    fn key(&mut self, code: u16, down: bool) -> Result<(), WlrError> {
        self.ev(EV_KEY, code, down as i32)?;
        self.syn()?;
        std::thread::sleep(std::time::Duration::from_millis(8));
        Ok(())
    }

    pub fn type_text(&mut self, text: &str) -> Result<usize, WlrError> {
        let mut n = 0;
        for c in text.chars() {
            let (code, shift) = keycode(&c.to_string()).ok_or_else(|| WlrError(format!("uinput: no key for {c:?}")))?;
            if shift {
                self.key(42, true)?;
            }
            self.key(code, true)?;
            self.key(code, false)?;
            if shift {
                self.key(42, false)?;
            }
            n += 1;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
        Ok(n)
    }

    pub fn press(&mut self, spec: &str) -> Result<(), WlrError> {
        let parts: Vec<&str> = spec.split('+').collect();
        let (key, mods) = parts.split_last().ok_or_else(|| WlrError("empty combo".into()))?;
        let mut codes = vec![];
        for m in mods {
            codes.push(modcode(m).ok_or_else(|| WlrError(format!("unknown modifier {m}")))?);
        }
        let (k, shift) = keycode(key).ok_or_else(|| WlrError(format!("uinput: unknown key {key}")))?;
        if shift && !codes.contains(&42) {
            codes.push(42);
        }
        for c in &codes {
            self.key(*c, true)?;
        }
        self.key(k, true)?;
        self.key(k, false)?;
        for c in codes.iter().rev() {
            self.key(*c, false)?;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
        Ok(())
    }

    pub fn click(&mut self, x: i32, y: i32, button: &str) -> Result<(), WlrError> {
        let b = match button {
            "right" => 0x111,
            "middle" => 0x112,
            _ => 0x110,
        };
        self.ev(EV_ABS, 0, x.clamp(0, self.w - 1))?;
        self.ev(EV_ABS, 1, y.clamp(0, self.h - 1))?;
        self.syn()?;
        std::thread::sleep(std::time::Duration::from_millis(80));
        self.key(b, true)?;
        std::thread::sleep(std::time::Duration::from_millis(40));
        self.key(b, false)?;
        std::thread::sleep(std::time::Duration::from_millis(100));
        Ok(())
    }
}

impl Uinput {
    /// Real kernel wheel notches at (x, y): positive scrolls down. Browsers
    /// that ignore a compositor-injected wheel honour a device wheel.
    pub fn scroll(&mut self, x: i32, y: i32, steps: i32) -> Result<(), WlrError> {
        self.ev(EV_ABS, 0, x.clamp(0, self.w - 1))?;
        self.ev(EV_ABS, 1, y.clamp(0, self.h - 1))?;
        self.syn()?;
        std::thread::sleep(std::time::Duration::from_millis(150));
        let dir = -steps.signum(); // REL_WHEEL: +1 is up
        for _ in 0..steps.unsigned_abs() {
            self.ev(EV_REL, 8, dir)?;
            self.syn()?;
            std::thread::sleep(std::time::Duration::from_millis(60));
        }
        std::thread::sleep(std::time::Duration::from_millis(400));
        Ok(())
    }
}

impl Drop for Uinput {
    fn drop(&mut self) {
        // SAFETY: valid fd, no argument.
        unsafe { libc::ioctl(self.f.as_raw_fd(), 0x5502 as _, 0) };
    }
}
