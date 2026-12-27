# Protecting the main branch

Configure this rule in **GitHub → Settings → Rules → Rulesets** (or **Branches → Branch protection rules**) for the exact branch name `main`.

## Required policy

- Require a pull request before merging.
- Require the two GitHub Actions checks below:
  - `Rust checks and standalone desktop build`
  - `Pure-Rust ARM64 APK build (zero Kotlin/Java, zero DEX)`
- Require branches to be up to date before merging.
- Block force pushes and branch deletion.
- Do not allow direct pushes to `main`.
- Do not allow bypasses for administrators or repository roles, except a documented emergency process.
- Require at least one approval when an independent reviewer is available. If this is a single-maintainer project, use the required CI checks and keep the PR review/merge decision explicit.

## Important setup notes

1. Open a pull request from a feature branch into `main`.
2. Wait for both required checks to appear at least once. GitHub only offers check names it has observed.
3. Add both check names to the ruleset's required status checks.
4. Save the ruleset and verify that a direct push to `main` is rejected.
5. Keep the release signing secrets in **Settings → Secrets and variables → Actions**. Never store a keystore or password in the repository.

## Release behaviour

After a pull request is merged into `main`, `.github/workflows/android-release.yml` calculates the next patch version from the latest strict SemVer tag (`vMAJOR.MINOR.PATCH`), builds and verifies the signed ARM64 APK, and creates a GitHub Release. The workflow does not push a version-bump commit back to `main`.

The first release is configured to start at `1.1.0` because no GitHub release tags existed when this workflow was introduced. Review that starting point before the first production release.
