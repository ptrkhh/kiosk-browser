# Finish 6: Release 0.2.0 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** A public test version, 0.2.0, with one file per kind of device and a checklist for real ones.

**Spec:** docs/superpowers/specs/2026-12-29-finish-design.md

## Global Constraints

- The tag must be the version in `Cargo.toml`, and the QR page must point at the same version.
- The app is signed with the owner's key; a release with another key must fail.
- No secret in a file of the release.

### Task 1: release workflow, version and texts

**Files:** `.github/workflows/release.yml`, `Cargo.toml`, `docs/release-notes.md`, `docs/testing/real-device-checklist.md`, `README.md`.

- [ ] Files: `kiosk-windows-x64.zip`, `kiosk_0.2.0_amd64.deb`, `kiosk-android.apk`, `kiosk-android-setup.zip`, `SHA256SUMS`.
- [ ] `endurance` is green on `main`, then a dry run of `release` is green.

### Task 2: publish

- [ ] Tag `v0.2.0` on `main`. The release is public and marked as a test version.
- [ ] Download every file from the release page and check it: checksums, signature of the app, contents of both zips.
