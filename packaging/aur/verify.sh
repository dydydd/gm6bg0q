#!/usr/bin/bash
# Unprivileged, no package installation or module loading.
set -euo pipefail
cd "$(dirname "$0")"
case "${1:-}" in
  ""|--download) ;;
  *) echo "usage: $0 [--download]" >&2; exit 2 ;;
esac
temp=$(mktemp -d)
trap 'rm -rf -- "$temp"' EXIT
driver=gm6bg0q-experimental
ui=gm6bg0q-center-gpui
for pkg in "$driver" "$ui"; do
  mkdir "$temp/$pkg"
  cp "$pkg/PKGBUILD" "$temp/$pkg/"
  (
    cd "$temp/$pkg"
    bash -n PKGBUILD
    makepkg --printsrcinfo > .SRCINFO
    grep -Fxq "pkgname = $pkg" .SRCINFO
    grep -Eq 'sha256sums = [0-9a-f]{64}$' .SRCINFO
    grep -Eq 'source = gm6bg0q-([a-f0-9]{40})\.tar\.gz::https://codeload\.github\.com/dydydd/gm6bg0q/tar\.gz/\1$' .SRCINFO
    if [[ ${1:-} == --download ]]; then makepkg --verifysource; fi
  )
  diff -u "$pkg/.SRCINFO" "$temp/$pkg/.SRCINFO"
done
diff -u <(grep -E '(source|sha256sums) = ' "$driver/.SRCINFO") <(grep -E '(source|sha256sums) = ' "$ui/.SRCINFO")
provided=$(sed -n 's/.*provides = gm6bg0q-cli=//p' "$driver/.SRCINFO")
required=$(sed -n 's/.*depends = gm6bg0q-cli>=//p' "$ui/.SRCINFO")
[[ -n $provided && -n $required && $(vercmp "$provided" "$required") -ge 0 ]]
printf 'Verified PKGBUILDs and .SRCINFO for CLI %s and GPUI (minimum %s)\n' "$provided" "$required"
