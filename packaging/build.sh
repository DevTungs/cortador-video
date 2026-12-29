#!/usr/bin/env bash
# Uso: packaging/build.sh [arch|rpm|all]   (pacotes saem em ./dist)
set -euo pipefail
cd "$(dirname "$0")/.."
name=cortador-video
ver=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
out=$PWD/dist
rm -rf "$out/stage"; mkdir -p "$out/stage"
tar --exclude=./target --exclude=./dist -czf "$out/stage/$name-$ver.tar.gz" --transform "s,^\.,$name-$ver," .

arch() {
  mkdir -p "$out/arch"; cp packaging/PKGBUILD "$out/stage/"
  (cd "$out/stage" && PKGDEST="$out/arch" BUILDDIR="$out/stage/build" makepkg -f ${NODEPS:+-d})
}
rpm() {
  local top="$out/rpmbuild"; mkdir -p "$top"/{SOURCES,SPECS}
  cp "$out/stage/$name-$ver.tar.gz" "$top/SOURCES/"; cp packaging/$name.spec "$top/SPECS/"
  rpmbuild -bb --define "_topdir $top" ${NODEPS:+--nodeps} "$top/SPECS/$name.spec"
}
case "${1:-all}" in arch) arch;; rpm) rpm;; all) arch; rpm;; *) echo "uso: $0 [arch|rpm|all]"; exit 1;; esac
echo; find "$out" -name '*.pkg.tar.*' -o -name '*.rpm' | grep -v stage
