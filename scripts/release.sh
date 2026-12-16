#!/usr/bin/env bash
# Cut a forge release: bump, commit, push, wait for CI, publish, tag.
#
# WHY THIS EXISTS. A release is seven version strings across two registries with
# an ordering constraint that only bites after the fact, and every step of it is
# irreversible.
#
#  - crates.io publishes in dependency order. `forge-jobs-ui` cannot be verified
#    before `forge-charts` is on the index, nor `forge-jobs-api` before
#    `forge-jobs`. `cargo publish` blocks until each one lands, which is what
#    makes the next crate's verification build resolve.
#  - npm has the same shape: `@dandush03/jobs-vue` declares `workspace:*` on
#    `@dandush03/charts-vue`, and pnpm rewrites that to an exact version at pack
#    time — so charts-vue has to exist on the registry first.
#  - both stacks ship byte-identical stylesheets. Publishing one registry and
#    not the other leaves the two ports disagreeing under one version number
#    (the reasoning written out in `chore: release 0.3.5`).
#
# v0.3.3 is the other half of the lesson: it was tagged and never published, so
# for a while the tag described a tree crates.io had never seen. Here the tag is
# written last, after every registry has taken the version.
#
# Every step is idempotent. Each crate and package is checked against its
# registry before it is pushed, so a run that dies halfway — a flaky publish, an
# expired npm token — can be re-run and picks up where it stopped.
#
# usage: scripts/release.sh [version] [flags]
#
#   version          the version to release. Omitted, the script reads the
#                    version out of the tree and asks whether to ship it as it
#                    stands or bump first.
#   --dry-run        no commit, no push, no publish, no tag. The version edits
#                    are made so the diff can be read, then reverted.
#   --skip-checks    skip the local TypeScript-contract + lint/typecheck/test
#                    gate (see below — CI does not cover the JS side).
#   --skip-ci        publish without waiting for CI to go green. For resuming a
#                    run whose commit CI already passed and aged out.
#   --no-edit        take the one-line release commit message as-is instead of
#                    opening an editor for the body.
#   --otp CODE       npm one-time password, if the account has 2FA on publish.
#   -y, --yes        answer every prompt with yes. Requires an explicit version.
set -euo pipefail
cd "$(dirname "$0")/.."

# crates.io order: dependencies before dependents.
CRATES="forge-charts forge-jobs forge-jobs-ui forge-jobs-api"
# Published in the same run, after the crates above that they depend on, but on
# their own version line: whatever their Cargo.toml says, never bumped here.
OWN_VERSION_CRATES="forge-relay"
# npm order: charts-vue before jobs-vue, which depends on it.
PUBLISHED_PKGS="packages/forge-charts-vue packages/forge-jobs-vue"
# preview is private, but it carries the number so the workspace stays coherent.
ALL_PKGS="packages/forge-charts-vue packages/forge-jobs-vue packages/preview"

dry_run=no
run_checks=yes
wait_ci=yes
edit=yes
assume_yes=no
otp=""
target=""

die()  { printf 'release: %s\n' "$*" >&2; exit 1; }
say()  { printf '%s\n' "$*"; }
step() { printf '\n== %s\n' "$*"; }
warn() { printf 'warning: %s\n' "$*" >&2; }

usage() { sed -n '2,/^set -euo/p' "$0" | sed 's/^# \{0,1\}//; $d'; }

while [ $# -gt 0 ]; do
  case "$1" in
    --dry-run)     dry_run=yes ;;
    --skip-checks) run_checks=no ;;
    --skip-ci)     wait_ci=no ;;
    --no-edit)     edit=no ;;
    --otp)         shift; [ $# -gt 0 ] || die "--otp needs a code"; otp=$1 ;;
    -y|--yes)      assume_yes=yes ;;
    -h|--help)     usage; exit 0 ;;
    -*)            die "unknown flag: $1 (try --help)" ;;
    *)             [ -z "$target" ] || die "version given twice: $target and $1"; target=$1 ;;
  esac
  shift
done

