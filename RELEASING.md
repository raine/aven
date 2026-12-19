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
file outside the checkout. Pass it to the release helper, for example
`just release --notes "$notes_file" --expect-head "$release_head"` for a
patch. The helper writes the dated section in the release commit. Without
`--notes`, it can promote an existing `## Unreleased` section unchanged
and miss later commits.

## Publish the binary and libraries

`just release` bumps the binary version and creates the GitHub release tag using
`cargo-release --skip-publish`. Additional options, such as `--dry-run` or
`--continue`, are forwarded to the helper. The tag triggers
`.github/workflows/release.yml` to build release binaries and update Homebrew,
Nix, and container distribution. The `aven` package has `publish = false`; its
crates.io name is retained, with old versions yanked rather than deleted.

Library crates remain publishable independently of the binary. For each release:

1. Review library changes and version bumps, including dependency version pins.
   The release helper bumps changed published workspace dependencies; review its
   diff before confirming the release.
2. Publish changed library versions in dependency order: `aven-protocol`,
   `aven-ai-contract`, `aven-core`, then `aven-host`. Skip versions already
   published. Use `cargo publish --locked -p <package>` for each library.
3. Verify the GitHub release workflow and the library versions on crates.io.
   To resume the binary release, use `just release --continue`; retry any failed
   library publication separately.

`aven-mobile` consumes `aven-core` (and transitively `aven-protocol`) from pinned
Git revisions. `aven-cloud` also consumes `aven-protocol` and `aven-ai-contract`
from Git. Keep library versions and APIs compatible with their consumers.
