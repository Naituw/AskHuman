---
name: android-release
description: Build, verify, and publish AskHuman Android Direct APK updates via GitHub Releases (joint with desktop v* tags or standalone android-v* hotfix tags).
---

# Android Release

Release boundaries for **AskHuman Android** (`direct` flavor `com.naituw.humaninloop.android`; `play` flavor `com.naituw.humaninloop.android.play` stays verified by `:app:verifyPlayManifest`).

## Versioning & tag contract
- **Joint release with desktop (`vX.Y.Z`)**: `scripts/bump-version.mjs` syncs `android/app/build.gradle.kts` (`defaultVersionName`) alongside `package.json`, `Cargo.toml`, and npm manifests (enforced by `scripts/lint-repo-invariants.mjs`). Pushing tag `vX.Y.Z` triggers `.github/workflows/release.yml`, which builds and signs `AskHuman-android-vX.Y.Z.apk` + `.apk.sha256` and attaches them to the desktop GitHub Release.
- **Standalone Android hotfix (`android-vX.Y.Z.P`, canonical 4-part with `P` in `1..999`)**: Used when shipping an Android-only update between stable desktop releases (e.g. `android-v0.22.1.1` while `package.json` is stable `0.22.1`). Pushing that single annotated tag triggers `.github/workflows/android-release.yml`, which publishes a standalone GitHub Release with `make_latest: false` so desktop `/releases/latest` is untouched while `DirectUpdateChecker` detects `X.Y.Z < X.Y.Z.1 < X.Y.(Z+1)`.
- **Deterministic `versionCode`**: `major * 10_000_000 + minor * 100_000 + patch * 1_000 + androidPatch` (bounds: `major <= 209`, `minor <= 99`, `patch <= 99`, `androidPatch <= 999`; e.g. `0.22.1` -> `2201000`, `0.22.1.1` -> `2201001`, `0.22.2` -> `2202000`). Never manually reset or reuse a lower `versionCode`.

## Signing & credentials
- Permanent release keystore: `~/.config/askhuman-release/android-release.p12` (password stored in macOS Keychain under service `com.naituw.askhuman.android-release`, account `askhuman-release`; never commit keystores, passwords, or real certificate hashes).
- CI secrets in GitHub Actions: `ANDROID_KEYSTORE_BASE64`, `ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS`, `ANDROID_KEY_PASSWORD`, `ANDROID_SIGNING_CERT_SHA256`, and optional `ANDROID_GOOGLE_SERVICES_JSON_BASE64` (enables Firebase FCM when configured).
- Release builds set `ASKHUMAN_REQUIRE_RELEASE_SIGNING=1` and verify signatures with `apksigner` + `aapt2` via `scripts/build-android-release.sh`.

## Standalone release steps
1. Ensure `main` is clean, pushed, and green on `.github/workflows/build.yml` (`android` job included).
2. Choose the next hotfix tag under the current `package.json` base version: inspect `git tag -l 'android-v*'` and pick `android-v<X.Y.Z>.<P+1>` (or `.1` for the first hotfix after `v<X.Y.Z>`).
3. Optional dry-run before tagging: `gh workflow run android-release.yml -f version=<X.Y.Z.P> -f verify_only=true` and verify the run passes `apksigner` + `aapt2`.
4. Create and push ONLY the single annotated tag (never `git push --tags`):
   ```bash
   git tag -a "android-v<X.Y.Z.P>" -m "AskHuman Android v<X.Y.Z.P>"
   git push origin "android-v<X.Y.Z.P>"
   ```
5. Watch `.github/workflows/android-release.yml` finish green (`gh run watch`), then verify `gh release view android-v<X.Y.Z.P>` lists both `AskHuman-android-v<X.Y.Z.P>.apk` and `AskHuman-android-v<X.Y.Z.P>.apk.sha256` and that desktop `/releases/latest` still points to the latest `v*` tag.