# Reads an answer into $reply. The terminal is preferred over stdin so that a
# piped-in stdin cannot quietly answer a release prompt, but a failed read never
# propagates: a bare `read` returning EOF under `set -e` kills the run with no
# message at all, which is how you end up staring at a half-finished release
# wondering what it did.
ask() {
  printf '%s' "$1"
  reply=""
  if [ -r /dev/tty ]; then
    read -r reply < /dev/tty || reply=""
  else
    read -r reply || reply=""
  fi
}

confirm() {
  [ "$assume_yes" = yes ] && return 0
  ask "$1 [y/N] "
  [ "$reply" = y ] || [ "$reply" = Y ]
}

# Echo then run. Under --dry-run the irreversible steps print and stop there.
run() {
  if [ "$dry_run" = yes ]; then
    say "would run: $*"
  else
    say "+ $*"
    "$@"
  fi
}

# ── reading and writing the version strings ──────────────────────────
# sed/awk rather than jq: the package.json descriptions hold \u2014 escapes that
# jq would rewrite as raw UTF-8, putting bytes in the release diff that have
# nothing to do with the release.

crate_version() { sed -n 's/^version = "\([^"]*\)".*/\1/p' "crates/$1/Cargo.toml" | head -1; }
pkg_version()   { sed -n 's/.*"version": *"\([^"]*\)".*/\1/p' "$1/package.json" | head -1; }
pkg_name()      { sed -n 's/.*"name": *"\([^"]*\)".*/\1/p' "$1/package.json" | head -1; }

# Only the first match in each file: a crate's `[package] version` and not a
# dependency's, the package's own `"version"` and not one in a dep tree.
set_crate_version() {
  tmp=$(mktemp)
  awk -v v="$2" 'BEGIN{d=0} d==0 && /^version = "/ {sub(/"[^"]*"/, "\"" v "\""); d=1} {print}' \
    "crates/$1/Cargo.toml" > "$tmp"
  mv "$tmp" "crates/$1/Cargo.toml"
}

# Cargo reads `0.3.4` as `^0.3.4`, which accepts 0.3.x and never 0.4.0.
compat_of() {
  case "$1" in
    0.*) echo "$1" | cut -d. -f1,2 ;;
    *)   echo "$1" | cut -d. -f1 ;;
  esac
}

