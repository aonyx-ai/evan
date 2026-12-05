# Maintenance Tasks

This crate is Evan's development CLI. It runs the same formatting, lint,
build, and test commands locally and in CI. Applications that use Evan do
not need it. From the repository root, list the available commands:

```shell
mise run rakko -- --help
```

The CLI is built with [Rakko], our internal task runner. It pulls in shared
tasks, and can be easily extended by implementing project-specific tasks in
this crate.

## Tool Pins

Each action declares the tools that it runs, at an exact version. The harness
writes those pins into `.config/mise/conf.d/rakko.toml`, and mise reads that
file next to the root `mise.toml`, which keeps the pins of the toolchains and
of the tools that no action declares. The harness refuses every command except
the help and `doctor` while the generated file or the lockfile of mise does not
match the mounted actions. After a change to the mounted actions, or an update
of Rakko, run the repair and install what it pinned:

```console
mise run rakko -- doctor --fix
mise install
```

## Bundles

The harness mounts two bundles:

- [`aonyx-rakko-baseline`][aonyx-rakko-baseline] carries the formatters and
  the linters for the files that any repository holds, whatever language it is
  written in.
- [`aonyx-rakko-rust-library`][aonyx-rakko-rust-library] carries everything
  that a Rust project runs, and the checks that a published library needs:
  its lowest dependency versions, its minimum supported Rust version, and its
  documentation tests.

The library bundle contains everything that
[`aonyx-rakko-rust-binary`][aonyx-rakko-rust-binary] carries. A harness stops
when two bundles give it two actions of one name, so it never mounts both.

## Commands

### `pre-commit`

The command comes from [`aonyx-rakko-pre-commit`][aonyx-rakko-pre-commit]. It
runs the actions that guard a commit: the formatters first, in the order in
which they rewrite the tree, and then the checks that read what they wrote.
`src/main.rs` gives it the list, and the README of the crate describes what a
run does and when it fails.

```console
mise run rakko -- pre-commit --fix
```

The hook that Git runs before a commit passes `--fix`, so that the formatters
rewrite the files that they can format. A run without the flag reports what a
commit has to repair, and it changes nothing.

The list leaves out the actions that resolve the dependencies of the project
again, such as `check-latest-deps`. Each of them reaches the network and takes
minutes, which belongs in a job and not in front of every commit. A
contributor runs them by name, and CI runs them on every pull request.

The list also leaves out the tests. The tests of the PostgreSQL log need a
running database, and they take more time as they grow. A contributor runs
them with `test-rust`, and CI runs them on every pull request.

## Layout

The package is a workspace of its own, outside the workspace at the root of
the repository, and it carries its own `Cargo.lock`. So a build or a test of
the crates of Evan does not compile the harness and its dependencies. The
Rust actions that the harness mounts find both workspaces, and they check the
harness like any other crate. The binary is named `rakko`, and the package is
named `harness`, because a package that depends on the `rakko` crates cannot
carry that name as well.

The crates of Rakko come from crates.io, and each dependency requires a
release. Renovate moves the requirements, and in its pull request the
`rakko-update` workflow runs `doctor --fix`, which writes the tool pins that
the new releases declare.

[aonyx-rakko-baseline]: https://crates.io/crates/aonyx-rakko-baseline
[aonyx-rakko-pre-commit]: https://crates.io/crates/aonyx-rakko-pre-commit
[aonyx-rakko-rust-binary]: https://crates.io/crates/aonyx-rakko-rust-binary
[aonyx-rakko-rust-library]: https://crates.io/crates/aonyx-rakko-rust-library
[rakko]: https://github.com/aonyx-ai/rakko
