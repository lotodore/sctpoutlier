#!/bin/sh
# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Downloads and builds dcsctp, the C++ SCTP implementation of WebRTC, as a
# static library. For Linux and macOS. The build system of WebRTC is not used.
#
# Usage: sh build-cppdcsctp.sh <directory> [<WebRTC version> [<Abseil version>]]
#
# Abseil is a C++ library by Google, dcsctp needs it. A version is a git commit
# ID or the word "latest". Without it, the tested version below is used. Other
# versions may work as well. WebRTC before 2026-03-07 does not, its API is
# different.
#
# Needs git and a C++20 compiler (c++, or the one named by CXX). Everything is
# written to <directory>, nothing else is changed. To uninstall, delete it.
#   <directory>/src      the downloaded sources
#   <directory>/include  the headers
#   <directory>/lib      libcppdcsctp.a
#
# To try a fix, edit the files in <directory>/src and run the script again with
# only the directory: existing sources are not downloaded again.

set -eu

WEBRTC_URL=https://webrtc.googlesource.com/src
WEBRTC_TESTED=db76b2d3d94435aee98704dc1449b56496a4bbda # 2026-12-25

ABSEIL_URL=https://github.com/abseil/abseil-cpp.git
ABSEIL_TESTED=2065f4ded0558c6f89fee67c8e5228feb4eb960e # release 20260817.0

# Downloads one version of a git repository. "git clone" would do the same, but
# it would also download the history and all other directories. For WebRTC, that
# is a lot of data.
# Usage: download_with_git <target> <URL> <version> <directory>...
download_with_git() {
  target=$1 url=$2 version=$3
  shift 3
  echo "downloading $url, version $version"
  if [ "$version" = latest ]; then
    version=HEAD # git's name for the newest version on the server
  fi
  # Create an empty repository that knows the server and the directories.
  git init -q "$target"
  git -C "$target" remote add origin "$url"
  git -C "$target" sparse-checkout set "$@"
  # Download the version, then write its files to the target directory.
  git -C "$target" fetch -q --depth 1 --filter=blob:none origin "$version"
  git -C "$target" -c advice.detachedHead=false checkout -q FETCH_HEAD
}

# Prints which version is about to be built, whether it is the tested one, and
# which files have been edited since the download.
# Usage: print_version <name> <tested version>
print_version() {
  version=$(git -C "src/$1" rev-parse HEAD)
  echo "$1 version: $version"
  if [ "$version" != "$2" ]; then
    echo "NOTE: this $1 version has not been tested with this script"
  fi
  edited=$(git -C "src/$1" status --short)
  if [ -n "$edited" ]; then
    echo "NOTE: the $1 sources have been edited:"
    echo "$edited"
  fi
}

# Prints the source files to compile: dcsctp, the few files it uses from the
# rest of WebRTC, and the parts of Abseil it uses.
list_sources() {
  find src/webrtc/net/dcsctp -name '*.cc'
  for name in \
    api/task_queue/task_queue_base \
    api/units/time_delta \
    api/units/timestamp \
    rtc_base/checks \
    rtc_base/containers/flat_tree \
    rtc_base/logging \
    rtc_base/platform_thread_types \
    rtc_base/string_encode \
    rtc_base/string_utils \
    rtc_base/strings/string_builder \
    rtc_base/strings/string_format \
    rtc_base/system_time \
    rtc_base/time_utils
  do
    echo "src/webrtc/$name.cc"
  done
  for name in base crc debugging numeric strings synchronization time types; do
    find "src/abseil/absl/$name" -name '*.cc'
  done
}
# Files in these directories that the library does not need, mostly tests.
NOT_NEEDED='test|mock|fuzz|benchmark|gaussian|text_pcap|task_queue_timeout|_win\.cc'

if [ $# -lt 1 ] || [ $# -gt 3 ]; then
  echo "usage: sh build-cppdcsctp.sh <directory> [<WebRTC version> [<Abseil version>]]" >&2
  exit 2
fi
case $(uname) in
  Linux) PLATFORM=-DWEBRTC_LINUX LIBS=-lpthread ;;
  Darwin) PLATFORM=-DWEBRTC_MAC LIBS='-framework CoreFoundation' ;;
  *) echo "this script supports only Linux and macOS" >&2; exit 2 ;;
esac
mkdir -p "$1"
cd "$1"

# 1. Download the sources. They get the name "src" when they are complete.
if [ ! -d src ]; then
  rm -rf src.part
  download_with_git src.part/webrtc "$WEBRTC_URL" "${2:-$WEBRTC_TESTED}" \
    net/dcsctp api rtc_base
  download_with_git src.part/abseil "$ABSEIL_URL" "${3:-$ABSEIL_TESTED}" absl
  mv src.part src
elif [ $# -gt 1 ]; then
  echo "$1/src already exists, use a new directory for another version" >&2
  exit 2
fi
print_version webrtc "$WEBRTC_TESTED"
print_version abseil "$ABSEIL_TESTED"

# 2. Compile each file, several at a time. -w: no warnings about foreign code.
rm -rf build include lib
mkdir build include lib
list_sources | grep -vE "$NOT_NEEDED" > build/sources.txt
echo "compiling $(grep -c . build/sources.txt) files, this takes a while"
export CXX="${CXX:-c++}"
export FLAGS="-std=c++20 -O2 -g -w -DNDEBUG -DWEBRTC_POSIX $PLATFORM"
xargs -P "$(getconf _NPROCESSORS_ONLN)" -n 1 sh -c '
  $CXX $FLAGS -Isrc/webrtc -Isrc/abseil -c "$1" -o "build/$(echo "$1" | tr / _).o"
' sh < build/sources.txt

# 3. Create the library and copy the headers.
ar rcs lib/libcppdcsctp.a build/*.o
for name in webrtc abseil; do
  (cd "src/$name" && find . -name '*.h' -o -name '*.inc' | tar cf - -T -) | tar xf - -C include
done

# 4. Check that nothing is missing: link a program that uses the library.
cat > build/check.cc <<'END'
#include "net/dcsctp/public/dcsctp_socket_factory.h"
int main() {
  dcsctp::DcSctpSocketFactory factory;
  return factory.Create("check", *(dcsctp::DcSctpSocketCallbacks*)nullptr,
                        nullptr, {}) == nullptr;
}
END
$CXX -std=c++20 -w -Iinclude build/check.cc -o build/check -Llib -lcppdcsctp $LIBS
rm -r build

echo "done: $(pwd)/lib/libcppdcsctp.a"
