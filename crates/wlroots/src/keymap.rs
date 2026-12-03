//! Builds a throwaway XKB keymap for a given set of keysyms, so any text can
//! be typed without depending on the compositor's layout.

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Sym {
    Char(char),
    Named(&'static str),
    Raw(u32),
}

impl Sym {
    fn xkb_name(&self) -> String {
        match self {
            Sym::Char(c) => format!("U{:04X}", *c as u32),
            Sym::Named(n) => (*n).to_string(),
            Sym::Raw(v) => format!("0x{v:x}"),
        }
    }
}

pub const MODIFIERS: &[(&str, &str, &str)] = &[
    // (alias, keysym, xkb real modifier)
    ("ctrl", "Control_L", "Control"),
    ("control", "Control_L", "Control"),
    ("shift", "Shift_L", "Shift"),
    ("alt", "Alt_L", "Mod1"),
    ("super", "Super_L", "Mod4"),
    ("meta", "Super_L", "Mod4"),
    ("cmd", "Super_L", "Mod4"),
];

/// XKB real-modifier bit for a modifier keysym name.
pub fn modifier_mask(keysym: &str) -> u32 {
    match keysym {
        "Shift_L" => 1,
        "Control_L" => 4,
        "Alt_L" => 8,
        "Super_L" => 64,
        _ => 0,
    }
}

const NAMED: &[(&str, &str)] = &[
    ("return", "Return"), ("enter", "Return"), ("tab", "Tab"), ("escape", "Escape"),
    ("esc", "Escape"), ("backspace", "BackSpace"), ("delete", "Delete"), ("del", "Delete"),
    ("home", "Home"), ("end", "End"), ("left", "Left"), ("right", "Right"), ("up", "Up"),
    ("down", "Down"), ("pageup", "Prior"), ("pagedown", "Next"), ("space", "space"),
    ("insert", "Insert"),
    ("f1", "F1"), ("f2", "F2"), ("f3", "F3"), ("f4", "F4"), ("f5", "F5"), ("f6", "F6"),
    ("f7", "F7"), ("f8", "F8"), ("f9", "F9"), ("f10", "F10"), ("f11", "F11"), ("f12", "F12"),
];

/// A parsed combo such as `ctrl+shift+t` or `Return`.
#[derive(Debug, PartialEq, Eq)]
pub struct Combo {
    pub modifiers: Vec<&'static str>, // keysym names of held modifiers
    pub key: Sym,
}

pub fn parse_combo(spec: &str) -> Result<Combo, String> {
    let parts: Vec<&str> = if spec == "+" { vec!["+"] } else { spec.split('+').collect() };
    let (key_part, mods) = parts.split_last().ok_or("empty key")?;
    let mut modifiers = Vec::new();
    for m in mods {
        let lower = m.to_ascii_lowercase();
        let found = MODIFIERS.iter().find(|(a, _, _)| *a == lower).ok_or_else(|| format!("unknown modifier {m}"))?;
        if !modifiers.contains(&found.1) {
            modifiers.push(found.1);
        }
    }
    let lower = key_part.to_ascii_lowercase();
    let key = if let Some((_, n)) = NAMED.iter().find(|(a, _)| *a == lower) {
        Sym::Named(n)
    } else {
        let mut chars = key_part.chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) => Sym::Char(c),
            _ => return Err(format!("unknown key {key_part}")),
        }
    };
    Ok(Combo { modifiers, key })
}

/// A keymap plus the evdev keycode assigned to each symbol.
pub struct Keymap {
    syms: Vec<Sym>,
}

impl Keymap {
    pub fn new() -> Self {
        Self { syms: Vec::new() }
    }

    /// evdev keycode (xkb keycode minus 8) for a symbol, adding it if new.
    pub fn code(&mut self, sym: Sym) -> u32 {
        let sym = match sym {
            Sym::Char('\n') | Sym::Char('\r') => Sym::Named("Return"),
            Sym::Char('\t') => Sym::Named("Tab"),
            Sym::Char(' ') => Sym::Named("space"),
            other => other,
        };
        if let Some(i) = self.syms.iter().position(|s| *s == sym) {
            return i as u32 + 1;
        }
        self.syms.push(sym);
        self.syms.len() as u32
    }

    pub fn len(&self) -> usize {
        self.syms.len()
    }

    pub fn is_empty(&self) -> bool {
        self.syms.is_empty()
    }

    pub fn to_xkb_text(&self) -> String {
        let mut keycodes = String::new();
        let mut symbols = String::new();
        let mut modmap = String::new();
        for (i, sym) in self.syms.iter().enumerate() {
            let code = i as u32 + 9;
            keycodes.push_str(&format!("    <K{}> = {};\n", i + 1, code));
            let name = sym.xkb_name();
            symbols.push_str(&format!("    key <K{}> {{ [ {} ] }};\n", i + 1, name));
            if let Sym::Named(n) = sym {
                if let Some((_, _, m)) = MODIFIERS.iter().find(|(_, k, _)| k == n) {
                    modmap.push_str(&format!("    modifier_map {} {{ <K{}> }};\n", m, i + 1));
                }
            }
        }
        let max = self.syms.len() as u32 + 9;
        format!(
            "xkb_keymap {{\nxkb_keycodes \"agent\" {{\n    minimum = 8;\n    maximum = {max};\n{keycodes}}};\n\
xkb_types \"agent\" {{ include \"complete\" }};\n\
xkb_compat \"agent\" {{ include \"complete\" }};\n\
xkb_symbols \"agent\" {{\n{symbols}{modmap}}};\n}};\n"
        )
    }
}

impl Default for Keymap {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_combos() {
        let c = parse_combo("ctrl+shift+T").unwrap();
        assert_eq!(c.modifiers, vec!["Control_L", "Shift_L"]);
        assert_eq!(c.key, Sym::Char('T'));
        assert_eq!(parse_combo("Return").unwrap().key, Sym::Named("Return"));
        assert_eq!(parse_combo("+").unwrap().key, Sym::Char('+'));
        assert!(parse_combo("hyper+x").is_err());
    }

    #[test]
    fn keymap_dedups_and_maps_modifiers() {
        let mut k = Keymap::new();
        let a = k.code(Sym::Char('a'));
        assert_eq!(a, k.code(Sym::Char('a')));
        k.code(Sym::Named("Control_L"));
        k.code(Sym::Char('\n'));
        let t = k.to_xkb_text();
        assert!(t.contains("key <K1> { [ U0061 ] }"));
        assert!(t.contains("modifier_map Control { <K2> }"));
        assert!(t.contains("[ Return ]"));
        assert_eq!(k.len(), 3);
    }
}
