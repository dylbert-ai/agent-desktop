# agent-desktop-wlroots

Window list, focus, keyboard and pointer for wlroots-style Wayland compositors (labwc, sway, river) using standard protocols only: `zwlr_foreign_toplevel_manager_v1`, `zwp_virtual_keyboard_manager_v1`, `zwlr_virtual_pointer_manager_v1`, `zxdg_output_manager_v1`. No root, no /dev/uinput.

Standalone CLI `agent-desktop-wlr` (JSON on stdout):

    probe                          protocols and outputs the compositor offers
    list                           windows: index, title, app_id, focused, ...
    focus QUERY | close QUERY      QUERY = index, app_id, or title substring
    type TEXT                      types into the focused window (per-call keymap)
    key COMBO                      e.g. Return, ctrl+shift+t, alt+F4
    click X Y [left|right|middle] [--double]   global logical pixels
    move X Y | scroll N
    screenshot PATH [X,Y WxH]      shells out to grim

Build: `cargo build --release -p agent-desktop-wlroots` (aarch64: `cargo zigbuild --release -p agent-desktop-wlroots --target aarch64-unknown-linux-gnu.2.35`).
Verified against sway 1.7 headless with wev: keys, unicode, modifiers, pointer motion, buttons, wheel, window list and focus.
