# Evan

Evan is an embeddable event log for Rust applications, backed by PostgreSQL.
It records events and returns them in order without depending on
application-specific types. The [README][readme] describes the project.

## Engineering

Architecture Decision Records (ADRs) in `adrs/` document why the project is
shaped the way it is. [ADR-001][adr-001] defines the process.

- Before you start a task, read the ADRs that relate to it.
- If your task conflicts with an ADR, stop and report the conflict. Do not work
  around the ADR.
- Do not edit an accepted ADR, except to change its status.
- If a task needs a decision that is architectural, cross-cutting, or hard to
  reverse, draft an ADR before you implement the task. Start from
  `adrs/000-template.md`, give it the next free number, and open it in its own
  pull request. A new ADR can also supersede an existing one.

## Language

- Use American English spelling, e.g. "color" not "colour".

## Markdown

- Use title case in headings and titles.
- Always use the Oxford comma.
- Use reference-style Markdown links, not inline links.
- Table cells must be single-line. Markdown does not support multi-line cells;
  each newline starts a new row. Ignore line length limits for table rows.

## Rust

The compiler and the lints in `Cargo.toml` and `.clippy.toml` check much of
how we write Rust, and `lint-stiles` checks more. The rules in this section
cover what the lints cannot check, so a review checks these rules instead.

### Control Flow

- Write a function as a short sequence of named steps. If the function does not
  read like prose, move a step into a function of its own.
- Exit early with `let ... else`. Use `if let` only for a short action without
  an `else`.
- Keep code exhaustive, so that the compiler finds every place that a new
  variant or field must reach. Name every variant in a `match`, also where
  `matches!` is shorter. When you destructure a struct, name every field.
- Use a wildcard arm only for a `#[non_exhaustive]` type from outside the
  workspace. Ask before you write any other wildcard.
- When the value of a variable changes, shadow the variable, such as with
  `let input = input.trim();`. The name stays the same through each stage,
  without a prefix such as `raw_` or `parsed_`.
- Let names and doc comments explain the code. `lint-stiles` rejects a `//`
  comment, so give the reason for an allowed lint in the `reason` of its
  attribute. Put a task in an issue, not in a comment. Delete unused code,
  because Git keeps it.

### Dependencies

- Declare each dependency in the `[workspace.dependencies]` table of the root
  `Cargo.toml`. Then add it to a crate with `{ workspace = true }`. The harness
  in `tools/rakko` is a workspace of its own and declares its own
  dependencies, as the harness of each Aonyx repository does.
- Write each version requirement with three numbers, such as `"3.10.1"`.
  Require the lowest version that still compiles, so that applications keep
  the widest choice of versions. `check-minimal-deps` verifies the floor.
- Comment a dependency entry only when it differs from a plain version, such
  as with `default-features = false` or a Git source. The comment gives
  the reason for this difference. Put what the package does, and why the crate
  needs it, in the commit message.
- After you add a dependency, run `mise run rakko -- check-dependencies`. If
  `deny.toml` does not allow the license of the dependency, add the license in
  the same commit. The file states which licenses we accept.
- Prefer the crates that the other Aonyx repositories use: `typed-fields` for
  newtypes, `bon` for builders, `getset` for getters, and `thiserror` for
  errors.

### Documentation

- Explain why, not only what. For a type, give its design decisions, its
  invariants, and how it relates to other types. For a function, give its side
  effects, what it needs from the caller, and what can surprise a caller. For a
  module, give its role in the system and its key concepts.
- Write for a reader who has no context, and especially no knowledge of the
  conversation that led to the code.
- Write for a consumer of the published crate. The crate does not bundle the
  ADRs, so never refer to one from a doc comment. Document what the API does,
  what it requires of the caller, and how it fails.
- Give each public type an `# Examples` section with an example that compiles.
- Write the summary line of a function in the third person, such as "Returns
  the ...". End every summary line without a period.
- Link an item as ``[`Event`]``. If the link needs a path, give the path in a
  reference line. Then `crate::` and `super::` do not show in the rendered
  docs.
- The README of a crate is the documentation of its crate root, so keep it
  true for a reader on docs.rs.
- Write doc comments with the `/simple-english:simple-english` skill, which
  applies the ASD-STE100 standard for Simplified Technical English.

### Errors

- Define one error enum for each fallible action. Name it after the action and
  its object, such as `AppendEventsError`, not after the component that raises
  it.
