# FarPilot Code Signing Policy

**Status:** SignPath Foundation did not approve the application submitted on 2026-11-15 at this time; the outcome was learned on 2026-11-16. The stated gap was insufficient external public-trust and visibility signals, not a technical-quality or security-readiness finding. Reapplication is possible after broader adoption. The protected `release-signing` Environment is not configured, no signing certificate is active, and no FarPilot certificate profile exists.

**Required future attribution after SignPath approval:**

> Free code signing provided by SignPath.io, certificate by SignPath Foundation

This required policy text records the intended post-approval attribution and does not indicate current SignPath sponsorship or signing.

## Signed scope

The historical application artifact `farpilot-windows-x86_64.exe` is not a stable package. Stable Windows ZIPs require signatures on **both** project-built executables, `farpilot.exe` and `farpilot-host-runner.exe`.

The stable tag workflow checks Authenticode validity, the approved `FARPILOT_WINDOWS_SIGNER_THUMBPRINT` repository variable and a timestamp certificate before packaging. Missing configuration, unsigned files or a mismatched signer stop publication. This verifies signatures; it does not produce them. No production signing step or credentials are configured. Manual build-only checks and unsigned feature-branch previews are not evidence of signing.

Before the first stable tag, obtain provider approval for both files, configure the protected signing job and approved signer, verify a signed rehearsal, and review the resulting archive and manifest against the source commit. Do not tag a preview to test this gate.

For a future application, collect public release history, independent adoption references, current CI results and the review process for both executables. Keep correspondence, private deployment details and signing credentials outside the repository. The [preview receipt](installer-security.md#preview-build-receipts) documents what was built; it does not establish independent adoption or satisfy the signature requirement.

FarPilot does not use this signing process for:

- third-party or upstream binaries;
- user-modified forks;
- pull-request or unmerged-branch artifacts;
- local developer builds;
- Linux or macOS executables;
- files that are not produced from FarPilot's reviewed source and build workflow.

## Source and build requirements

A signed artifact must:

1. originate from the public `Polly2014/FarPilot` repository after the public-readiness gate is approved;
2. be built from a commit reachable from protected `main`;
3. correspond to a reviewed tag whose version matches the workspace Cargo version;
4. be produced by the committed GitHub Actions release workflow;
5. pass formatting, Clippy, tests, installer checks, OpenSSH security integration, and release-asset validation;
6. retain provenance linking source commit, workflow run, signing request, approval, final digest, and GitHub Release.

Pull requests and unmerged branches cannot access signing credentials or request production signatures.

## Team roles

FarPilot is currently a single-maintainer project with no independent human review.

```text
Author: Polly / Polly2014
Reviewer: Polly / Polly2014
Approver: Polly / Polly2014
```

These roles do not imply separation of duties. If SignPath Foundation requires a separate reviewer or approver, production signing remains blocked until a trusted person is added.

A future contributor does not automatically receive any signing role.

## Required future compensating controls

Before production signing can be enabled, the single-maintainer model must be constrained by:

- multi-factor authentication for GitHub and SignPath accounts;
- a protected GitHub `release-signing` Environment with manual approval;
- manual approval of every SignPath signing request;
- signing only reviewed tags whose commits are reachable from `main`;
- least-privilege workflow permissions;
- automated mutation tests for signing and release workflows;
- explicit self-review of signing-policy, workflow, and release-configuration changes;
- failure-closed verification of Authenticode status, certificate subject, Code Signing EKU, RFC3161 timestamp, binary version, and final SHA-256.

None of these SignPath production controls is represented as active today. Because Polly is currently the only maintainer, GitHub Environment self-review prevention cannot be enabled when that Environment is eventually configured. This limitation is disclosed rather than represented as independent approval.

## Artifact integrity and publication

The signed Windows executable is the only Windows artifact that may enter a stable release assembly. The release manifest and SHA-256 are generated after signing and verification.

Published release assets are immutable. FarPilot corrects a defective release with a new patch version and never replaces an asset under an existing tag.

Unsigned SignPath application artifacts are always GitHub prereleases, contain `unsigned` in the filename and release warning, and are excluded from stable installers and `latest.json`.

## Signing and release records

For each signed release, retain public or access-controlled records appropriate to their sensitivity:

- source commit and tag;
- GitHub Actions run;
- SignPath request and approval reference;
- certificate subject and thumbprint;
- timestamp-verification result;
- final SHA-256 and manifest;
- GitHub Release URL.

No signing token, API secret, identity document, or private correspondence is committed to the repository.

## Incident response

If a signing account, certificate, workflow, source commit, or artifact might be compromised:

1. stop new signing and stable publication;
2. revoke or rotate affected credentials;
3. preserve sanitized audit evidence;
4. contact SignPath about request or certificate revocation;
5. withdraw or clearly mark affected releases;
6. publish a GitHub Security Advisory when users may be affected;
7. rebuild and sign a new patch version from a reviewed clean commit.

Security concerns should follow [SECURITY.md](../SECURITY.md).
