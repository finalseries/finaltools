# FinalTools

A native desktop utility for Windows, written in Rust.

## Status

Early development. Nothing is released yet.

## How this repository is built

- Behaviour is defined in [`specs/`](specs/). The implementation is written from those specifications,
  this repository and the dependencies in the lockfile.
- Questions the specifications do not answer are recorded in [`specs/GAPS.md`](specs/GAPS.md).
- Every pull request into `main` runs two checks, `cleanroom-diff` and `cleanroom-deps`, from
  [cleanroom-ai](https://github.com/finalseries/cleanroom-ai). The scripts and their policy are in
  [`.github/cleanroom/`](.github/cleanroom/); the dependency license policy is in [`deny.toml`](deny.toml).
- The rules for coding agents working here are in [`AGENTS.md`](AGENTS.md).

## License

Licensed under either of

- Apache License, Version 2.0 ([`LICENSE-APACHE`](LICENSE-APACHE))
- MIT license ([`LICENSE-MIT`](LICENSE-MIT))

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in the work
by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms
or conditions.

Gate smoke test line. This pull request is closed without merging.
