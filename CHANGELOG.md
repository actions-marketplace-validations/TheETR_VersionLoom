# Changelog

Each release of VersionLoom. The section for a version is also the text of its GitHub release.
`uses: TheETR/VersionLoom@v3` and the reusable workflow at `@v3` always run the newest 3.x release.

## [3.0.0] - 2026-12-17

VersionLoom now adapts instead of giving up. Move with one line: `@v2` becomes `@v3` (see [Moving from v2 to v3](https://theetr.github.io/VersionLoom/getting-started#moving-from-v2-to-v3)).

### Added

- **Adaptive builds.** When a version does not build, VersionLoom takes the jar of the nearest version that did (in the same job, or already released for this plugin version) and checks every call, field, event handler and mixin in it against the version that failed. If everything is there, the jar goes out for that version too, still through the server test, and the release notes say so. Paper plugins and Fabric mods.
- **API break warnings.** When no jar fits, the run shows a warning that names each call the new Minecraft version no longer has, and `<target>-<version>.adapt.md` lists them with where they are used.
- `versionloom breaks --jar FILE --minecraft VERSION` gives the same warning for any jar, and exits with 1 when something is missing, for pull request checks.

### Changed

- A version whose build fails is no longer simply left out: it adapts when it can. `[adapt] enabled = false` keeps the old behaviour.
- The moving tag is now `v3`.

Uploads to Modrinth, CurseForge and Hangar work as before: set `MODRINTH_TOKEN`, `CURSEFORGE_TOKEN` or `HANGAR_TOKEN` and add `[upload]` (see [Uploads to stores](https://theetr.github.io/VersionLoom/uploads)).

## [2.5.0] - 2026-12-16

### Added

- **Fabric Labs.** `[target.labs] from = "1.21.1"` on a Fabric target builds the mod once for that version and carries the jar back to every older version in your range. VersionLoom checks every call against that version's Minecraft, Fabric API and Java, swaps calls it has a shim for (such as `Identifier.of`), takes out mixins whose target does not exist yet, lowers the class files to the older Java, and writes what it did into a report inside the jar. Each carried jar is then started on a real Fabric server like any other. In the self-test, a mod built for 1.21.1 loads on Fabric 1.20.1 and 1.18.2.
- `versionloom labs --platform fabric` does the same for one jar on your own machine.
- **The loom card.** `[table] card = "docs/compatibility.svg"` keeps an SVG card in your repository that weaves every Minecraft version against every target: green where the jar loaded on a real server in a test, amber where it was built, purple where Labs carried it. `[table] badge` keeps a small badge for the top of your README.
- Release notes have a **Server test** column that says which versions the jar loaded on.
- The README table marks server-tested versions with ✅ and Labs versions with "Labs", with a legend under it.
- Community files: a code of conduct, a contributing guide, a security policy, issue forms and a pull request template.

### Changed

- Releases remember which versions passed the server test, and keep that when neighbouring versions join one release.

## [2.0.0] - 2026-12-16

### Added

- Labs for Paper and Spigot: carry a plugin built for a newer Minecraft version back to older ones, with shims and a report in the jar.
- A built-in preprocessor for `//#if MC >= 1.20.5` blocks.
- Server test commands and expected output, so a test can check that the plugin or mod really works.
- The project's changelog section goes into each release and each store upload.
- Discord announcements through `DISCORD_WEBHOOK_URL`.

### Changed

- The moving tag is now `v2`. See [Moving from v1 to v2](https://theetr.github.io/VersionLoom/getting-started#moving-from-v1).

## [1.0.0] - 2026-12-14

### Added

- The first release: one config file, builds for every Minecraft version, a real server test for each new jar, one GitHub release per group of versions, uploads to Modrinth, CurseForge and Hangar, `versionloom init`, the reusable workflow and the template repository.
