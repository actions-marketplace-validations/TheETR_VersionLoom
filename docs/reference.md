# Reference

## Reusable workflow

The workflow `versionloom init` writes calls VersionLoom's reusable workflow, which runs the whole check, build and publish in three jobs:

```yaml
jobs:
  release:
    uses: TheETR/VersionLoom/.github/workflows/versionloom.yml@v3
    secrets: inherit
    # with:
    #   config: versionloom.toml
```

A manual run's `dry_run`, `rebuild` and `legacy` inputs are read from the event, so your workflow need not pass them on. `secrets: inherit` hands it `MODRINTH_TOKEN`, `CURSEFORGE_TOKEN`, `HANGAR_TOKEN` and `DISCORD_WEBHOOK_URL` when they are set; the job that calls it needs `contents: write`.

| Input | Default | Meaning |
|:--|:--|:--|
| `config` | `versionloom.toml` | Path of the project config |
| `dry-run` | `false` | Build, but change no release and send nothing |
| `rebuild` | | Minecraft versions to build again, comma-separated, or `all` |
| `legacy` | | `skip`, `dry-run` or `apply`: label releases made before VersionLoom |
| `runs-on` | `ubuntu-latest` | Runner for every job |
| `versionloom-repository` | `TheETR/VersionLoom` | Where VersionLoom comes from; change it only to try a fork |
| `versionloom-ref` | `v2` | Which VersionLoom; keep it the same as the `@ref` you call the workflow with |

| Output | Meaning |
|:--|:--|
| `has_work` | `true` when the run had anything to build or change |
| `build_count` | Number of build jobs |

To change a step the reusable workflow does not offer, `versionloom init --full` (or `versionloom workflow`) writes the whole workflow with every step spelled out, for you to edit.


## Action reference

Every job calls the same action with a different `command`. The reusable workflow and the one `versionloom workflow` writes already pass the right inputs; this table is for workflows of your own.

| Input | Used by | Meaning |
|:--|:--|:--|
| `command` | all | `check`, `build`, `publish`, `upload`, `table`, `legacy`, `stores`, `modrinth`, `validate` or `version` |
| `config` | all | Path of the project config (default `versionloom.toml`) |
| `rebuild` | check | Minecraft versions to build again, comma-separated, or `all` |
| `plan` | check, publish | The plan file |
| `batch` | build | The matrix entry, as JSON (`toJSON(matrix)`) |
| `out` | build | Folder for the built jars and result files |
| `results` | publish | Folder with the build jobs' output |
| `dry-run` | check, publish, upload, table | Change nothing, only show what would change |
| `apply` | legacy | Change the releases (otherwise a dry run) |
| `token` | all | Token for the GitHub API (default `github.token`) |
| `modrinth-token`, `curseforge-token`, `hangar-token` | upload, check | The stores' tokens, from your secrets |
| `discord-webhook` | publish | Discord webhook URL for `[announce.discord]`, from your secrets |

| Output | From | Meaning |
|:--|:--|:--|
| `has_work` | check | `true` when this run has anything to build or change |
| `build_count` | check | Number of build jobs |
| `matrix` | check | The build jobs, for `strategy.matrix` |

If you keep a copy of VersionLoom in a private repository, the repositories that use it have to be allowed to: in VersionLoom's repository, **Settings → Actions → General → Access → Accessible from repositories owned by the user**.

## Command line

The same binary runs locally. Install it as [Getting started](getting-started#_1-install-the-cli) shows, download it from [Releases](https://github.com/TheETR/VersionLoom/releases), or build it with `cargo build --release`.

| Command | What it does |
|:--|:--|
| `versionloom init [--print] [--force] [--full]` | Reads the project and writes `versionloom.toml` and the workflow. |
| `versionloom check [--rebuild 1.21.4,26.2\|all] [--ci]` | Decides what to build; writes the plan and the Actions outputs `has_work`, `build_count`, `matrix`. `--ci` plans the `[ci]` versions instead. |
| `versionloom build --batch '<json>' [--no-smoke]` | Builds one batch; a failing version does not stop the others. Then runs the server tests of `[smoke]`, unless `--no-smoke`. |
| `versionloom build --all --plan … [--strict]` | Builds every batch of a plan in one go; `--strict` fails if any version failed. |
| `versionloom publish --plan … --results … [--dry-run]` | Creates and updates releases from the results. |
| `versionloom upload [--dry-run] [--all]` | Sends new jars to the stores in `[upload]`; `--all` includes older plugin versions. |
| `versionloom table [--dry-run]` | Updates the compatibility table in the README, and the loom card and badge when `[table]` names them. See [Compatibility card and table](/compatibility-table). |
| `versionloom legacy [--apply] [--before DATE]` | Labels releases from before VersionLoom. |
| `versionloom stores [--strict]` | Checks the tokens in `MODRINTH_TOKEN`, `CURSEFORGE_TOKEN` and `HANGAR_TOKEN`: whose they are and whether they reach the projects in `[upload]`. Reads only. |
| `versionloom labs --jar … [--check 1.8.8,1.12.2] [--api paper\|spigot] [--shims DIR] [--out …] [--strict]` | Rewrites a Paper plugin jar to run on older Minecraft versions and writes its report. See [Labs](/labs). |
| `versionloom labs --platform fabric --jar … --minecraft 1.20.1 [--fabric-api …] [--java 17] [--out …] [--strict]` | Carries a Fabric mod jar to an older Minecraft version and writes its report. See [Labs](/labs#fabric-mods). |
| `versionloom breaks --jar … --minecraft 1.21.5 [--platform paper\|fabric] [--fabric-api …] [--java 21] [--report …]` | API break warnings: lists what the jar uses that this Minecraft version does not have, and exits with 1 when something is missing. See [Adaptive builds](/adapt#for-any-jar-versionloom-breaks). |
| `versionloom modrinth [--all]` | Prints Modrinth-ready metadata of the releases. |
| `versionloom validate` | Reads `versionloom.toml` and reports problems, including unreadable `//#if` blocks. |
| `versionloom preprocess --minecraft 1.20.4 [--target ID\|--paths a,b] [--platform P] [--java N] [--out DIR]` | Applies the `//#if` blocks for one Minecraft version: checks them, or with `--out` writes the files for that version into a folder. See [Preprocessor](/preprocess). |
| `versionloom workflow --uses OWNER/REPO@REF` | Writes the full workflow, every step spelled out. |
| `versionloom version` | Prints the version. |
