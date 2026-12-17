  # GitHub answers releases/latest from a cache that can lag a few seconds behind a change.
  local latest try
  for try in 1 2 3 4 5 6; do
    latest=$(gh api "repos/$repo/releases/latest" --jq .tag_name 2>/dev/null) || latest=none
    [ "$latest" = "$latest_tag" ] && break
    sleep 5
  done
#!/usr/bin/env bash
# VersionLoom by TheETR (https://github.com/TheETR/VersionLoom). MIT License, see LICENSE.
# Checks what the self-test published, or removes every "selftest-" release and tag again.
#
#   tests/e2e/selftest.sh verify     the fixture's releases look exactly as expected
#   tests/e2e/selftest.sh verify-dry-run <file>   the same, in a publish dry run's output
#   tests/e2e/selftest.sh cleanup    delete the self-test's releases and tags
#
# Needs GH_TOKEN and GITHUB_REPOSITORY (both set in Actions), gh, jq and unzip.
set -euo pipefail

repo="${GITHUB_REPOSITORY:?}"
prefix="selftest-"
name="VersionLoomFixture-0.1.0"
declare -A expected=(
  ["selftest-v0.1.0-mc1.20.4"]='["1.20.4"]'
  ["selftest-v0.1.0-mc1.20.5"]='["1.20.5","1.20.6","1.21","1.21.1"]'
)
latest_tag="selftest-v0.1.0-mc1.20.5"

releases() {
  gh api "repos/$repo/releases?per_page=100" --jq ".[] | select(.tag_name | startswith(\"$prefix\"))"
}

verify() {
  local problems=() work
  work=$(mktemp -d)
  releases | jq -s . > "$work/releases.json"
  local found want
  found=$(jq -c '[.[].tag_name] | sort' "$work/releases.json")
  want=$(printf '%s\n' "${!expected[@]}" | jq -R . | jq -sc 'sort')
  [ "$found" = "$want" ] || problems+=("releases $found, expected $want")

  for tag in "${!expected[@]}"; do
    local release body info versions span files fabric_id meta wanted_meta
    release=$(jq -c --arg t "$tag" '.[] | select(.tag_name == $t)' "$work/releases.json")
    [ -n "$release" ] || continue
    body=$(jq -r '.body' <<<"$release")
    info=$(grep -o '<!-- versionloom {.*} -->' <<<"$body" | sed -e 's/^<!-- versionloom //' -e 's/ -->$//' || true)
    versions=$(jq -c '.game_versions' <<<"${info:-null}" 2>/dev/null || echo null)
    if [ "$versions" != "${expected[$tag]}" ]; then
      problems+=("$tag: Minecraft versions $versions, expected ${expected[$tag]}")
      continue
    fi
    span=$(jq -r 'if length == 1 then .[0] else "\(.[0])-\(.[-1])" end' <<<"$versions")
    files=$(jq -c '[.assets[].name] | sort' <<<"$release")
    want=$(jq -nc --arg a "$name-fabric-mc$span.jar" --arg b "$name-paper-mc$span.jar" '[$a, $b, "SHA256SUMS.txt"] | sort')
    if [ "$files" != "$want" ]; then
      problems+=("$tag: files $files, expected $want")
      continue
    fi
    fabric_id=$(jq -r '.assets[] | select(.name | contains("-fabric-")) | .id' <<<"$release")
    gh api -H 'Accept: application/octet-stream' "repos/$repo/releases/assets/$fabric_id" > "$work/fabric.jar"
    meta=$(unzip -p "$work/fabric.jar" fabric.mod.json | jq -c '.depends.minecraft')
    wanted_meta=$(jq -c 'if length == 1 then .[0] else . end' <<<"$versions")
    [ "$meta" = "$wanted_meta" ] || problems+=("$tag: fabric.mod.json names $meta, expected $wanted_meta")
    grep -q "| Server test |" <<<"$body" || problems+=("$tag: the release notes have no Server test column")
    echo "OK $tag: \"$(jq -r .name <<<"$release")\" with $(jq -r 'join(", ")' <<<"$files")"
  done

  # GitHub answers releases/latest from a cache that can lag a few seconds behind a change.
  local latest try
  for try in 1 2 3 4 5 6; do
    latest=$(gh api "repos/$repo/releases/latest" --jq .tag_name 2>/dev/null) || latest=none
    [ "$latest" = "$latest_tag" ] && break
    sleep 5
  done
  [ "$latest" = "$latest_tag" ] || problems+=("Latest is $latest, not $latest_tag")
  rm -rf "$work"

  if [ ${#problems[@]} -gt 0 ]; then
    printf 'PROBLEM %s\n' "${problems[@]}"
    exit 1
  fi
  echo "Self-test releases are as expected."
}

cleanup() {
  gh api "repos/$repo/releases?per_page=100" --jq ".[] | select(.tag_name | startswith(\"$prefix\")) | \"\(.id) \(.tag_name)\"" |
    while read -r id tag; do
      gh api -X DELETE "repos/$repo/releases/$id" > /dev/null
      echo "deleted release $tag"
    done
  gh api "repos/$repo/git/matching-refs/tags/$prefix" --jq '.[].ref' |
    while read -r ref; do
      gh api -X DELETE "repos/$repo/git/$ref" > /dev/null
      echo "deleted $ref"
    done
  # The self-test made its own release Latest; give the mark back to VersionLoom's newest release,
  # because the action downloads its binary from the latest release.
  local own
  own=$(gh api "repos/$repo/releases?per_page=100" --jq "[.[] | select((.draft or .prerelease or (.tag_name | startswith(\"$prefix\"))) | not)][0].id // empty")
  if [ -n "$own" ]; then
    gh api -X PATCH "repos/$repo/releases/$own" -f make_latest=true --jq '"Latest is " + .tag_name'
  fi
}

# The same expectations against a publish dry run's output, for a run that makes no releases.
verify_dry_run() {
  local out="${1:?usage: $0 verify-dry-run <publish output>}" problems=() tag span line
  for tag in "${!expected[@]}"; do
    span=$(jq -r 'if length == 1 then .[0] else "\(.[0])-\(.[-1])" end' <<<"${expected[$tag]}")
    line=$(grep -F -- "(\`$tag\`)" "$out" || true)
    if ! grep -q '^- Create ' <<<"$line"; then
      problems+=("$tag: not created by the dry run")
      continue
    fi
    local before=${#problems[@]}
    for jar in "$name-fabric-mc$span.jar" "$name-paper-mc$span.jar"; do
      grep -qF -- "$jar" <<<"$line" || problems+=("$tag: $jar missing")
    done
    [ ${#problems[@]} -eq "$before" ] || continue
    echo "OK $tag would be created with $(sed 's/.*`): //' <<<"$line")"
  done
  local creates
  creates=$(grep -c '^- Create ' "$out" || true)
  [ "$creates" = "${#expected[@]}" ] || problems+=("$creates releases would be created, expected ${#expected[@]}")
  grep -qF -- "Latest mark → \`$latest_tag\`" "$out" || problems+=("Latest would not be $latest_tag")
  if [ ${#problems[@]} -gt 0 ]; then
    printf 'PROBLEM %s\n' "${problems[@]}"
    exit 1
  fi
  echo "The dry run would publish exactly the expected releases."
}

case "${1:-}" in
  verify) verify ;;
  verify-dry-run) verify_dry_run "${2:-}" ;;
  cleanup) cleanup ;;
  *) echo "usage: $0 verify|verify-dry-run <file>|cleanup" >&2; exit 2 ;;
esac