# Raise the in-workspace requirements that cannot accept version $1. The others
# are floors and stay where they are.
raise_requirements() {
  for c in $CRATES; do
    for m in crates/*/Cargo.toml; do
      req=$(sed -n "s|^$c *= {.*path = \"\.\./$c\", version = \"\([^\"]*\)\".*|\1|p" "$m" | head -1)
      [ -n "$req" ] || continue
      [ "$(compat_of "$req")" = "$(compat_of "$1")" ] && continue
      tmp=$(mktemp)
      sed "/^$c *= {.*path = /s|version = \"$req\"|version = \"$1\"|" "$m" > "$tmp"
      mv "$tmp" "$m"
      say "  $m: $c $req -> $1 (^$req cannot accept $1)"
    done
  done
}

set_pkg_version() {
  tmp=$(mktemp)
  awk -v v="$2" 'BEGIN{d=0} d==0 && /"version":/ {sub(/"version": *"[^"]*"/, "\"version\": \"" v "\""); d=1} {print}' \
    "$1/package.json" > "$tmp"
  mv "$tmp" "$1/package.json"
}

# The newest version each registry serves. Empty when the name has never been
# published (or the lookup failed — this is display, not a gate; the per-version
# checks below the publish steps are what actually decide anything).
crate_latest() {
  curl -sS -A 'forge release script' "https://crates.io/api/v1/crates/$1" 2>/dev/null \
    | grep -o '"max_version":"[^"]*"' | head -1 | sed 's/.*:"//; s/"$//' \
    || true
}

pkg_latest() { npm view "$1" version 2>/dev/null || true; }

# 1.2.3 -> 1.2.4 / 1.3.0 / 2.0.0. A prerelease suffix is dropped, not carried.
bump_of() {
  base=${1%%-*}
  major=${base%%.*}
  rest=${base#*.}
  minor=${rest%%.*}
  patch=${rest#*.}
  case "$2" in
    patch) echo "$major.$minor.$((patch + 1))" ;;
    minor) echo "$major.$((minor + 1)).0" ;;
    major) echo "$((major + 1)).0.0" ;;
  esac
}

crate_published() {
  code=$(curl -sS -o /dev/null -w '%{http_code}' -A 'forge release script' \
    "https://crates.io/api/v1/crates/$1/$2" || echo 000)
  [ "$code" = 200 ]
}

pkg_published() { npm view "$1@$2" version >/dev/null 2>&1; }

# ── preflight ────────────────────────────────────────────────────────
step "preflight"

for tool in git cargo pnpm npm gh curl awk; do
  command -v "$tool" >/dev/null || die "$tool is not installed"
done

branch=$(git rev-parse --abbrev-ref HEAD)
if [ "$branch" != main ]; then
  [ "$dry_run" = yes ] || die "on branch $branch; releases are cut from main"
  warn "on branch $branch; fine for a dry run, a real release is cut from main"
fi

git diff --quiet && git diff --cached --quiet || \
  die "working tree is dirty; commit or stash first"

git fetch --quiet origin main
git merge-base --is-ancestor origin/main HEAD || \
  die "local main is behind origin/main; pull first"

gh auth status >/dev/null 2>&1 || die "gh is not authenticated (gh auth login)"

if [ -n "${CARGO_REGISTRY_TOKEN:-}" ] || \
   grep -qs token "$HOME/.cargo/credentials.toml" "$HOME/.cargo/credentials"; then :; else
  die "no crates.io token (cargo login)"
fi

if ! npm_user=$(npm whoami 2>/dev/null); then
  [ "$dry_run" = yes ] || die "npm is not authenticated (npm login)"
  npm_user="nobody"
  warn "npm is not authenticated; a real release stops here until you run npm login"
fi
say "authenticated: gh ok, cargo token ok, npm as $npm_user"

# Whether npm will demand a second factor, asked here rather than discovered at
# the npm step — which is after crates.io has irreversibly taken the version.
# That is not a hypothetical ordering: 0.3.6 went out with all four crates
# published and both packages not, because the OTP requirement surfaced between
# the two halves.
# `|| true`: no match (two-factor off, or not logged in) must not end the script.
tfa=$(npm profile get --json 2>/dev/null | grep -o '"mode": *"[^"]*"' | head -1 | sed 's/.*"\([^"]*\)"$/\1/' || true)
if [ "$tfa" = "auth-and-writes" ] && [ -z "$otp" ]; then
  if [ -t 1 ]; then
    say "npm wants two-factor on publish: expect one approval per package (2), and"
    say "note the browser flow times out in about two minutes per prompt"
  else
    die "npm wants two-factor on publish and this shell has no terminal to ask on. Pass --otp CODE, or run this from an interactive terminal. Refusing to start, because crates.io would publish first and npm would then stop halfway."
  fi
fi

# ── which version are we shipping ────────────────────────────────────
# Deliberately loud. The number is the one irreversible decision in a release
# and it gets made exactly once, here — so this prints what the tree carries,
# what each registry already serves, and what the next version would be under
# each kind of bump, before it asks anything.
step "version"

say "asking crates.io and npm what is already out..."
say ""
printf '  %-24s %-9s %-9s %s\n' 'crate / package' 'tree' 'released' ''
printf '  %s\n' '------------------------------------------------------------------'

current=""
mismatch=no
all_published=yes

for c in $CRATES; do
  v=$(crate_version "$c")
  latest=$(crate_latest "$c")
  [ -n "$latest" ] || latest="-"
  if [ "$v" = "$latest" ]; then note="already published"; else note=""; all_published=no; fi
  printf '  %-24s %-9s %-9s %s\n' "$c" "$v" "$latest" "$note"
  [ -z "$current" ] && current=$v
  [ "$v" = "$current" ] || mismatch=yes
done

for p in $ALL_PKGS; do
  v=$(pkg_version "$p")
  name=$(pkg_name "$p")
  if grep -q '"private": *true' "$p/package.json"; then
    # preview is never published; it carries the number so the workspace agrees
    # with itself, and that is all.
    printf '  %-24s %-9s %-9s %s\n' "$name" "$v" "-" "private, not published"
  else
    latest=$(pkg_latest "$name")
    [ -n "$latest" ] || latest="-"
    if [ "$v" = "$latest" ]; then note="already published"; else note=""; all_published=no; fi
    printf '  %-24s %-9s %-9s %s\n' "$name" "$v" "$latest" "$note"
  fi
  [ "$v" = "$current" ] || mismatch=yes
done

for c in $OWN_VERSION_CRATES; do
  v=$(crate_version "$c")
  latest=$(crate_latest "$c")
  note="own version, not bumped here"
  if [ "$v" = "$latest" ]; then note="already published, own version"; else all_published=no; fi
  printf '  %-24s %-9s %-9s %s\n' "$c" "$v" "${latest:--}" "$note"
done

say ""

if [ "$mismatch" = yes ]; then
  say "  the tree does not agree on one version — the numbers above differ."
  say "  those four crates and both packages take the number together, so that a"
  say "  reader can tell which Leptos crate a Vue package is the counterpart of."
  [ -n "$target" ] || die "pass the version to release explicitly to settle it"
  say ""
fi

next_patch=$(bump_of "$current" patch)
next_minor=$(bump_of "$current" minor)
next_major=$(bump_of "$current" major)

if [ "$all_published" = yes ]; then
  say "  the tree is at $current, and $current is what both registries already serve."
  say "  releasing it as it stands publishes nothing new — every crate and package"
  say "  would be skipped, and the run would only confirm the tag."
else
  say "  the tree is at $current, and some of it is not published at that version yet."
  say "  releasing it as it stands publishes whatever the table above shows as missing."
fi
say ""
say "  from $current the next version would be:"
say "     patch  $next_patch        minor  $next_minor        major  $next_major"
say ""

if [ -z "$target" ]; then
  ask "  press enter to release $current as it stands, or type a version (or patch / minor / major): "
  case "${reply:-}" in
    "")      target=$current ;;
    patch)   target=$next_patch ;;
    minor)   target=$next_minor ;;
    major)   target=$next_major ;;
    *)       target=$reply ;;
  esac
  say ""
fi

echo "$target" | grep -qE '^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$' || \
  die "'$target' is not a version"

if [ "$target" = "$current" ] && [ "$mismatch" = no ]; then
  bump=no
  say "releasing $target — the tree already carries it, no bump needed"
  if [ "$all_published" = yes ]; then
    warn "$target is already published everywhere; this run will only re-check and tag"
    confirm "  go ahead anyway?" || die "stopped — pick a new version instead"
  fi
else
  bump=yes
  say "releasing $target — bumping $current -> $target across 4 crates and 3 packages"
fi

# ── local checks (before anything irreversible) ──────────────────────
# CI has no JavaScript jobs at all — it builds and tests the four crates and
# stops. The npm half of the release is only ever verified here, so this gate
# runs before the commit, where a failure still costs nothing.
if [ "$run_checks" = yes ]; then
  step "local checks (the JS side CI does not cover)"
  ./scripts/generate-ts.sh --check
  pnpm install --frozen-lockfile
  pnpm lint
  pnpm typecheck
  pnpm test
else
  warn "skipping the local checks; nothing else verifies the npm packages"
fi

# ── bump ─────────────────────────────────────────────────────────────
if [ "$bump" = yes ]; then
  step "bump to $target"

  for c in $CRATES; do set_crate_version "$c" "$target"; done
  for p in $ALL_PKGS; do set_pkg_version "$p" "$target"; done

  # The README's install snippet quotes a real version; a stale one there sends
  # readers to the previous release.
  if grep -q "version = \"$current\"" README.md; then
    tmp=$(mktemp)
    sed "s/version = \"$current\"/version = \"$target\"/g" README.md > "$tmp"
    mv "$tmp" README.md
  fi

  raise_requirements "$target"

  # Workspace members' entries in the lockfile.
  cargo update --workspace --quiet

  say ""
  git --no-pager diff --stat
  say ""

  # The in-workspace requirements are a floor, not a pin: `^0.3.4` resolves 0.3.5
  # fine, and 7fab0e5 moved them only because a real feature dependency demanded
  # it. That stays a judgement call. `raise_requirements` above only moves the
  # ones that cannot resolve the new version at all.
  say "in-workspace requirements (left alone on purpose — raise by hand only if"
  say "this release introduces a cross-crate dependency):"
  grep -n 'path = "\.\./' crates/*/Cargo.toml | sed 's/^/  /'
  say ""

  if [ "$dry_run" = yes ]; then
    # Held until the end so the publish dry-runs below package the version this
    # release is actually about, then reverted however the run finishes.
    say "dry run: the edits stay in the tree until the run ends, then revert"
    # `rc` is re-raised at the end: an EXIT trap's own last command otherwise
    # becomes the script's status, which turns a failed dry run into exit 0.
    trap 'rc=$?; say "dry run: reverting the version edits"; git checkout -- Cargo.lock README.md crates packages; exit $rc' EXIT
  else
    confirm "commit this as 'chore: release $target'?" || die "stopped before the commit"
    if [ "$edit" = yes ] && [ "$assume_yes" = no ]; then
      git commit -a -e -m "chore: release $target"
    else
      git commit -a -m "chore: release $target"
    fi
  fi
fi

# ── push ─────────────────────────────────────────────────────────────
step "push"
say "  $(git rev-parse --short HEAD)  $(git log -1 --format=%s)"
if [ "$dry_run" = no ] && [ "$(git rev-parse HEAD)" = "$(git rev-parse origin/main)" ]; then
  say "origin/main is already at this commit — nothing to push"
else
  run git push origin main
fi

# ── CI ───────────────────────────────────────────────────────────────
# `ci-ok` is the aggregate job: it passes when every crate job either succeeded
# or was skipped because that crate did not change. Watching the run watches it.
step "CI"
if [ "$dry_run" = yes ]; then
  say "would wait for CI on the release commit"
elif [ "$wait_ci" = no ]; then
  warn "skipping the CI wait"
else
  sha=$(git rev-parse HEAD)
  say "  waiting for a CI run on $sha"
  run_id=""
  waited=0
  while [ -z "$run_id" ]; do
    run_id=$(gh run list --workflow ci.yml --commit "$sha" --limit 1 \
               --json databaseId --jq '.[0].databaseId' 2>/dev/null || true)
    [ -n "$run_id" ] && break
    [ "$waited" -ge 300 ] && die "no CI run appeared for $sha after 5 minutes (--skip-ci to go ahead anyway)"
    say "  ...no run yet (${waited}s)"
    sleep 10
    waited=$((waited + 10))
  done
  say "  run $run_id: $(gh run view "$run_id" --json url --jq .url)"
  gh run watch "$run_id" --exit-status || die "CI did not pass; nothing was published"
  say "  CI is green"
fi

# ── crates.io, in dependency order ───────────────────────────────────
step "publish to crates.io"
total=$(set -- $CRATES $OWN_VERSION_CRATES; echo $#)
say "  dependency order: $(echo $CRATES $OWN_VERSION_CRATES | sed 's/ / -> /g')"
say ""
release_version() {
  case " $OWN_VERSION_CRATES " in
    *" $1 "*) crate_version "$1" ;;
    *)        echo "$target" ;;
  esac
}
n=0
dry_crates=""
for c in $CRATES $OWN_VERSION_CRATES; do
  n=$((n + 1))
  cv=$(release_version "$c")
  if crate_published "$c" "$cv"; then
    say "[$n/$total] $c $cv is already on crates.io — skipping"
    continue
  fi
  if [ "$dry_run" = yes ]; then
    # --allow-dirty lives in this branch and only this branch: a dry run is
    # holding the version bump uncommitted on purpose (CI's `cargo package`
    # smoke test does the same). A real publish must refuse a dirty tree.
    say "[$n/$total] $c $cv — dry run"
    dry_crates="$dry_crates -p $c"
  else
    say "[$n/$total] publishing $c $cv to crates.io"
    say "+ cargo publish -p $c"
    # Blocks until the version is live on the index, which is what lets the next
    # crate in the list resolve it.
    cargo publish -p "$c"
    say "[$n/$total] $c $cv is live"
  fi
