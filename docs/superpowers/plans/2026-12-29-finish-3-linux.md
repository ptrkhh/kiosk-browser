# Finish 3: Ubuntu 24.04 and 26.04 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** One `.deb` that installs, starts and can be used on Ubuntu 24.04 and 26.04 PCs.

**Architecture:** The package is built on Ubuntu 24.04, the older of the two, and tried on both in a
virtual PC with a screen and a touch device. That covers what the other tests cannot: start at boot,
the screen, touch, the staff exit and an update.

**Tech Stack:** the existing package scripts, QEMU/KVM on GitHub's runners, Python's standard library.

**Spec:** docs/superpowers/specs/2026-12-29-finish-design.md

## Global Constraints

- Ubuntu 24.04 and 26.04, x86-64. Debian 12 and Ubuntu 22.04 are dropped.
- No secret in the package or in a log.
- The package never changes the settings in `/etc/kiosk`.

## Review Focus

- A PC with Ubuntu Desktop: its login screen must not fight with the kiosk for the screen.
- An update of the package while the kiosk runs: the settings stay, the kiosk comes back.
- The staff exit: the kiosk stays closed, and starts again after a restart of the PC.
- The app is killed: it comes back by itself.
- Removing the package: no kiosk service stays behind.

### Task 1: a virtual PC as the failing test

**Files:** Create `packaging/linux/test-vm.py`; modify `.github/workflows/build.yml`.

**Interfaces:** Produces `test-vm.py --image IMG --deb DEB --screens DIR`, exit 0 when every check passes.

- [ ] The virtual PC installs the package with `apt`, passes `container-assertions.sh`, gets settings as the guide says, and restarts.
- [ ] Checks: the page is requested after the restart and is on the screen; touching a field opens the on-screen keyboard and a key types into the page; killing the app brings it back; reinstalling keeps the settings; seven taps and the PIN end the kiosk and it stays off; the recipe for an account of its own works; `apt purge` removes the service.
- [ ] Run on both versions. Expected: fails where the package or the guide is wrong for Ubuntu.

### Task 2: package, guide and workflows

**Files:** `packaging/linux/{build-deb.sh,kiosk.service,lockdown.md,DEBIAN/*}`, `.github/workflows/*.yml`, `README.md`, `docs/testing/linux-hardening-checklist.md`.

- [ ] Build on Ubuntu 24.04. Take the version from `Cargo.toml` instead of three fixed copies.
- [ ] Make the package in `build.yml`, so every pull request tests the same file that a release ships.
- [ ] Run the smoke tests on 24.04 and 26.04.
- [ ] Guide: Ubuntu instead of Debian; install; Ubuntu Desktop; an account of its own as a drop-in file.
- [ ] Task 1's test passes on both versions.
