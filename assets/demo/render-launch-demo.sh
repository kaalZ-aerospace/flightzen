#!/usr/bin/env bash
# Renders the ~80 s launch video as six clips with exact lengths, then joins them.
# Clip start times match the voiceover script (hq: docs/04-execution/flightzen-demo-voiceover.md).
# Needs: vhs, ffmpeg. Run from anywhere:  assets/demo/render-launch-demo.sh
# Output: target/demo/flightzen-launch-demo.mp4 (silent; add voiceover and end card in an editor).
set -euo pipefail
cd "$(dirname "$0")/../.."
cargo build -q -p flightzen
OUT=target/demo; WORK=target/demo/work; rm -rf "$WORK"; mkdir -p "$WORK"; trap 'rm -rf "$WORK"' EXIT
# seconds | command (empty = blank screen for the end card)
CLIPS=(
  "8|flightzen lint fixtures/kz-sim-1.flightzen"
  "12|diff -u fixtures/kz-sim-1.flightzen fixtures/diff/kz-sim-1-moved-field.flightzen"
  "10|flightzen lint fixtures/diff/kz-sim-1-moved-field.flightzen"
  "20|head -4 fixtures/packets/nominal.hex | flightzen explain --dict fixtures/diff/kz-sim-1-moved-field.flightzen - | grep batt_"
  "20|flightzen diff fixtures/kz-sim-1.flightzen fixtures/diff/kz-sim-1-moved-field.flightzen; echo \$?"
  "10|"
)
: > "$WORK/list.txt"
for i in "${!CLIPS[@]}"; do
  secs=${CLIPS[$i]%%|*}; cmd=${CLIPS[$i]#*|}; n=$((i + 1))
  {
    echo "Output $WORK/raw$n.mp4"
    echo 'Set Shell "bash"'; echo 'Set FontSize 20'; echo 'Set Width 1600'; echo 'Set Height 900'
    echo 'Set Padding 32'; echo 'Set Theme "Dracula"'; echo 'Set TypingSpeed 30ms'; echo 'Set Framerate 30'
    echo 'Hide'; echo "Type \"export PATH=\$PWD/target/debug:\$PATH PS1='\$ ' && clear\""; echo 'Enter'; echo 'Sleep 1s'; echo 'Show'
    echo 'Sleep 600ms'
    if [[ -n $cmd ]]; then echo "Type \`$cmd\`"; echo 'Enter'; fi
    echo "Sleep ${secs}s"
  } > "$WORK/clip$n.tape"
  vhs "$WORK/clip$n.tape" >/dev/null 2>&1
  # Pad with the last frame, then cut to the exact length.
  ffmpeg -loglevel error -y -i "$WORK/raw$n.mp4" -vf "tpad=stop_mode=clone:stop_duration=$secs,trim=duration=$secs,setpts=PTS-STARTPTS" \
    -r 30 -c:v libx264 -pix_fmt yuv420p "$WORK/clip$n.mp4"
  echo "file 'clip$n.mp4'" >> "$WORK/list.txt"
done
ffmpeg -loglevel error -y -f concat -safe 0 -i "$WORK/list.txt" -c copy "$OUT/flightzen-launch-demo.mp4"
echo "wrote $OUT/flightzen-launch-demo.mp4"
