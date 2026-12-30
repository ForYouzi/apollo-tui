#!/bin/sh
# Takes the place of a program of the desktop in a test. It notes in the file `log` beside it, on
# one line, its name, its arguments and what it read. What was copied can be pasted again.
folder=${0%/*}
name=${0##*/}
read=
code=0
case "$name $*" in
    *image/* | *PNGf* | launchctl* | mdfind* | powershell*)
        code=1 ;;
    pbcopy* | wl-copy* | xclip*-in | xsel*--input)
        read=$(/bin/cat)
        printf '%s' "$read" >"$folder/clipboard" ;;
    pbpaste* | wl-paste* | xclip*-out | xsel*--output)
        /bin/cat "$folder/clipboard" 2>/dev/null || code=1 ;;
esac
line=$(printf '%s' "$name $* $read" | /usr/bin/tr '\n' ' ')
printf '%s\n' "$line" >>"$folder/log"
exit $code
