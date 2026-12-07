# Releasing Ember Code

Releases are GitHub Releases on this repository. They are also what the in-app updater installs, so **publishing a release ships it to every user on that channel**. Publishing is always a manual step by the repository owner.

## One-time setup: the update signing key

The updater only installs packages listed in an `update-manifest.json` signed with the release key. The public half is compiled into the app; the private half never leaves the owner and GitHub Actions secrets.

1. Generate the key pair on a trusted machine, **outside the repository**:
   ```sh
   cargo run -p ember-updater --bin ember-release -- keygen D:/secure/ember-update-signing.key
   ```
   It prints the public key (64 hex characters) and refuses to overwrite an existing key file.
2. Back up the private key file somewhere safe and offline. If it's lost, existing installs can't verify future updates. If it leaks, someone could sign malicious updates, so rotate it (step 5).
3. Add the private key as a repository secret named `EMBER_UPDATE_SIGNING_KEY`:
   ```sh
   gh secret set EMBER_UPDATE_SIGNING_KEY -R Domin-Studio/Ember-Code < D:/secure/ember-update-signing.key
   ```
4. Commit the public key as the only line of `crates/ember-updater/update-key.pub` (a `#` comment line above it is fine).
5. **Rotation:** add the new public key as a second line, ship one release signed with the *old* key that contains both, switch the secret to the new key, then remove the old line in a later release.

Builds without `update-key.pub`, and all builds from source, never update themselves (`EMBER_OFFICIAL_BUILD` is only set by the release workflow).

## Cutting a release

1. Run `python3 scripts/changelog.py assemble` to move the entries in `changelog.d/` into *Unreleased*, update `version` in the root `Cargo.toml` (`[workspace.package]`), and move the `CHANGELOG.md` entries from *Unreleased* to the new version. Merge that via a pull request.
2. Tag the merge commit and push the tag:
   ```sh
   git tag v0.2.0 && git push origin v0.2.0
   ```
   A tag with a pre-release suffix (`v0.3.0-beta.1`) becomes a GitHub pre-release and is offered only on the `preview` channel.
3. The **Release (draft)** workflow builds Windows and Linux binaries with `EMBER_OFFICIAL_BUILD=1`, writes `update-manifest.json` (version, SHA-256 and size per platform), signs it, verifies the signature against the key in `update-key.pub`, and creates a **draft** release with all files attached.
4. Download the draft's binary, run it, and check the release notes.
5. Press **Publish** on GitHub. Only then do the updater and the Releases page offer it.

## What the updater checks (for reviewers)

- It reads only published releases (the GitHub API hides drafts from unauthenticated clients) and only versions newer than the running one.
- The manifest signature must verify with an embedded key, and the signed version must equal the tag.
- `min_from_version` (optional, `--min-from` in `ember-release manifest`) forces older installs to update manually.
- The downloaded file must match the signed size and SHA-256. Otherwise it is deleted.
- Installing renames the running executable to `ember.exe.old` and puts the new one in place. If the new version is started 3 times without running for 10 seconds or quitting cleanly, the old one is restored automatically.

## Platform status

| Platform | Built by the workflow | In-app update tested |
|---|---|---|
| Windows x86-64 | yes | apply/rollback logic tested, including replacing a running `.exe`; no end-to-end test against a real release yet (none published) |
| Linux x86-64 | yes | unit tests only; the GUI hasn't been run on Linux yet |
| macOS | no | — |
