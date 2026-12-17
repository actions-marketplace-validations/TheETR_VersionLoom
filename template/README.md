# Example

A starting point for a Minecraft plugin and mod that is released for **every Minecraft version** by
[VersionLoom](https://github.com/TheETR/VersionLoom): a Paper plugin for servers from 1.13 up and a
Fabric mod for 1.18.2 up. Each day VersionLoom checks for new Minecraft, Paper and Fabric versions,
builds what is missing, starts every new jar on a real server and makes one GitHub release per group of
Minecraft versions that share the same jar.

## Use this template

1. Press **Use this template → Create a new repository** on GitHub.
2. In the new repository open **Settings → Actions → General** and, under **Workflow permissions**,
   choose **Read and write permissions** so the workflow can make releases.
3. Rename things: `rootProject.name` in `settings.gradle`, `name` in `versionloom.toml`, the
   `com.example` packages, `plugin.yml` and `fabric.mod.json`. The `if:` line in the workflow only
   keeps the template itself from releasing; you can delete it.
4. Open **Actions → Release → Run workflow** with **dry_run** on. The summary lists every release it
   would make. Run it again without dry_run to make them.

Raise `mod_version` in `gradle.properties` and push to release the new version for every Minecraft version.

## What is where

| Path | What it is |
| --- | --- |
| `paper/` | The Paper plugin: one jar for Paper, Spigot, Purpur and Folia from 1.13 up. |
| `fabric/` | The Fabric mod's code, built here for Minecraft 26.1 and newer. |
| `fabric-legacy/` | Builds the same code for 1.18.2 to 1.21.11, which are obfuscated. |
| `versionloom.toml` | What VersionLoom builds, tests and releases. |
| `.github/workflows/versionloom.yml` | The workflow: daily, on push and by hand. |

## Build on your own machine

```sh
./gradlew build
```

The jars land in `paper/build/libs/`, `fabric/build/libs/` and `fabric-legacy/build/libs/`. A build on your
own machine compiles every `//#if` block as it is in the file; `versionloom preprocess --minecraft 1.20.4 --out build/pre`
shows the sources as VersionLoom builds them for that version. To build the
mod for another Minecraft version, pass the values the way VersionLoom does:

```sh
./gradlew :fabric-legacy:build -Pminecraft_version=1.20.4 -Pjava_version=17 -Pfabric_api_version=<the Fabric API version for 1.20.4>
```

## Publish to Modrinth and CurseForge

Fill in the `[upload]` part of `versionloom.toml` and add your tokens as repository secrets named
`MODRINTH_TOKEN` and `CURSEFORGE_TOKEN`. See [Uploads](https://theetr.github.io/VersionLoom/uploads).

## License

The template is [MIT No Attribution](LICENSE): use it for anything, no credit needed. Replace it with
your own license.