done
if [ -n "$dry_crates" ]; then
  # In one command: cargo then builds each crate against the others' packaged
  # form. One at a time, a crate would look on crates.io for a version of its
  # dependency that does not exist yet.
  say "+ cargo publish --dry-run --allow-dirty$dry_crates"
  # shellcheck disable=SC2086 # a list of flags
  cargo publish --dry-run --allow-dirty $dry_crates
fi

# ── npm, charts-vue first ────────────────────────────────────────────
step "publish to npm"
# pnpm resolves `workspace:*` to an exact version at pack time, and it can only
# do that from an installed workspace. Without this, an uninstalled node_modules
# stops the release with ERR_PNPM_CANNOT_RESOLVE_WORKSPACE_PROTOCOL at the worst
# possible moment: after crates.io has already taken the version, and between
# the two npm packages. A no-op when the workspace is already installed, so it
# runs unconditionally rather than trusting --skip-checks not to have skipped it.
say "  installing the workspace (pnpm resolves workspace:* at pack time)"
pnpm install --frozen-lockfile --silent

total=$(set -- $PUBLISHED_PKGS; echo $#)
say "  publish order: $(for d in $PUBLISHED_PKGS; do printf '%s ' "$(pkg_name "$d")"; done | sed 's/ $//; s/ / -> /g')"
say ""
n=0
for p in $PUBLISHED_PKGS; do
  n=$((n + 1))
  name=$(pkg_name "$p")
  if pkg_published "$name" "$target"; then
    say "[$n/$total] $name $target is already on npm — skipping"
    continue
  fi
  say "[$n/$total] publishing $name $target to npm"
  set -- --filter "$name" publish --access public
  [ -n "$otp" ] && set -- "$@" --otp "$otp"
  # --no-git-checks under a dry run only: the tree still holds the uncommitted
  # version edits, which pnpm would otherwise refuse to pack over.
  [ "$dry_run" = yes ] && set -- "$@" --dry-run --no-git-checks
  say "+ pnpm $*"
  pnpm "$@"
done

# ── tag, last ────────────────────────────────────────────────────────
# Only now, with both registries holding the version. A tag written earlier is
# a promise the release might not keep — see v0.3.3.
step "tag"
tag="v$target"
push_tag=yes
if git rev-parse -q --verify "refs/tags/$tag" >/dev/null; then
  tagged=$(git rev-list -n1 "$tag")
  if [ "$tagged" = "$(git rev-parse HEAD)" ]; then
    say "$tag already points at this commit"
  else
    # Moving a published tag rewrites what an existing checkout of it means, so
    # this stops and says so rather than deciding for you.
    warn "$tag already exists and points at $tagged, not the released commit"
    warn "left alone — retag by hand if that is what you want"
    push_tag=no
  fi
else
  run git tag -a "$tag" -m "forge $target"
fi
[ "$push_tag" = yes ] && run git push origin "$tag"

step "done"
if [ "$dry_run" = yes ]; then
  say "dry run — nothing was committed, pushed, published or tagged"
else
  say "forge $target is out:"
  for c in $CRATES $OWN_VERSION_CRATES; do say "  https://crates.io/crates/$c/$(release_version "$c")"; done
  for p in $PUBLISHED_PKGS; do say "  https://www.npmjs.com/package/$(pkg_name "$p")/v/$target"; done
fi
