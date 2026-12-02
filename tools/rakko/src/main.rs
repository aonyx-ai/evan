//! The maintenance commands of this repository
//!
//! This binary is the harness of this repository: the one place that states
//! which maintenance actions run here. It mounts the bundles that this
//! repository uses, and the command line that it builds turns each of them
//! into a command. A bundle carries a set of actions that projects adopt
//! together, so the harness names the bundle instead of each action in it.
//!
//! Each action pins the tools that it runs, and `doctor --fix` writes the pins
//! of the mounted actions into the generated mise file,
//! `.config/mise/conf.d/rakko.toml`. The root `mise.toml` supplies the
//! toolchains.
//!
//! It also mounts commands, for a maintenance activity that no single action
//! describes. A command comes from a crate, as an action does, and this file
//! names it. When a command runs actions, this file names those actions as
//! well and gives them to the command.
//!
//! Run it with `mise run rakko`, or with `rakko` where the environment
//! supplies the shortcut.

use std::process::ExitCode;

use aonyx_rakko_format_json::FormatJson;
use aonyx_rakko_format_markdown::FormatMarkdown;
use aonyx_rakko_format_rust::FormatRust;
use aonyx_rakko_format_toml::FormatToml;
use aonyx_rakko_format_yaml::FormatYaml;
use aonyx_rakko_lint_github_actions::LintGitHubActions;
use aonyx_rakko_lint_markdown::LintMarkdown;
use aonyx_rakko_lint_rust::LintRust;
use aonyx_rakko_lint_toml::LintToml;
use aonyx_rakko_lint_yaml::LintYaml;
use aonyx_rakko_pre_commit::PreCommit;
use rakko::Bundle;

/// Builds the command line of this repository and runs it
///
/// The exit code of the process is the exit code of the command that ran.
///
/// Evan publishes a library, so the harness mounts the library bundle beside
/// the baseline. The library bundle contains everything that the binary bundle
/// carries, and it adds the checks that a published library needs: its lowest
/// dependency versions, its minimum supported Rust version, and its
/// documentation tests. A harness stops when two bundles give it two actions of
/// one name, so it never mounts both.
fn main() -> ExitCode {
    let pre_commit = PreCommit::new(actions_that_guard_a_commit());

    rakko_cli::builder()
        .mount(aonyx_rakko_baseline::bundle())
        .mount(aonyx_rakko_rust_library::bundle())
        .mount(pre_commit)
        .run()
}

/// Returns the actions that guard a commit
///
/// The list is shorter than the list that the harness mounts. An action such
/// as `check-latest-deps`, which resolves the dependencies of the project
/// again, belongs in CI and not in front of every commit.
///
/// The list also leaves out the tests. The tests of the PostgreSQL log need a
/// running database, and they take more time as they grow. A contributor runs
/// them with `test-rust`, and CI runs them on every pull request.
///
/// The pre-commit command runs the actions that write before the actions that
/// read, so the list needs no order between the two. A formatter that a
/// project adds can overlap with these in the files that it writes, and then
/// the last formatter that writes a file decides its content.
fn actions_that_guard_a_commit() -> Bundle {
    Bundle::default()
        .with(FormatJson)
        .with(FormatMarkdown)
        .with(FormatYaml)
        .with(FormatToml)
        .with(FormatRust)
        .with(LintGitHubActions)
        .with(LintMarkdown)
        .with(LintRust)
        .with(LintToml)
        .with(LintYaml)
}
