#!/usr/bin/bash
# Test the expanded Arch metadata without installing packages or running hooks.
set -euo pipefail
cd "$(dirname "$0")/.."

fail() { printf 'packaging: %s\n' "$*" >&2; exit 1; }
meta() (
    local file="$1" field="$2"
    # shellcheck disable=SC1090
    source "packaging/$file"
    local -n values="$field"
    printf '%s\n' "${values[@]}"
)

driver=gm6bg0q-experimental
gui_deps=$(meta PKGBUILD.center-gpui depends)
if grep -Eq '^gm6bg0q-experimental($|[-<>=])' <<< "$gui_deps"; then
    fail 'GPUI must not force a specific driver package'
fi
minimum=$(sed -n 's/^gm6bg0q-cli>=//p' <<< "$gui_deps")
[[ $minimum && $(vercmp "$minimum" 0.3.1) -ge 0 ]] || fail 'GPUI needs CLI 0.3.1 or newer'
for file in PKGBUILD PKGBUILD.kernel; do
    version=$(meta "$file" pkgver)
    meta "$file" provides | grep -Fx "gm6bg0q-cli=$version" || fail "$file does not provide its CLI"
    [[ $(vercmp "$version" "$minimum") -ge 0 ]] || fail "$file provides an outdated CLI"
done

deps=$(meta PKGBUILD depends)
for package in dkms linux-headers; do
    grep -Fxq "$package" <<< "$deps" || fail "DKMS requires $package"
done
if grep -Eq '^linux(-headers)?[=<>]' <<< "$deps"; then
    fail 'DKMS must allow kernel upgrades'
fi
meta PKGBUILD.kernel depends | grep -E '^linux=.+$' || fail 'prebuilt module needs its exact kernel'
meta PKGBUILD conflicts | grep -Fx "$driver-linux" || fail 'missing prebuilt conflict'
meta PKGBUILD.kernel conflicts | grep -Fx "$driver" || fail 'missing DKMS conflict'
grep -Fx 'AUTOINSTALL="yes"' dkms.conf || fail 'automatic rebuilds disabled'
grep -Fx "PACKAGE_VERSION=\"$(meta PKGBUILD pkgver)\"" dkms.conf || fail 'wrong DKMS source version'
