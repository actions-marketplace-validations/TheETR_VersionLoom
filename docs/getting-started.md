# Getting started

VersionLoom runs in GitHub Actions. You add one config file and one short workflow to your repository; from then on it checks once a day what Mojang and the loaders have published, builds what is missing and keeps your Releases page in order.

There are two ways in.

## A new project: use the template

[VersionLoom-Template](https://github.com/TheETR/VersionLoom-Template) is a ready project with a Paper plugin (1.13 and up, Folia too) and a Fabric mod (1.18.2 and up), already set up for VersionLoom. Press **Use this template**, follow its README, and your first run releases it for every version.

## An existing project: `versionloom init`

### 1. Install the CLI

::: code-group

```sh [Linux, macOS, Termux]
curl -fsSL https://raw.githubusercontent.com/TheETR/VersionLoom/main/install.sh | sh
```

```powershell [Windows]
irm https://raw.githubusercontent.com/TheETR/VersionLoom/main/install.ps1 | iex
```

```sh [Cargo]
cargo install --git https://github.com/TheETR/VersionLoom --locked
```

:::

The scripts download the binary for your system from the latest release and check it against the release's `SHA256SUMS.txt`. Set `VERSIONLOOM_VERSION` to pick a release, or `VERSIONLOOM_DIR` to pick where it goes.

### 2. Run it at the root of your project

```sh
versionloom init
```

It reads your Gradle or Maven build and the `plugin.yml`, `paper-plugin.yml`, `velocity-plugin.json`, `fabric.mod.json`, `quilt.mod.json` or `mods.toml` in each project, and writes two files:

- **`versionloom.toml`**: one `[[target]]` per plugin or mod it found, with its build command, where the jar lands and the oldest Minecraft version it supports. Lines it could not work out are marked `TODO`.
- **`.github/workflows/versionloom.yml`**: your triggers (daily, on push, by hand) and one job:

```yaml
jobs:
  release:
    uses: TheETR/VersionLoom/.github/workflows/versionloom.yml@v3
    secrets: inherit
```

`versionloom init --print` only shows the files. Read the config, fix the `TODO` lines, and check it:

```sh
versionloom validate
```

### 3. Let the workflow write releases

In your repository, open **Settings → Actions → General → Workflow permissions** and choose **Read and write permissions**.

### 4. Try it, then run it

Commit both files and push. Open **Actions → Release → Run workflow** with **dry_run** on: the run summary lists every release it would make and every jar it would build. Run it again without dry_run. That first run builds every version; after it, the daily check usually ends within seconds.

## Keeping it up to date

`@v3` follows every VersionLoom 3.x release, so fixes and what new Minecraft versions need arrive by themselves. A new major version only comes with a change you have to make, and its release notes say which.

### Moving from v2 to v3

Change the one `uses:` line in `.github/workflows/versionloom.yml` to `@v3` and commit it:

```yaml
    uses: TheETR/VersionLoom/.github/workflows/versionloom.yml@v3
```

If your workflow passes `versionloom-ref: v2`, change it to `v3`, or remove it. A workflow written with `versionloom init --full` calls `TheETR/VersionLoom@v2` in each step: change each one to `@v3`.

One thing works differently, and it is why this is a new major version: **a version that does not build is no longer simply left out.** VersionLoom now [adapts](adapt): it checks the jar of the nearest version that did build against the version that failed, and uses it there when everything it calls exists. The release notes say so for each version, and the server test still has to pass. To keep the old behaviour, add this to `versionloom.toml`:

```toml
[adapt]
enabled = false
```

What v3 adds:

- [Adaptive builds](adapt): a broken build falls back to a jar that fits, checked call by call.
- [API break warnings](adapt#api-break-warnings): when nothing fits, the run says exactly which calls, fields, events and mixins the new Minecraft version no longer has. `versionloom breaks` does the same for any jar.

Coming from v1? The section below lists what v2 added; with v3 you get all of it.

### Moving from v1

A workflow that calls `@v1` stays on 1.x and never gets a newer major version by itself. To switch, change the one `uses:` line in `.github/workflows/versionloom.yml` and commit it:

```yaml
    uses: TheETR/VersionLoom/.github/workflows/versionloom.yml@v3
```

If your workflow also passes `versionloom-ref: v1`, change it to `v3`, or remove it. A workflow written with `versionloom init --full` calls `TheETR/VersionLoom@v1` in each step: change each one to `@v3`, and for Discord posts add `discord-webhook: ${{ secrets.DISCORD_WEBHOOK_URL }}` to the publish step. `versionloom init --full --force` writes it all anew instead.

Your releases stay as they are. What v2 added, all of it optional (and see above for what v3 changes):

- [Preprocessor](preprocess): `//#if MC >= 1.20.5` blocks in your sources, switched for each version before it is built.
- [Commands and expected text](server-test#commands-and-expected-text) in the server test, to check that your plugin works, not only that it loads.
- [Your changelog](announce) in every release and store upload, and a [Discord](announce#discord) post for new releases.
- [Labs](labs): Paper plugins on Minecraft versions older than their API, down to 1.8.8.

## What next

- [Configuration](configuration): every key of `versionloom.toml`.
- [Platforms](platforms): what each loader needs, and how VersionLoom knows a Minecraft version is ready for it.
- [Server test](server-test): start each jar on a real server before it is released.
- [Uploads](uploads): send the same jars to Modrinth, CurseForge and Hangar.