- Use struct variants. Put the cause in a field named `source`, and the context
  of the message in named fields. Give a variant only the context that its own
  layer knows.
- Name a variant after the condition and its object, such as `UnknownStream`
  or `StoreUnavailable`, not after the step that failed. Name only what you
  know for certain: a refused connection is `StoreUnavailable`, not
  `StoreDown`.
- If a variant has a `source`, start its message with "failed to ...". If a
  variant has no `source`, its message states the condition. A message
  describes only its own layer, and it leaves the message of its source to the
  chain. Then a reporter that prints the chain shows each layer once.
- Start each error message and each `.context()` message with a lowercase
  letter, such as `"failed to read the event"`. The message can be part of a
  longer chain.
- Derive errors with `thiserror`. Make each error `Send` and `Sync`.
- Keep the types of a dependency out of public signatures, variant fields, and
  `From` impls. Put a cause from a dependency in a named field as text, or in
  `source` as a `Box<dyn Error + Send + Sync>`.
- Return a failure that an operation reports, such as a failed condition, as a
  value and not as an error. Put it in a regular field, not in `source`.

### Modules

- Group the code in modules by what belongs together. In a module with
  submodules, declare the submodules as private. Re-export their public types
  with `pub use self::<submodule>::<Type>`. Then a consumer sees a flat API and
  not the tree of files.
- Keep one public type in each module. Put each related type in a submodule of
  its own.
- Write `self::<module>` for a submodule in each path, also in an import. The
  prefix shows the difference between a submodule and a crate of the same
  name. It also puts the import in the group of local paths.
- Use `pub` only for the API of the crate. If only the parent module uses an
  item, make it `pub(super)`. If a module further away uses it, name the scope
  with `pub(in crate::<path>)`. Use `pub(crate)` only when the nearest shared
  ancestor of the users is the crate root. If an item is hard to scope, the
  modules group the wrong things, so regroup them.
- Import a type at the top of the module. Import a module instead only where
  that is the convention, such as `fmt`. Import inside a function only when a
  `cfg` gates the function. If a `match` is easier to read with the variants of
  its enum imported, import the variants.
- Put the inherent `impl` block immediately after its type. Put the
  `impl Trait for Type` blocks after it, in the alphabetical order of their
  traits.

### Tests

- Sort the tests of a module alphabetically. Separate Arrange, Act, and Assert
  with blank lines.
- Name a test `<function>_<condition>_<result>`, such as
  `kind_with_unrecognized_kind_returns_that_kind`. If the function has only one
  case, leave out the condition. Name a test of a trait bound
  `implements_<trait>`.
- Make one assertion in each test. For several inputs, write the cases of an
  `rstest` test instead of a loop. Then a failure names its case, and each case
  makes one assertion.
- In the Act step, use `.expect()` or `.expect_err()`. In the Assert step, use
  plain `assert!` and `assert_eq!`.
- Test that each public type is `Send`, `Sync`, and `Unpin`, with one test for
  each trait. Then a change that removes one of these traits fails a test, not
  a caller. Also test the behavior that we wrote, such as a builder
  round-trip. A derived trait such as `Eq` needs no test of its own.
- Start a test module with
  `#![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]`.
- Clippy allows `unwrap` and `expect` only in a `#[test]` function or a
  `#[cfg(test)]` module. A helper in `tests/` is neither. Let the helper return
  a `Result`, and leave the unwrap to the test.

### Types

- Wrap a primitive, such as a `String` or an `i64`, in a newtype that
  `typed-fields` generates. Write the newtype by hand only when
  `typed-fields` has no macro for the primitive, such as for bytes. Use a bare
  primitive only at a boundary of the system, such as a request or a row of a
  table.
- Use an enum with named variants instead of a `bool` parameter.
- Keep every field private. If a caller needs the value of a field, add a
  getter with `getset`. Then the type guards its invariants in one place. A
  field can also change its representation, and no caller breaks.
- If a struct has several fields, derive a builder for it with `bon`.
- Put an empty line between the fields of a struct.
- List the derives from the standard library first, in the order `Copy`,
  `Clone`, `Eq`, `PartialEq`, `Ord`, `PartialOrd`, `Hash`, `Debug`, `Default`.
  Put the derives from other crates after them, in the alphabetical order of
  each path as you write it, without regard to case. An example is
  `Builder, Deserialize, getset::CopyGetters, Serialize`.

