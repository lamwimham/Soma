# Versioning, release versions, and tags

Maintained in English.

## Release version source of truth

The desktop release version is one value stored in three files that must always match:

- `Cargo.toml` `[workspace.package] version` — inherited by workspace crates through
  `version.workspace = true`.
- `src-tauri/Cargo.toml` `[package] version` — the standalone Tauri host.
- `src-tauri/tauri.conf.json` `version` — the bundled app/product version.

`python3 scripts/check-release-version.py` verifies the three values are valid SemVer (`1.2.3`
style, no leading `v` in manifests) and equal, that every workspace/local package version in both
`Cargo.lock` files matches, and that `CHANGELOG.md` has a `## v<version>` section. Pass
`--tag vX.Y.Z` to additionally require the tag to match the package version and changelog heading.
The Rust workspace CI and release workflow run this check. Update all three files in the same
change, refresh `Cargo.lock` and `src-tauri/Cargo.lock`, and commit the lockfile updates. Do not
duplicate the release version in UI strings, scripts, or docs.

These are not release versions: `rust-version` (MSRV), protocol/audit/schema format versions, and
plugin manifest fixtures (`plugin-sdk/rust-sdk/tests/fixtures/`).

## SemVer and bump rules

- Use `MAJOR.MINOR.PATCH[-prerelease]`; git tags add a leading `v`.
- Bump **MAJOR** for incompatible product or contract changes, **MINOR** for backward-compatible
  user-visible capabilities/milestone releases, and **PATCH** for backward-compatible fixes,
  documentation, or packaging fixes.
- Pre-releases use `-alpha.N`, `-beta.N`, or `-rc.N` with an increasing sequence. They are
  immutable snapshots; to promote or advance, create the next version rather than moving a tag.
- Feature and bug-fix PRs do **not** bump the release version. The version is bumped only in an
  explicit release-preparation change after the release content is merged or on a release PR.
- The local macOS MVP keeps its current release version between releases; bump it only when
  preparing an installable release.

## Release preparation checklist

1. Choose the next SemVer version from changes since the last tag, or a pre-release version when
   the release is not final.
2. Update all three release version fields together:
   - `Cargo.toml` (`[workspace.package] version`)
   - `src-tauri/Cargo.toml` (`[package] version`)
   - `src-tauri/tauri.conf.json` (`version`)
3. Refresh both lockfiles by running `cargo check --workspace` and
   `cargo check --manifest-path src-tauri/Cargo.toml` without `--locked`, then verify the locked
   checks pass and commit `Cargo.lock` plus `src-tauri/Cargo.lock`.
4. Run `python3 scripts/check-release-version.py`.
5. Update [CHANGELOG.md](../CHANGELOG.md): move `Unreleased` entries into a new
   `## vX.Y.Z - YYYY-MM-DD` (or pre-release) section with linked issues/PRs. Never rewrite a
   released section; correct it in a new entry.
6. Run full validation (`cargo fmt --all -- --check`, `cargo check --workspace --locked`,
   `cargo clippy --workspace --locked -- -D warnings`, `cargo test --workspace --locked`,
   `cargo +1.89.0 check --workspace --locked`) and the Tauri checks
   (`fmt`, `check --locked`, `test --lib`). When packaging locally, verify the artifact name
   (`Soma_<version>_<arch>.dmg`) and the app bundle version match the new value.
7. Open a focused release-preparation PR (for example `Prepare vX.Y.Z release`) and merge it
   after required checks pass.
8. On merged `main`, after required checks pass, create an annotated tag `vX.Y.Z` (or the
   matching pre-release tag) on that commit and push the tag. Tags are immutable: never move,
   delete, or reuse a tag. Further work uses the next version number.
9. The pushed tag triggers `.github/workflows/release-macos.yml`, which validates the tag,
   manifests, lockfiles and CHANGELOG, builds the arm64 app/DMG on GitHub's `macos-15` arm64
   runner, verifies bundle version, architecture, signature, DMG integrity and checksum, and
   publishes the GitHub Release with `Soma_<version>_aarch64.dmg` and its `.sha256` file. The release
   notes are extracted from the matching CHANGELOG section. Never re-run the workflow with a tag that
   points to a different version or commit; use `workflow_dispatch` with an existing tag and
   `publish=true` only to rebuild/replace assets for the same immutable release.

## Cloud macOS release workflow

The workflow is `.github/workflows/release-macos.yml` (`Release macOS`, permissions
`contents: write`).

- **Triggers**: pushing an annotated `v*` tag builds and publishes automatically; manual
  `workflow_dispatch` can run a build-only check on a branch (leave `tag` empty, `publish=false`)
  or republish an existing tag (`tag=vX.Y.Z`, `publish=true`).
- **Validation**: the tag must be annotated, point to a commit on `main`, match the three
  manifests/lockfiles via `scripts/check-release-version.py --tag`, and have a matching CHANGELOG
  heading. UI syntax/Workbench/icon/contract checks run before packaging.
- **Signing**:
  - Default (no secrets): Tauri ad-hoc signs the app (`APPLE_SIGNING_IDENTITY=-`), so the DMG is
    installable after right-click **Open** or removing the quarantine attribute; the release notes
    include that instruction.
  - Developer ID + notarization: configure repository secrets `APPLE_CERTIFICATE` (base64 `.p12`),
    `APPLE_CERTIFICATE_PASSWORD`, `APPLE_SIGNING_IDENTITY`, plus either `APPLE_ID`,
    `APPLE_PASSWORD`, `APPLE_TEAM_ID` or `APPLE_API_KEY`, `APPLE_API_ISSUER`. Tauri then signs and
    notarizes the bundle and DMG; the release notes omit the ad-hoc note.
- **Artifacts**: `Soma_<version>_aarch64.dmg` (from the three release version sources) and
  `Soma_<version>_aarch64.dmg.sha256`, attached to the GitHub Release titled `Soma <version>`.
- **Dry run**: run the workflow manually on a branch; it builds and verifies without publishing,
  then the tag can be created safely after the dry run succeeds.

## Git tags and historical tags

- Release tags are annotated `v<package-version>` tags on merged `main`, created only after
  required checks pass; the tag name, package version, and `CHANGELOG.md` heading must agree.
- The existing `v0.3.0-alpha.1` tag is an immutable historical pre-release snapshot; future
  release tags follow the package-version rule and must not reuse or move it.
