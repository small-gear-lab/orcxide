# orcxide

A replacement for [Orca](https://github.com/stablyai/orca) written in Rust with GPUI, aiming at the same features.
Linux with Wayland is the first-class platform.

**Status:** nothing to run yet.

orcxide is an independent project and is not affiliated with or endorsed by the authors of Orca.

## Before anything is published

Run `scripts/check-publishable.sh` (it needs `gitleaks`, `ripgrep` and `python3`). To run it at every commit:

```sh
git config core.hooksPath .githooks
```

Names that must never appear in this repository go in a local file; see `scripts/check-publishable.patterns.example`.

## License

Licensed under either of [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option. Unless you state otherwise, any contribution you intentionally submit for inclusion in this project is licensed as above, without additional terms or conditions.
