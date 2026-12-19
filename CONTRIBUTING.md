# Contributing

Thanks for wanting to improve Aven.

The most helpful way to propose new functionality is to open an issue. You do
not need to prepare a formal proposal. Share whatever context you have, though
concrete use cases, examples, and current workarounds are especially useful.

Small, narrowly scoped pull requests are welcome. Substantial changes are
generally implemented by the maintainer rather than accepted as external pull
requests. Reviewing and integrating a large external change often takes more
time than implementing it directly.

If you would like to see a substantial change, please open an issue. Discussion
helps shape the project and prioritize work, but does not guarantee that a
proposal or pull request will be accepted.

Leave `CHANGELOG.md` to the [release workflow](RELEASING.md). Describe what
changes for users in your commit message. If the impact is easy to miss,
add a trailer at the end of the message, separated from the body by a blank
line. For example,

```text
Changelog: Fix: Copy task text to the local clipboard over SSH.
```

For incompatible changes, use a `Breaking:` trailer and explain what users
need to do to upgrade.

For focused package checks and the full validation gate, see
[TESTING.md](TESTING.md).