## Tooling

[Mise] provisions every external tool at the version that `mise.toml` pins.
Run `mise install` once, and activate mise in your shell so that the tools and
the stubs in `bin` reach your `PATH`.

[Rakko] provides the maintenance tasks. `tools/rakko` is the harness of this
repository: a package that mounts the bundles of actions this repository runs,
and that turns each action into a command. Run `mise run rakko` to list the
commands, or `rakko` where mise supplies its environment.

- Add an action by mounting it in `tools/rakko/src/main.rs`, then run
  `mise run rakko -- doctor --fix` and `mise install`. Each action declares the
  tools that it runs, and `doctor --fix` writes their pins into
  `.config/mise/conf.d/rakko.toml`. Rakko installs nothing, and it refuses to
  run a command while those pins do not match the mounted actions.
- The harness is a Cargo workspace of its own, with its own `Cargo.lock`, so
  that a build of the crates does not compile it. The Rust actions still find
  it and check it.
- The harness takes Rakko from crates.io. Renovate moves its releases, and the
  `rakko-update` workflow writes the new tool pins in the same pull request.
- CI enumerates the commands from the help of the harness and runs each one
  whose name starts with `build-`, `check-`, `format-`, `lint-`, or `test-`,
  so a mounted action with one of these prefixes becomes a required check.
- `mise run rakko -- pre-commit` runs the actions that guard a commit, and
  `--fix` lets the formatters repair what they find. The Git hook runs it. It
  does not run the tests, so run `mise run rakko -- test-rust` before you open
  a pull request.
- The tests of `evan-postgres` and `evan-laravel` need a running PostgreSQL
  server. Set `DATABASE_URL` to a user that can create databases, such as
  `postgres://postgres@localhost/postgres`. Each test creates a database of
  its own. `check-latest-deps` and `check-minimal-deps` run the tests as well.

## Version Control

- Never commit directly to `main`, always create a branch or worktree.
- Every commit should be a logical unit of change.
- Every commit must build and pass all checks. Use the harness for
  verification (e.g. `mise run rakko -- pre-commit`).
- Fixes and refactoring should be in separate commits from features.
- Each pull request should have one primary commit with a well-crafted
  message — this is what lands in the Git history. Follow-up fixups within
  the same PR can use simple one-liner messages since they get squashed into
  the primary commit on merge.
- Reuse the commit message as the pull request description, but reflow each
  paragraph onto one line, because GitHub renders every newline as a line
  break. Do not use `gh pr create --fill`.

### Changesets

- A pull request that makes a change that users of the crates notice adds a
  changeset to `.changeset/`. Its [README][changesets] gives the format.
- Write one changeset for each change, not one for each pull request.
- A change that users do not notice needs no changeset. Examples are a test, a
  change to CI, and a change to the documentation of the repository.

### Releases

[Otto] releases the crates. `evan`, `evan-postgres`, and `evan-laravel` are
one release unit, so they release together with one version. An owner runs
`otto release` in a checkout of `main`. The run derives the next version from
the changesets, opens and merges a release pull request, and creates the
GitHub release. The
`publish` workflow then takes the crates to crates.io with trusted publishing.

### Commit Messages

- We use Git as our Version Control System and GitHub to host the code.
- We use pre-commit hooks to verify the changes before committing them.
- We follow this [style guide][git-style-guide] for commit messages:
  - Capitalized, short (50 characters or less) summary in imperative mode
    ("Fix bug", not "Fixed bug")
  - Blank line between summary and body
  - Focus on the "why" — motivation and reasoning — not what changed
  - Minimal formatting or bullet points, plain prose is preferred
  - Full sentences with simple past and present tense
  - Wrap the body at 72 characters
- Write commit messages for a reader that has no prior context and no access to
  the session history.
- Keep commit messages concise. Aim for two or three paragraphs, not more.
- Don't use backticks in commit message titles, but do use them in bodies.
- **Never** write conventional commit messages.
- **Never** add yourself as a co-author.

[adr-001]: adrs/001-adrs.md
[changesets]: .changeset/README.md
[git-style-guide]: https://tbaggery.com/2008/04/19/a-note-about-git-commit-messages.html
[mise]: https://mise.jdx.dev
[otto]: https://crates.io/crates/otto
[rakko]: https://github.com/aonyx-ai/rakko
[readme]: README.md
