# Audit Hardening Design

## Intent

Close the security, consistency, and reliability findings from the full project audit without changing the v0.8.0 product architecture.

## Goals

- Reject unsafe or stale updater payload metadata before extraction or execution.
- Validate every release payload file as a regular non-symlink file with the correct executable mode for binaries.
- Prevent privileged tool resolution from inheriting untrusted `PATH` entries.
- Ensure extraction destinations cannot mix old files with a newly extracted release.
- Keep workflow, README, changelog, and property checks consistent with the pure-Rust v0.8.0 release format.
- Leave legacy cleanup compatibility and the 17-entry sudoers allowlist unchanged.

## Non-goals

- No new release asset format.
- No GUI redesign or feature addition.
- No change to fan control state or curve validation behavior.
- No dependency on shell/Python for verification.

## Approaches

### 1. Validate extraction using Rust and standard tooling

Use Rust filesystem metadata plus a bounded Rust tar parser or strict post-extraction file walk. Reject absolute paths, `..`, symlinks, hardlinks, devices, FIFOs, and unexpected top-level content. Keep `tar -xzf` only if extraction can be verified safely before execution.

### 2. Preserved existing tar extraction plus post-validation

Run SHA-256 verification, extract to a fresh 0700 private directory, then walk and reject unsafe entries. This is smaller but has a TOCTOU window because unsafe entries exist briefly under `/tmp` before post-validation.

I choose approach 1: archive entries must be validated before extraction, and extraction must remain in a private 0700 directory.

## Parts

- Add a Rust tar archive validator that reads the verified gzip archive and checks entry names, types, and total size before extraction.
- Refactor `extract_verified_tarball` to extract into an empty private directory and require exactly the expected top-level directory and required payload files.
- Require `asusfanctl` and `asusfangui` to be regular files, non-symlinks, executable only when required, and owned by the extraction user; `symlink_metadata` remains required for no-follow checks.
- Require all required payload files in the installer to be regular non-symlink files and enforce `0755` on binaries and `0644` on units/templates/icon.
- Resolve privileged system and desktop tools only from explicit absolute standard paths, never fallback to inherited `PATH` for root executions.
- Add test coverage for archive traversal, symlinks, hardlinks, stale destination entries, missing payload files, non-UTF-8 paths, duplicate checksum entries, and no executable mode.
- Update the release workflow guard to validate tarball type and top-level shape, not just `.sh/.py` filenames.
- Remove obsolete v0.8.0 updater `install.sh` implementation and properties if they are no longer part of the public API; retain only backward-compatibility cleanup names for legacy uninstall paths.
- Reconcile README, CHANGELOG, property examples, and specs to describe exactly three v0.8.0 assets: tarball, standalone CLI binary, and SHA256SUMS.

## Constraints

- Preserve the fixed 17-entry sudoers allowlist.
- Preserve SHA-256 verification before extraction.
- Keep no `.sh` or `.py` repository files.
- Keep temporary directories private and 0700.
- Use no new runtime dependency unless the existing dependency graph already provides a safe archive parser; otherwise use Rust standard library APIs plus the existing `tar`/`flate2` dependencies already in the workspace.
