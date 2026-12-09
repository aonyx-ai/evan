# Changesets

Each file in this directory is a changeset: one change that the next release
of Evan ships. A pull request that makes a change that users of the crates
notice adds a changeset for it.

The crates `evan`, `evan-postgres`, and `evan-laravel` release together with
one version, so this directory holds the changesets of all three. A release
turns the changesets into the next version and into a section of
`CHANGELOG.md`, and then it removes them.

A changeset is a Markdown file with TOML front matter between two lines of
`+++`, and nothing below it:

```markdown
+++
category = "Fixed"
title = "`migrate` of evan-postgres releases its lock after an error"
+++
```

- `category` is one of the categories of [Keep a Changelog]: `Added`,
  `Changed`, `Deprecated`, `Removed`, `Fixed`, or `Security`. Before 1.0,
  `Changed` and `Removed` move the minor version, and each other category
  moves the patch version.
- `title` is a short description of the change for a user of the crates. It
  becomes the entry in the changelog. If the change concerns one crate, give
  the name of that crate or of the item that changes.

The name of the file can be any name that ends in `.md`, such as a short form
of the title. The release reads every such file of this directory except this
`README.md`.

[keep a changelog]: https://keepachangelog.com/en/1.1.0/
