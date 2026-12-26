#!/usr/bin/env bash
# Wait until registry.npmjs.org shows @wnzzer/<pkg>@$VERSION for every package
# named. The release workflow asks this before publishing the main package and
# again for the whole set.
#
#   VERSION=x.y.z WINDOW_SECONDS=900 POLL_SECONDS=15 bash npm/wait-for-registry.sh <pkg>...
#
# Only the official registry is asked, never the runner's default or a mirror:
# publishing exits 0 on "already published", and a mirror or dist-tag can say a
# version exists when it does not (or the reverse). The registry can take minutes
# to show what was just uploaded (on 0.1.151 the last platform package appeared
# after about 8), so every package still missing is looked up each round until a
# shared window ends. Only then does it fail, naming each one not yet visible.
#
# Kept to bash 3.2, which macOS ships, so the tests run it there too.
set -euo pipefail
: "${VERSION:?}" "${WINDOW_SECONDS:?}" "${POLL_SECONDS:?}"
(( $# > 0 )) || { echo "usage: wait-for-registry.sh <pkg>..." >&2; exit 2; }

pending=("$@")
deadline=$((SECONDS + WINDOW_SECONDS))
round=0
while :; do
  round=$((round + 1))
  still=()
  for pkg in "${pending[@]}"; do
    name="@wnzzer/${pkg}"
    found=$(npm view "${name}@${VERSION}" version --registry https://registry.npmjs.org/ </dev/null 2>/dev/null || true)
    if [[ "$found" == "$VERSION" ]]; then
      echo "= ${name}@${VERSION} is on registry.npmjs.org (round ${round})"
    else
      still+=("$pkg")
    fi
  done
  # An empty array is "unbound" to set -u before bash 4.4.
  pending=(${still[@]+"${still[@]}"})
  (( ${#pending[@]} > 0 )) || break
  if (( SECONDS >= deadline )); then
    break
  fi
  echo "  not visible yet (round ${round}, $((deadline - SECONDS))s left): ${pending[*]/#/@wnzzer/}"
  sleep "$POLL_SECONDS"
done
if (( ${#pending[@]} > 0 )); then
  for pkg in "${pending[@]}"; do
    echo "::error::@wnzzer/${pkg}@${VERSION} is still not on registry.npmjs.org after ${WINDOW_SECONDS}s" >&2
  done
  exit 1
fi
