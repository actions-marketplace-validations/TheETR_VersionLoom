# Adaptive builds and API break warnings

Most release tools stop at the first broken build. A new Minecraft version comes out, one method your plugin calls was renamed, the build fails, and that version simply has no jar until you find out and fix it.

VersionLoom does not stop there. When a version does not build, it **adapts**: it takes the jar of the nearest version that did build and checks it against the version that failed, call by call. If everything the jar uses is there, that jar goes out for the failed version too, and it still has to pass the [server test](server-test). If something is missing, nothing is guessed: the run tells you exactly what changed.

It is on by default from v3 on, for Paper plugins and Fabric mods.

## How it works

For each version whose build failed:

1. **Pick a jar.** The nearest older version built in the same job comes first, then the nearest newer one, then the nearest version already released for this plugin version. At most two are tried.
2. **Check it.** VersionLoom reads the jar's class files and looks up every method, field and class it uses, every event handler and every mixin, in the API of the failed version: the Paper API for Paper, and Minecraft with intermediary names plus that version's Fabric API for Fabric. It also checks that the classes do not need a newer Java than that version runs. This is the same reading [Labs](labs) does, and it needs no Gradle and no project setup.
3. **Use it, or warn.** When nothing is missing, the jar is used as it is. A Fabric mod gets its `fabric.mod.json` set to the version. A jar from a newer version that only needs [Labs](labs) shims gets them. When something is missing, the version stays without a jar and you get an API break warning.

Every adapted version is still started on a real server when you use `[smoke]`, so a jar that is complete on paper but does not start is held back as usual.

### What you see

When a version adapts:

- The release notes say it, for example: *Paper server: the build for Minecraft 1.21.5 failed, so 1.21.5 uses the jar built for 1.21.4. VersionLoom checked that everything it calls exists in 1.21.5.*
- When the jar is the same as its neighbour's, both versions share one release, as any two versions with the same jar do.
- The job summary has an **Adapted** line, and `<target>-<version>.adapt.md` in the build artifact has the whole check.

## API break warnings

When no jar fits, the run shows a warning like this on its summary page, and the version's result says the same:

> **API changes in 1.21.5:** paper: the 1.21.4 jar does not fit, 2 things it uses are missing in 1.21.5: `org.bukkit.Server.getTPS()`, `org.bukkit.inventory.meta.ItemMeta.setCustomModelData(Integer)`. See paper-1.21.5.adapt.md.

`paper-1.21.5.adapt.md` lists each missing call with the class and method that makes it. That is usually the whole fix: change those calls, or put them behind a [`//#if`](preprocess) for the new version.

### For any jar: `versionloom breaks`

The same check runs on its own, on your machine or in any workflow:

```sh
versionloom breaks --jar build/libs/MyPlugin.jar --minecraft 1.21.5
versionloom breaks --jar build/libs/mymod.jar --platform fabric --minecraft 1.21.5 --fabric-api 0.128.1+1.21.5
```

It prints what the jar uses that the version does not have, writes everything to `--report FILE` if you ask, and exits with 1 when something is missing, so a pull request check can fail on it. Run it against a snapshot of the next Minecraft version to know before it comes out.

## Settings

```toml
[adapt]
enabled = true     # default; false: a version that does not build is left out, as before v3
```

## Limits

- Paper plugins (`platform = "paper"`) and Fabric mods (`platform = "fabric"`). Other platforms fail as before, with their build log.
- The check covers the Minecraft, Paper, Bukkit and Fabric APIs and Java's own classes. Calls into other plugins or mods, or into server internals by reflection, are not checked; the server test is what catches those.
- A call through a type that the API jars do not contain cannot be judged. The check counts it as there and says so in a note, so a quiet "nothing missing" never hides it.
- Fabric versions whose Minecraft has no intermediary names (26.1 and newer) cannot be checked yet, so they fail as before.
- Only jars of the current plugin version are used: a release of an older plugin version is never put out under the new one.
