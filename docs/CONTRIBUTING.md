# Contributing to NanoCloud

Bug reports, ideas, documentation fixes and pull requests are all welcome.

- **A bug or an idea:** [GitHub Issues](https://github.com/nanocloud-app/nanocloud/issues).
- **A question:** [GitHub Discussions](https://github.com/nanocloud-app/nanocloud/discussions).
- **A security problem:** do not open a public issue, see
  [SECURITY.md](SECURITY.md).

## Getting started

1. Set up Rust and build the project: [BUILDING.md](BUILDING.md).
2. Read [ARCHITECTURE.md](ARCHITECTURE.md), which explains how NanoCloud
   works and how to add an endpoint, a setting, a command or a schema change.
3. [PROJECT_STRUCTURE.md](PROJECT_STRUCTURE.md) says what is in every file.

## Making a change

`main` accepts changes only through a pull request. Fork the repository,
create a branch from `main`, and open the pull request against `main`.

- Follow the style of the code around your change, and keep it small and
  simple.
- Add tests. Unit tests sit next to the code, integration tests are in
  `tests/`.
- Never edit a released file in `migrations/`. Add a new one.
- If you add or update a dependency, commit `Cargo.lock` with it. Only
  permissive licences are allowed ([deny.toml](../deny.toml)).
- Update the documentation when behaviour changes.
- The web interface is plain HTML, CSS and JavaScript without a build step.
  Try changes to it in a browser, on a phone-sized screen too.

## Before you open a pull request

```sh
cargo fmt --all
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo test --locked --all-features
cargo deny check
```

`cargo deny` is installed once, with `cargo install --locked cargo-deny`.

If you changed a script in `packaging/`, also run
[ShellCheck](https://www.shellcheck.net) on it (`sudo apt install shellcheck`):

```sh
shellcheck packaging/*.sh
```

## What CI checks

[ci.yml](../.github/workflows/ci.yml) runs on every pull request. All of it
must pass, with compiler warnings treated as errors in the checks and tests:

| Check | What it does |
|---|---|
| Lockfile | `Cargo.lock` matches `Cargo.toml`. |
| Format & Clippy | `cargo fmt` and `cargo clippy`. |
| Test | `cargo test` on Linux (x64 and ARM64) and Windows (x64). |
| Licences & advisories | `cargo deny`. |
| Packaging scripts | ShellCheck, PowerShell syntax, the systemd unit. |
| Build | All five platforms are built, packaged and checked ([BUILDING.md](BUILDING.md#cross-compiling)). |
| Docker | The container image is built and run. |

CI has no Mac. If you change something specific to macOS and can try it on
one, say so in the pull request.

## Releases

Maintainers only. A release starts when a `v*` tag on `main` is pushed
([release.yml](../.github/workflows/release.yml)).
`packaging/set-version.sh <version>` bumps the version and prints the steps.
A published release cannot be changed, so do not push a tag to try it out.

## Licence

NanoCloud is released under the [MIT licence](../LICENSE), and contributions
are accepted under the same licence.
