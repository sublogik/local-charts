#!/usr/bin/env bash
# Builds libtailnet.so. The same sources give the same bytes: it is built twice, in two folders, and compared.
#
#   build.sh            the release library for arm64-v8a, and the stubs. Compares with SHA256SUMS.
#   build.sh --record   the same, and writes SHA256SUMS. Only after a review of what changed.
#   build.sh --lab DIR  a real library for x86_64 into DIR, for the emulator. Never goes into the app.
#
# Needs ANDROID_NDK_HOME (28.2.13676358) and Go 1.27.5 in PATH. GO_ARCHIVE is the archive Go was unpacked from. It is
# compared with the checksum below, and --record does not run without it. Modules come from the module cache or from
# GOPROXY, and always have to match go.sum.
set -euo pipefail
cd "$(dirname "$0")"

GO_VERSION=go1.27.5
NDK_VERSION=28.2.13676358
MIN_SDK=26
export GOTOOLCHAIN=local GOTELEMETRY=off GOFLAGS="-mod=readonly" CGO_ENABLED=1 GOWORK=off

fail() { echo "build.sh: $*" >&2; exit 1; }
[ "$(go env GOVERSION)" = "$GO_VERSION" ] || fail "needs $GO_VERSION"
NDK="${ANDROID_NDK_HOME:?set ANDROID_NDK_HOME}"
grep -q "^Pkg.Revision = $NDK_VERSION" "$NDK/source.properties" || fail "needs NDK $NDK_VERSION"
# As https://go.dev/dl/ shows them.
GO_ARCHIVES="
d32fac0b088b92c35df5c230fd5e8a71f3b68c5196c5c53dd349cbcb989e1847 windows-amd64.zip
b7e41817ec8dac63a69df507c489b0ea4d958e7fd14fd16e2cf3656b14abf2ef windows-arm64.zip
174b28eaedab04ef98bf14ee72d24122d14f66fcde618c76028b61d9f88fff91 linux-amd64.tar.gz
6646f0fca41f88090aef3ebbfc2b93a80b33c329f16f8a140302809eea0ebbdb linux-arm64.tar.gz
830cfc7aa9cac957f03908131bee2a0e0e5d5b22f1596e2b5dcdd8740e1ee597 darwin-amd64.tar.gz
fc3e42ad253316ca380b8c79650e5949a2070035240bcba14020400eef19d2b0 darwin-arm64.tar.gz"
if [ -n "${GO_ARCHIVE:-}" ]; then
  sum=$(sha256sum < "$GO_ARCHIVE" | cut -d' ' -f1)
  grep -q "^$sum " <<< "$GO_ARCHIVES" || fail "the Go archive is another one"
elif [ "${1:-}" = --record ]; then
  fail "set GO_ARCHIVE to the archive that Go was unpacked from"
fi
case "$(uname -s)" in
  Linux) HOST=linux-x86_64 ;;
  Darwin) HOST=darwin-x86_64 ;;
  *) HOST=windows-x86_64 ;;
esac
TOOLS="$NDK/toolchains/llvm/prebuilt/$HOST/bin"
CLANG="$TOOLS/clang"; READELF="$TOOLS/llvm-readelf"
[ $HOST = windows-x86_64 ] && { CLANG="$CLANG.exe"; READELF="$READELF.exe"; }
PAGE="-Wl,-z,max-page-size=16384 -Wl,--build-id=none"

here() { if command -v cygpath >/dev/null; then cygpath -m "$PWD"; else pwd; fi; }

check() { # file
  "$READELF" -lW "$1" | awk '$1 == "LOAD" { n++; if ($NF != "0x4000") bad = 1 } END { exit !n || bad }' ||
    fail "$1 is not aligned to 16 KB"
  local odd
  odd=$("$READELF" -dW "$1" | sed -n 's/.*(NEEDED).*\[\(.*\)\].*/\1/p' | grep -vxE 'lib(log|dl|c)\.so' || true)
  [ -z "$odd" ] || fail "$1 needs $odd"
}

library() { # GOARCH, triple, target file
  local root; root=$(here)
  GOOS=android GOARCH=$1 CC="$CLANG --target=$2-linux-android$MIN_SDK" \
    CGO_CFLAGS="-O2 -ffile-prefix-map=$root=." \
    go build -trimpath -buildvcs=false -tags "$(cat tags.txt)" -buildmode=c-shared \
    -ldflags "-s -w -buildid= '-extldflags=$PAGE'" -o "$3" .
  rm -f "${3%.so}.h"
  check "$3"
}

stub() { # triple, target file
  "$CLANG" --target=$1$MIN_SDK -shared -fPIC -Os -s -nostdlib -fvisibility=hidden $PAGE \
    -Wl,-soname,libtailnet.so -o "$2" stub/stub.c
  check "$2"
}

go mod verify >/dev/null || fail "a module is not what go.sum says"
if [ "${1:-}" = --lab ]; then
  mkdir -p "$2/x86_64"
  library amd64 x86_64 "$2/x86_64/libtailnet.so"
  exit
fi

rm -rf out .build
mkdir -p out/arm64-v8a out/armeabi-v7a out/x86 out/x86_64 .build/again/stub
library arm64 aarch64 out/arm64-v8a/libtailnet.so
stub armv7a-linux-androideabi out/armeabi-v7a/libtailnet.so
stub i686-linux-android out/x86/libtailnet.so
stub x86_64-linux-android out/x86_64/libtailnet.so

cp ./*.go go.mod go.sum tags.txt .build/again/
(cd .build/again && library arm64 aarch64 again.so)
cmp out/arm64-v8a/libtailnet.so .build/again/again.so || fail "two builds of the same sources differ"
rm -rf .build

if [ "${1:-}" = --record ]; then
  (cd out && sha256sum */libtailnet.so | sed 's/ \*/  /') > SHA256SUMS
else
  (cd out && sha256sum -c --quiet ../SHA256SUMS) || fail "not the library that was reviewed"
fi
ls -l out/*/libtailnet.so
