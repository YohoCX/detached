#!/bin/sh
# Tags v<version from Cargo.toml>; .github/workflows/release.yml signs and publishes Check's packages.
set -eu
cd "$(dirname "$0")/.."

version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml)
[ -z "$(git status --porcelain)" ] || { echo "Commit your changes first." >&2; exit 1; }
git fetch -q origin
[ -n "$(git branch -r --contains HEAD)" ] || { echo "Push your commits first." >&2; exit 1; }
sha=$(git rev-parse HEAD)
[ -n "$(gh run list --workflow check.yml --commit "$sha" --status success --limit 1 --json databaseId --jq '.[0].databaseId')" ] || {
  echo "No green Check for $sha: run gh workflow run check.yml --ref main, wait for it, then retry." >&2
  exit 1
}

git tag "v$version"
git push origin "v$version"
echo "Releasing: https://github.com/YohoCX/detached/actions/workflows/release.yml"
