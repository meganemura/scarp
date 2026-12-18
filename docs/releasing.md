# Releasing

A release publishes the gems to RubyGems, then creates the `v<version>` tag and the GitHub Release.
`.github/workflows/release.yml` does all three.
Nobody pushes a `v*` tag or runs `gem push` by hand.

A release is four gems of one version: one per platform with a binary (see [gem.md](gem.md)), and the gem of the `ruby` platform.
CI builds and tests them on the release commit; the release pushes those same files.

## Cut a release

1. Write one commit that sets `VERSION` in `lib/scarp/version.rb` to the new version and renames `## [Unreleased]` in `CHANGELOG.md` to `## [<version>]`.
2. Land the commit on `main` through `queue`, as any other change lands.
3. The push to `main` starts the Release workflow.
   The `check` job reads the version and stops with nothing to do when the tag `v<version>` exists.
   Otherwise it reads the `## [<version>]` section of `CHANGELOG.md`, and fails when that section is missing or empty, before anything is published.
   The `test` job then runs `.github/workflows/ci.yml` on the commit.
   Its `native` jobs build the binary of each platform on a runner of that platform, build the gem around it, and run the installed gem; its `ruby-platform` job builds the gem with no binary.
   Each keeps its gem as an artifact of the run.
4. Approve the `release-approval` environment when the `approve` job asks for it.
   It asks as soon as `check` passes, while the tests run, so the approval can come before they end.
   The `publish` job starts once both the tests and the approval have passed; a failed test skips it, however early the approval came.
   It downloads the four gems, checks that each is there, and pushes them to RubyGems with trusted publishing: the platform gems first, the `ruby` gem last, so a supported platform never meets a version that has only the gem with no binary.
5. The `release` job creates the tag on the released commit and a GitHub Release whose notes are the `CHANGELOG.md` section.

The first version is the one `lib/scarp/version.rb` already holds, 0.1.0.
The commit that renames `## [Unreleased]` to `## [0.1.0]` does not change `version.rb`, so its push starts nothing.
Start that release by hand from `main`: in the Actions tab, open Release and choose Run workflow on `main`, or run `gh workflow run release.yml --ref main`.
Give that run the RubyGems.org id of the account that will own the gem in the `rubygems-owner` input, as the account's Pending Trusted Publishers page shows it.
RubyGems needs the id only to create the gem, so a later release starts from its push and sends no owner.
A run on any other branch stops at `check`.

When a job fails, rerun the failed jobs.
A push of a version that RubyGems already has is skipped, and a GitHub Release that exists gets its notes updated.

The binary's version is not checked against the gem's: `Cargo.toml` keeps `0.0.0` and `publish = false`, because the crate is not published.

## One-time setup

Do these in this order, before the first release.

### Make the repository public

On GitHub Free, Pro, and Team plans, an environment's required reviewers work only in a public repository.
The `release-approval` environment needs them, so make the repository public first.

### Actions

The workflows use only actions made by GitHub (`actions/*`) and `ruby/setup-ruby`, each pinned to a full commit SHA, and they install Rust with `rustup` in a step.
So the repository's Actions settings can allow only GitHub's actions and `ruby/setup-ruby@*`, and require actions pinned to a full SHA.

### The GitHub environment

1. In the repository's Settings, open Environments and create two environments, `release-approval` and `release`.
2. Under Required reviewers of `release-approval`, add the owner.
   `release` has no reviewers: its job holds the RubyGems token and starts only after the tests and the approval, so a second approval would only make the owner wait for the tests.
3. Under Deployment branches and tags of each, choose Selected branches and tags and add the branch `main`.
   A push and a manual run both run the jobs from `main`, so a rule for `v*` tags alone blocks every release.

### The trusted publisher on RubyGems

The gem does not exist on RubyGems before the first release, so register a pending trusted publisher.
After the first successful push, RubyGems turns it into the gem's trusted publisher and adds the account as the gem's owner.
One publisher covers every platform gem of the name.

1. Sign in to RubyGems and open https://rubygems.org/profile/oidc/pending_trusted_publishers.
2. Choose Create and enter these values:

   | Field | Value |
   | --- | --- |
   | RubyGem name | `scarp` |
   | Trusted publisher type | GitHub Actions |
   | Repository owner | `meganemura` |
   | Repository name | `scarp` |
   | Workflow filename | `release.yml` |
   | Environment | `release` |

   Leave the workflow repository fields empty: the workflow lives in this repository.
3. Choose Create Pending trusted publisher.

A rename of the workflow file, of the environment, or of the repository breaks publishing until the publisher on RubyGems is changed to match.
