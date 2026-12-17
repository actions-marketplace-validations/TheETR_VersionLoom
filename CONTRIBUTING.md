# Contributing to VersionLoom

Thanks for helping. Bug reports, ideas, docs fixes and code are all welcome.

## Before you start

- **Found a bug?** Open a [bug report](https://github.com/TheETR/VersionLoom/issues/new?template=bug.yml). The `versionloom check` output and your `versionloom.toml` help most.
- **Have an idea?** Open a [feature request](https://github.com/TheETR/VersionLoom/issues/new?template=feature.yml) first, so we can agree on the shape before you write code.
- **Security problem?** Please follow [SECURITY.md](SECURITY.md) instead of opening an issue.
- **Small fix** like a typo or a broken link? Just open a pull request.

## Working on the code

VersionLoom is one Rust crate. You need a recent stable Rust and, for the tests that build jars, a JDK 17 or newer.

```sh
git clone https://github.com/TheETR/VersionLoom
cd VersionLoom
cargo build
cargo test
```

Where things live:

| Path | What it is |
| ---- | ---------- |
| `src/config.rs` | Reading and checking `versionloom.toml` |
| `src/plan.rs` | Deciding which versions to build, and in which jobs |
| `src/build.rs` | Building one version |
| `src/smoke.rs` | Starting a jar on a real server |
| `src/group.rs` | Grouping versions into releases |
| `src/labs.rs`, `src/labs_fabric.rs` | Labs for Paper and for Fabric |
| `src/compat.rs`, `src/table.rs` | The loom card, the badge and the README table |
| `tests/` | Integration tests and small fixture projects |
| `docs/` | The documentation site (VitePress) |

The Self-test workflow builds real projects, downloads real servers and starts them. It runs on every push to your fork as well, so you can see it pass before you open a pull request.

## Pull requests

- Keep one change per pull request, and say what a user would notice.
- Add or update a test for the behaviour you changed.
- Update the docs page that describes it, and add a line under the next version in [CHANGELOG.md](CHANGELOG.md).
- Run `cargo test` before you push.
- Write messages for people: plain words, no internal shorthand.

## Docs

The docs are Markdown files in `docs/`. To see them as the site:

```sh
cd docs
npm install
npm run dev
```

## Code of conduct

Everyone taking part follows the [code of conduct](CODE_OF_CONDUCT.md).

By contributing, you agree that your contribution is licensed under the project's [license](LICENSE).
