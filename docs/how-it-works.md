# How it works

```
check ──► build (only if something is missing) ──► publish
 │          one job per batch of versions            create / update releases,
 │          (8 per job by default, same JDK)          refresh titles, move Latest
 │          with [smoke]: start each new jar
 │          on a real server
 └─ asks Mojang, the loaders and your releases; no Java, no Gradle
```

GitHub bills every job rounded up to a whole minute, so VersionLoom builds several Minecraft versions one after another in one job instead of one job per version. A target built **once** (a universal Paper plugin) is built in its own single job and attached to every release whose Minecraft version has a Paper build. A **per-version** target (a Fabric mod) is built for each Minecraft version. Gradle's plugins and libraries are cached between runs; Minecraft itself is not, because each version is built once.

What this costs in practice, measured on ConfigStackMC (Paper 1.13 and up, Fabric 1.14.4 and up):

| Run | Jobs | Time |
|:--|:--|:--|
| Daily check, nothing new | 1 | a few seconds of work, billed as 1 minute |
| First backfill, 46 builds | 1 check, 7 build, 1 publish | about 8 minutes end to end |
| Pull request check, 12 versions | 1 | about 8 to 9 minutes |

VersionLoom itself is a small Rust program. The first time a repository uses a given VersionLoom version, the action downloads the ready-made binary from VersionLoom's latest release (Linux x64 and arm64, macOS arm64 and x64), checks it against the release's SHA256SUMS.txt and keeps it in that repository's Actions cache. If that release was built from other source, for example when you use `@main` between releases, it compiles VersionLoom instead (about a minute, with the Rust that GitHub's runners already have). Every later job only restores the binary from the cache in under a second.

If releases made by something else already use the tags the current plugin version needs (for example an earlier release script with the same `v{{version}}-mc{{first}}` tags), the check stops with a list of them instead of building every day for releases it could not publish. Remove them or raise the plugin version. A dry run plans anyway.

## In detail

- **Backfills once, then stays cheap.** The first run builds every supported Minecraft version. After that, one short daily check (no Java, no Gradle, a few seconds) compares what Mojang, Paper and Fabric publish with your releases, and builds only what is missing. On a normal day nothing is, and the run ends there.
- **Groups versions only when the files really are the same.** Neighbouring Minecraft versions share one release only when every jar built for them is the same code (VersionLoom fingerprints the jars) and the same targets are present. Otherwise each version gets its own release. A release never spans a gap: `1.21.1–1.21.3` cannot happen while 1.21.2 exists.
- **Names releases so people find them.** `<name> v<plugin version>, MC <first>–<last>`, with `(latest)` on the current plugin version. The notes list the exact Minecraft versions, their families (`1.21`, `1.20`) and the loaders, so the search box on the Releases page finds them. GitHub's *Latest* mark sits on the newest Minecraft version of the newest plugin version.
- **Raising your plugin version rebuilds everything** under the new number. Releases of older plugin versions stay, keep their names, and stop saying `(latest)`.
- **Waits for hotfixes.** A new hotfix whose Fabric API (or Paper build) is not out yet waits up to `wait_days`, so it can join its sibling's release instead of splitting off without that jar. Jars that come out later are added to the existing release automatically.
- **Survives broken runs.** Every step is safe to repeat. A failed build job leaves its versions for the next run; new releases are drafts until all their files are uploaded, so a visible release always has its files. One broken release never stops the others.
- **Checks pull requests too.** A `[ci]` list builds a few chosen Minecraft versions on every pull request, without publishing anything.
- **Labels your old releases once.** `versionloom legacy` puts `[Legacy]` in front of releases made before VersionLoom and adds a note that points each to the new release for its Minecraft versions. Tags and files are never touched. Dry run unless you pass `--apply`.
- **Sends the jars on to Modrinth, CurseForge and Hangar,** if you want. Each store gets the Minecraft versions, loaders and changelog from the release itself, and VersionLoom remembers what it sent, so every file goes up once. Off until you add `[upload]` and a token. See [Uploading to Modrinth, CurseForge and Hangar](uploads.md).
- **Starts a real server before releasing,** if you want. With `[smoke]`, every new jar is put on a real server of its platform for each Minecraft version it is new for. The server starts, VersionLoom checks that your plugin or mod loaded, and stops it. A jar that does not load is not released. See [Server test](server-test.md).
- **Keeps a compatibility table in your README,** if you want: which Minecraft versions have which jar, with a link to each release. See [Compatibility table](compatibility-table.md).
- **Modrinth-ready metadata in every release.** A small hidden block holds `version_number`, `game_versions`, `loaders` and the files per loader. `versionloom modrinth` prints it as JSON for your own tools.

## Limitations

- **Paper, Folia, Velocity, Fabric, Quilt, NeoForge and Forge.** Anything else can still be built with `platform = "any"`, without a catalog that knows when a Minecraft version is ready for it.
- **The store uploads are new.** They follow each store's documented API, but have not run against every store with real projects yet. Try them with a dry run first.
- **VersionLoom builds, it does not port.** It runs your build for each Minecraft version. If your code uses something a version does not have, that build fails and the release says so. Code that has to differ between versions can stay in one file with the built-in [preprocessor](preprocess); larger differences still need compatibility code on the project side. A build that succeeds means the project compiled for that version. With `[smoke]` VersionLoom also starts a server with it; that shows the jar loads and, with `commands` and `expect`, that it answers them, not that every feature works.
- **Releases follow the code at the time they are made.** A Minecraft version released next month gets today's code from your main branch. Raise the plugin version whenever you change the code, so every Minecraft version is built again from the same source.
- **Failed builds are not retried every day**, so a version that cannot build does not cost minutes daily. Retry with `rebuild` or by raising the plugin version. The exception is a version where no jar was built at all: it gets no release, so the next run tries it again.
- **Grouping is by code, not by game protocol.** Two versions share a release when their jars are the same code. For Fabric that is sound because the jars refer to Minecraft by names that stay the same across hotfixes; if a jar works on one version but not its neighbour at runtime despite identical code, report it.
- **Snapshots, pre-releases and release candidates are never built.**
