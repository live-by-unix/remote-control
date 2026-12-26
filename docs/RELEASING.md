# Releasing

Remote-Control releases are produced entirely by GitHub Actions — never
build release artifacts locally and upload them by hand.

## Cutting a release

1. Ensure `main` is green (CI must pass).
2. Update `CHANGELOG.md` and bump `version` in the workspace
   `Cargo.toml` (all crates share `1.0.0`-style versioning; keep them in
   sync).
3. Commit, then tag:

   ```sh
   git tag -a v1.0.0 -m "Remote-Control v1.0.0"
   git push origin v1.0.0
   ```

4. The `release` workflow builds every target, generates `SHA256SUMS.txt`,
   and creates the GitHub Release with generated notes.
5. Verify each artifact downloads and the checksums match before
   announcing.

## Targets

| Runner | Target | Artifact |
| ------ | ------ | -------- |
| macos-14 | `aarch64-apple-darwin` | `.tar.gz` |
| macos-13 | `x86_64-apple-darwin` | `.tar.gz` |
| ubuntu-22.04 | `x86_64-unknown-linux-gnu` | `.tar.gz` |
| ubuntu-22.04-arm | `aarch64-unknown-linux-gnu` | `.tar.gz` |
| windows-2022 | `x86_64-pc-windows-msvc` | `.zip` |

Windows ARM64 is intentionally not built (see CHANGELOG known
limitations). Linux binaries target `x86-64-v3`; if that's a problem
for older hardware, document it and consider a `baseline` build.

## Artifact contents

Unix archives contain the `remote-control` binary plus `LICENSE` and a
short `INSTALL.md`. Windows zips contain `remote-control.exe`, `LICENSE`,
`INSTALL.md`. The binary embeds the entire frontend — no extra files
needed at runtime.

## Checksums

The workflow emits `SHA256SUMS.txt` covering every artifact; it is
attached to the release. Users verify with `shasum -a 256 -c` (macOS /
Linux) or `certutil -hashfile` (Windows).

## Release notes template

Generated notes include: highlights from the changelog, install
one-liner, per-platform download table, checksums link, and known
limitations. Keep the "Supported Devin CLI versions" line accurate —
currently tested against Devin CLI 3000.12.x.

## Hotfixes

Tag `v1.0.1` etc. Patch releases only; no force-pushing tags. If a
release is broken, mark it "Latest" off in GitHub and cut a new patch —
do not delete artifacts that users may have downloaded.
