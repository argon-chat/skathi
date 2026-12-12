#!/usr/bin/env bash
# The normal Linux archives contain local-exec TLS. Re-emit just JSC and WTF from
# the same release's optimized bitcode, leaving the host's prebuilt tree intact.
set -euo pipefail
cd "$(dirname "$0")/../.."
tag=$(awk '$1 == "webkit.tag" { print $3 }' vendor/redjs/redjs/pins.txt)
case "$(uname -m)" in
  x86_64) arch=amd64; sha=e3708b82af8fde86e6bc83ff65e8d629014623fb4f2a0c4bd6d8399653e6d4ba ;;
  aarch64) arch=arm64; sha=f13b59baf2e8d99f1dc1087866920effcfa11ded039f79df95360ee9aba93069 ;;
  *) echo "Use a native Linux x64 or arm64 builder for Skathi." >&2; exit 1 ;;
esac
asset="bun-webkit-linux-$arch-lto-aot.tar.gz"
key=$({ echo "$tag $sha"; rustc -vV; cat scripts/capi/{pic.c,linux-pic.sh}; } | sha256sum | cut -d' ' -f1)
cache="${XDG_CACHE_HOME:-$HOME/.cache}/skathi"
out="$cache/pic-$key"
if [[ -f "$out/libJavaScriptCore.a" && -f "$out/libWTF.a" ]]; then
  echo "$out"
  exit 0
fi

if ! command -v llvm-config-20 >/dev/null; then
  echo "Install llvm-20-dev for the LLVM C headers used to build the Linux shared library." >&2
  exit 1
fi
mkdir -p "$cache"
work=$(mktemp -d "$cache/.pic.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
# rust-toolchain.toml pins the LLVM reader to a version that understands this WebKit's bitcode.
lib="$(rustc --print sysroot)/lib"
"${CC:-clang-20}" -O2 -Wall -Werror -I"$(llvm-config-20 --includedir)" scripts/capi/pic.c \
  "$lib"/libLLVM.so.* -Wl,-rpath,"$lib" -o "$work/pic"
curl -fLsS --retry 3 "https://github.com/oven-sh/WebKit/releases/download/$tag/$asset" -o "$work/webkit.tar.gz"
echo "$sha  $work/webkit.tar.gz" | sha256sum --check --quiet || {
  echo "Check the pinned SHA-256 for $tag/$asset before building the Linux shared library." >&2
  exit 1
}
tar -xzf "$work/webkit.tar.gz" -C "$work" bun-webkit/lib/lib{JavaScriptCore,WTF}.a
mkdir "$work/out"
jobs=$(nproc)
if (( jobs > 8 )); then jobs=8; fi
for name in JavaScriptCore WTF; do
  archive="$work/bun-webkit/lib/lib$name.a"
  mkdir -p "$work/$name/pic"
  cd "$work/$name"
  ar x "$archive"
  objects=(*.o)
  if (( ${#objects[@]} != $(ar t "$archive" | wc -l) )); then
    echo "Expected unique bitcode objects in lib$name.a." >&2
    exit 1
  fi
  printf '%s\0' "${objects[@]}" | xargs -0 -P "$jobs" -I '{}' "$work/pic" '{}' 'pic/{}'
  ar rcs "$work/out/lib$name.a" pic/*.o
done
mv -T "$work/out" "$out" || [[ -f "$out/libJavaScriptCore.a" && -f "$out/libWTF.a" ]]
echo "$out"
