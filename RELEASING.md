# Releases

## Prepare the changelog

The release commit writes `CHANGELOG.md` for the CLI, TUI and Desktop.
When squashing a branch, preserve the user-visible changes and any
`Changelog:` or `Breaking:` trailers in the squash message.

On `main`, identify the previous binary release tag and verify it against
the published release. Review the full messages and changes through the
commit you plan to release.

```sh
previous=$(git describe --tags --abbrev=0 --match 'v[0-9]*')
release_head=$(git rev-parse HEAD)
git log --reverse --format=full "$previous..$release_head"
git diff --stat "$previous..$release_head"
```

Use the trailers as hints. Check the relevant diffs, including changes
without trailers. Combine related commits into one bullet per user-visible
change, account for reverts, and reconcile any existing `## Unreleased`
entries. Omit internal work. Include migration steps for breaking changes.
Keep each bullet on one source line and follow the existing prefixes.

After approval, save the complete bullets without a heading in a temporary
file outside the checkout and pass it to `just release` with `--notes`, as
below. The helper writes the dated section in the release commit. Without
`--notes`, it can promote an existing `## Unreleased` section unchanged
and miss later commits.

Run `checkle run cargo-deny` before proposing the release. CI fails on new
security advisories, and neither `just check-full` nor `just pre-merge` runs
this check.

## Publish the binary and libraries

```sh
just release --notes "$notes_file" --expect-head "$release_head"
just release-macos-build vX.Y.Z
just release-publish vX.Y.Z
```

1. `just release` bumps the version, commits and tags locally with
   `cargo-release --skip-publish --no-push`. It pushes nothing. Additional
   options, such as `--dry-run`, are forwarded to the helper.
2. `just release-macos-build` builds, signs, notarizes and checks all macOS
   packages on this Mac. It uploads them to the `macos-builds` prerelease and
   puts their checksum in the tag's message. It works from its own checkout of
   the tag, so commits can land on `main` meanwhile. `--no-upload` tries it
   without uploading or changing the tag. After a failure, run it again.
3. `just release-publish` pushes the release commit to `main` together with the
   tag. Later local commits stay local.

The tag starts `.github/workflows/release.yml`, which builds the Linux packages,
adds the macOS packages whose checksum the tag names, and publishes the GitHub
release, Homebrew, Nix and the container. It needs no macOS runner, which GitHub
may take long to give, or cancel after about 15 minutes. Skip step 2 to have
runners build and sign instead.

Building on a Mac needs:

- Apple silicon, Rosetta, and an Xcode with the Metal toolchain.
- The macOS 15 SDK of the Command Line Tools. A newer SDK would change how
  Desktop's native window parts look.
- The "Developer ID Application: Zendit Oy (YG824X87Y2)" identity in the login
  keychain.
- The notary profile `chasm-notary`. `scripts/notarize-macos-release` says how
  to make it.

An asset in `macos-builds` can be deleted once its release is published.

The `aven` package has `publish = false`; its crates.io name is retained, with
old versions yanked rather than deleted.

Library crates remain publishable independently of the binary. For each release:

1. Review library changes and version bumps, including dependency version pins.
   The release helper bumps changed published workspace dependencies; review its
   diff before confirming the release.
2. Publish changed library versions in dependency order: `aven-protocol`,
   `aven-ai-contract`, `aven-core`, then `aven-host`. Skip versions already
   published. Use `cargo publish --locked -p <package>` for each library.
3. Verify the GitHub release workflow and the library versions on crates.io.
   Retry any failed library publication separately.

`aven-mobile` consumes `aven-core` (and transitively `aven-protocol`) from pinned
Git revisions. `aven-cloud` also consumes `aven-protocol` and `aven-ai-contract`
from Git. Keep library versions and APIs compatible with their consumers.
