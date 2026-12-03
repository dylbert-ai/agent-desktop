#!/bin/sh
# Tablet test for the labwc backend. Run from a terminal INSIDE the labwc session.
# Prereqs: no launcher/overview/lock open (press Escape first), a foot terminal open.
AD=${AD:-$HOME/agent-desktop}
echo "== 1 list-windows";  $AD list-windows
echo "== 2 focus-window (foot)"; $AD focus-window --app foot
echo "== 3 press h,i (keyboard via virtual input)"; $AD press h; $AD press i
echo "== 4 screenshot"; $AD screenshot /tmp/ad-shot.png; ls -l /tmp/ad-shot.png
echo "== 5 press Escape"; $AD press Escape
echo "done"
