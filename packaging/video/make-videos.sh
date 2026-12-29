#!/usr/bin/env bash
# Makes the two videos in dist-template: usage: make-videos.sh [output folder]
# Needs ffmpeg with drawtext, and the Noto Sans font. Every movement is a whole number of sine
# waves per video, so the end runs into the start without a jump.
set -euo pipefail

OUT="${1:-$(cd "$(dirname "$0")/../.." && pwd)/dist-template}"
FONT="${FONT:-/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf}"

# make NAME SECONDS TEXT TEXT_X TEXT_Y RED GREEN BLUE: two soft lights drift over a dark
# background. The colours are how bright (light A, light B) shine, as expressions with A and B.
make() {
  local name=$1 seconds=$2 text=$3 x=$4 y=$5 red=$6 green=$7 blue=$8
  local turn="2*PI*T/$seconds"
  local a="exp(-(pow(X/W-0.35-0.20*sin($turn),2)+pow((Y/H-0.40-0.25*cos($turn))*0.56,2))*9)"
  local b="exp(-(pow(X/W-0.70+0.18*cos($turn),2)+pow((Y/H-0.65-0.20*sin(2*$turn))*0.56,2))*11)"
  colour() { sed "s/A/$(printf %s "$a" | sed 's/[&/]/\\&/g')/; s/B/$(printf %s "$b" | sed 's/[&/]/\\&/g')/" <<<"$1"; }
  ffmpeg -y -loglevel error \
    -f lavfi -i "color=black:s=320x180:r=25:d=$seconds" \
    -vf "format=gbrp,geq=r='$(colour "$red")':g='$(colour "$green")':b='$(colour "$blue")',\
scale=1920:1080:flags=bicubic,noise=alls=5:all_seed=1,\
drawtext=fontfile=$FONT:text='$text':fontsize=92:fontcolor=white@0.92:x='$x':y='$y':\
alpha='0.80+0.20*cos(4*PI*t/$seconds)'" \
    -c:v libx264 -preset slow -crf 27 -profile:v high -level 4.0 -pix_fmt yuv420p \
    -movflags +faststart -an "$OUT/$name"
}

make kiosk-offline.mp4 12 "We’ll be right back" '(w-tw)/2' '(h-th)/2' '8+18*A+10*B' '16+52*A+30*B' '34+88*A+74*B'
# The words move, so that they do not burn into the screen.
make kiosk-screensaver.mp4 24 'Touch to start' '(w-tw)/2+420*sin(2*PI*t/24)' '(h-th)/2+260*sin(4*PI*t/24)' \
  '26+110*A+40*B' '14+34*A+52*B' '38+92*A+120*B'
