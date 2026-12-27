# `PATH OLD NEW`, with the old content and the new one on the input: replace the file, or remove it when NEW is -1,
# only while it still is what it was. OLD is -1 when there was none. A link is followed, so that it stays one.
f=$1; o=$2; n=$3
while [ -L "$f" ]; do
  l=$(readlink "$f") || exit 1
  case $l in /*) f=$l ;; *) f=$(dirname "$f")/$l ;; esac
done
umask 077
d=$(dirname "$f")
mkdir -p "$d" || exit 1
t=$(mktemp "$d/.orcxide.XXXXXX") || exit 1
trap 'rm -f "$t" "$t.all"' EXIT
cat > "$t.all" || exit 1
if [ "$o" -lt 0 ]; then
  [ ! -e "$f" ] || exit 3
else
  head -c "$o" "$t.all" | cmp -s - "$f" || exit 3
fi
if [ "$n" -lt 0 ]; then
  rm -f "$f"
  exit
fi
if [ "$o" -gt 0 ]; then cp "$f" "$f.bak" || exit 1; fi
if [ -e "$f" ]; then cp -p "$f" "$t" || exit 1; fi
tail -c "$n" "$t.all" > "$t" && mv "$t" "$f"
