#!/usr/bin/env bash
set -euo pipefail

cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."
mkdir -p target
fixture=$(mktemp -d "$PWD/target/unclutter-trash-test.XXXXXX")
unavailable=
trap 'rm -rf -- "$fixture"; if [[ -n "$unavailable" ]]; then rm -rf -- "$unavailable"; fi' EXIT
unavailable=$(mktemp -d "${UNCLUTTER_NO_TRASH_BASE:-/dev/shm}/unclutter-trash-test.XXXXXX")
mkdir "$fixture/data"
mkdir -m 700 "$fixture/runtime"

export UNCLUTTER_TRASH_TEST_ROOT="$fixture"
export UNCLUTTER_TRASH_TEST_UNSUPPORTED="$unavailable"
export XDG_DATA_HOME="$fixture/data"
export XDG_RUNTIME_DIR="$fixture/runtime"
export GIO_USE_VFS=gvfs
dbus-run-session -- cargo test -p unclutter --locked "$@" -- \
    --ignored --exact trash::tests::restores_from_system_trash_and_preserves_failed_batch_items
