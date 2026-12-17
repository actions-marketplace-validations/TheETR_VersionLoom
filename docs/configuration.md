# Configuration

`versionloom init` writes a first `versionloom.toml` for your project. This page shows ConfigStackMC's config, with every key it uses. Everything under `[release]` is optional and shows the defaults.

```toml
name = "ConfigStackMC"                     # used in titles and file names

[version]                                  # where the plugin version comes from
file = "build.gradle"
pattern = "version\\s*=\\s*'([^']+)'"      # or: value = "1.1.0"

[minecraft]
minimum = "1.13"                           # optional; maximum and exclude = [...] too

[release]                                  # all optional, these are the defaults
title = "{{name}} v{{version}}, MC {{span}}{{latest}}"
latest_label = " (latest)"
tag = "v{{version}}-mc{{first}}"
version_number = "{{version}}+mc{{first}}"
asset = "{{name}}-{{version}}-{{target}}-mc{{range}}.jar"
batch_size = 8                             # Minecraft versions per build job
max_builds_per_run = 0                     # cap a huge backfill per run; 0 = no cap
changelog = "CHANGELOG.md"                 # its part for each plugin version goes into the release notes (default: none)

[[note]]                                   # extra text on releases whose versions match
when = "<1.20.5"
text = "Before Minecraft 1.20.5 a slot holds at most 64 items."

[[target]]
id = "paper"
platform = "paper"                         # paper | folia | velocity | fabric | quilt | neoforge | forge | any
build = "once"                             # once | per-version
label = "Paper, Spigot or Purpur server"
install_to = "plugins/"
loaders = ["paper", "spigot", "bukkit", "purpur", "folia"]
minimum = "1.13"
jdk = 21
command = "./gradlew :paper:jar"
artifact = "paper/build/libs/*-paper.jar"
requirements = "Works on servers from Minecraft 1.13 up."

[[target]]
id = "fabric"
platform = "fabric"
build = "per-version"
label = "Fabric"
install_to = "mods/"
minimum = "1.14.4"
fabric_api = true                          # needs Fabric API for that exact version
wait_days = 14                             # how long a new hotfix may wait for it
jdk = "game"                               # the Java version Minecraft needs...
jdk_min = 21                               # ...but compile with at least this JDK
run_jdk = 25                               # also install this JDK and run the build tool on it
command = "./gradlew :{{project}}:build -PminecraftVersion={{minecraft}} -PfabricApiVersion={{fabric_api}} -PfabricLoaderVersion={{fabric_loader}} -PjavaVersion={{java}}"
artifact = "{{project}}/build/libs/*.jar"
exclude = ["*-sources.jar", "*-dev.jar"]
patch = "fabric.mod.json"                  # rewrite depends.minecraft for shared releases ("mods.toml" for NeoForge and Forge)

[[target.variant]]                         # values that depend on the Minecraft version
when = ">=26.1"
project = "fabric"
[[target.variant]]
when = "<26.1"
project = "fabric-legacy"
```

Each build job installs `jdk` (or, with `jdk = "game"`, the Java that Minecraft version needs, at least `jdk_min`) and then `run_jdk`, which becomes `JAVA_HOME` and runs Gradle. That matters because current Fabric Loom only runs on Java 25 while older Minecraft versions compile with 21. setup-java exposes each JDK as `JAVA_HOME_<version>_X64`, so a Gradle toolchain finds the compiling JDK with `-Porg.gradle.java.installations.fromEnv=JAVA_HOME_{{jdk}}_X64`.

A Paper target can also be carried to Minecraft versions older than its API with `[target.labs]`, which rewrites the built jar for them, and a Fabric target can be built for one version and carried back to older ones with `[target.labs] from = "..."`. See [Labs](/labs).

Lines that differ between Minecraft versions can stay in one set of sources: `preprocess` names the files whose `//#if MC >= 1.20.5` blocks VersionLoom switches before each build. See [Preprocessor](/preprocess). `[release] changelog` and `[announce.discord]` are on [Release notes and announcements](/announce), and `[smoke]` with its `commands` and `expect` on [Server test](/server-test).

A pull request check can build a few chosen versions without publishing anything. List them in `[ci]` and run `versionloom check --ci`, then `versionloom build --all --strict`, in one job that has every JDK the plan names. The newest version every target can build is added unless `newest = false`:

```toml
[ci]
versions = ["1.14.4", "1.20.5", "26.1"]   # e.g. both sides of every place where your code changes
```

When a version does not build, VersionLoom checks the jar of the nearest version that did against it and uses that jar when everything it calls is there; when not, it reports what is missing. On by default for Paper and Fabric, see [Adaptive builds](/adapt):

```toml
[adapt]
enabled = true   # false: a version that does not build is left out
```

`{{...}}` placeholders available in commands and texts: `name`, `version`, `minecraft`, `java` (what that Minecraft version needs), `jdk`, `target`, `fabric_api`, `fabric_loader`, `yarn`, `quilt_loader`, `neoforge`, `forge`, and any variant value. Release texts also get `span`, `range`, `first`, `last`, `list`, `latest`, `tag` and, for a missing jar, `reason`. An unknown placeholder is an error, so a typo never reaches a release page. Version conditions (`when`) look like `>=1.20.5`, `<26.1`, `==1.21` and can be combined: `>=1.14.4 <26.1`.

## Platforms

What each platform needs, which placeholders it gets and how it is tested is on [Platforms](platforms).
