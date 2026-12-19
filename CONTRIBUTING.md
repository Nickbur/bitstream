# Contributing

Bug reports, ideas and pull requests are welcome. Write in English, so that everyone can follow, and keep to the
[code of conduct](CODE_OF_CONDUCT.md).

## Bugs and ideas

- Security issues never go into a public issue.
  [Report them privately](https://github.com/Nickbur/bitstream/security/advisories/new); [SECURITY.md](SECURITY.md) says
  what happens then.
- For a bug, the [form](https://github.com/Nickbur/bitstream/issues/new/choose) asks for the version, the system and the
  steps. A bug I can repeat is half fixed.
- Before a pull request that is larger than a fix, open an issue. Then you know that the change fits before you write
  it.
- Left out on purpose: skins, a media library, a second theme and Linux. A pull request that adds one of them won't be
  merged.

## Setting up

[BUILD.md](BUILD.md) has the toolchain for Windows and macOS. `npm install` adds the tools for the checks and turns on
the Git hooks.

`cargo run` starts Bitstream-Dev, a separate app with its own data folder, so it never touches an installed Bitstream.
It needs the native libraries first. `cargo run -- --scenario long` opens it in a prepared state; BUILD.md lists them
all.

## What a good pull request looks like

- It starts from `develop` and goes back to `develop`. `main` gets what has been checked there.
- One focused change, with the reason in the description.
- A change of the window comes with a screenshot.
- Tests travel with the code: new behavior comes with tests, changed behavior updates them. The gate is 80% of the lines
  and regions of all the code and 90% for decoding, the playlist, the equalizer and the spectrum.
- `npm run build` passes: the formatting, the wording, Clippy with warnings as errors, the licenses, the tests and a
  release build. `npm run fix` applies what can be fixed by itself. GitHub runs the same on Windows and macOS for every
  pull request.
- A new crate has a permissive license, or MPL-2.0 and is used unmodified. A native library may be under the LGPL when
  it stays a file of its own. Nothing under the GPL comes in. `cargo deny` checks the crates, and
  `npm run license-check` writes THIRD-PARTY-NOTICES anew.
- Texts in the window and in the docs are short and plain, with characters a keyboard has. `scripts/unslop-check.mjs`
  finds the others.
- Commit messages follow [Conventional Commits](https://www.conventionalcommits.org/) (`type(scope): subject`), and a
  hook checks them.

I read every pull request myself, so an answer can take a while.

## License

Bitstream is under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at the user's option. What you send in for it is
licensed the same way, with no other terms, unless you say so in the pull request.
