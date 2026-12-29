#!/usr/bin/env bash
# Makes the two videos in dist-template: usage: make-videos.sh [output folder]
# Needs ffmpeg with drawtext, and the Noto Sans font. Every movement is a whole number of sine
# waves per video, so the end runs into the start without a jump.
set -euo pipefail

OUT="${1:-$(cd "$(dirname "$0")/../.." && pwd)/dist-template}"
FONT="${FONT:-/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf}"

# make NAME SECONDS LINE1 LINE2 DX DY RED GREEN BLUE: two soft lights drift over a dark
# background, and two lines of text move by DX and DY around the middle. An upright screen shows only
# the middle 600 of the 1920 pixels, so all of the text must stay there. The colours are how bright (light A, light B) shine, as expressions with A and B.
make() {
  local name=$1 seconds=$2 line1=$3 line2=$4 dx=$5 dy=$6 red=$7 green=$8 blue=$9
  local turn="2*PI*T/$seconds"
  local a="exp(-(pow(X/W-0.35-0.20*sin($turn),2)+pow((Y/H-0.40-0.25*cos($turn))*0.56,2))*9)"
  local b="exp(-(pow(X/W-0.70+0.18*cos($turn),2)+pow((Y/H-0.65-0.20*sin(2*$turn))*0.56,2))*11)"
  words() {
    printf %s "drawtext=fontfile=$FONT:text='$1':fontsize=84:fontcolor=white@0.92:x='(w-tw)/2+$dx':\
y='h/2+$2+$dy':y_align=font:alpha='0.80+0.20*cos(4*PI*t/$seconds)'"
  }
  colour() { sed "s/A/$(printf %s "$a" | sed 's/[&/]/\\&/g')/; s/B/$(printf %s "$b" | sed 's/[&/]/\\&/g')/" <<<"$1"; }
  ffmpeg -y -loglevel error \
    -f lavfi -i "color=black:s=320x180:r=25:d=$seconds" \
    -vf "format=gbrp,geq=r='$(colour "$red")':g='$(colour "$green")':b='$(colour "$blue")',\
scale=1920:1080:flags=bicubic,noise=alls=5:all_seed=1,\
$(words "$line1" -110),$(words "$line2" 0)" \
    -c:v libx264 -preset slow -crf 27 -profile:v high -level 4.0 -pix_fmt yuv420p \
    -movflags +faststart -an "$OUT/$name"
}

make kiosk-offline.mp4 12 "We’ll be" 'right back' 0 0 '8+18*A+10*B' '16+52*A+30*B' '34+88*A+74*B'
# The words move, so that they do not burn into the screen.
make kiosk-screensaver.mp4 24 'Touch' 'to start' '90*sin(2*PI*t/24)' '260*sin(4*PI*t/24)' \
  '26+110*A+40*B' '14+34*A+52*B' '38+92*A+120*B'
