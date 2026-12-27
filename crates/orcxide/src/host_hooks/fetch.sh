# Give the files and directories that match the arguments: `f LENGTH PATH` and the content, or `d PATH`.
IFS=
for p in "$@"; do
  for f in $p; do
    if [ -d "$f" ]; then
      printf 'd %s\n' "$f"
    elif [ -e "$f" ]; then
      # One that is there and cannot be read is not an empty one.
      [ -f "$f" ] && [ -r "$f" ] || exit 3
      printf 'f %s %s\n' "$(($(wc -c < "$f")))" "$f"
      cat "$f" || exit 3
    fi
  done
done
