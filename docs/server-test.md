# Server test

A build that compiles can still fail when the server loads it. Add this to have VersionLoom start a real server with each new jar first:

```toml
[smoke]
eula = true                                # accepts the Minecraft EULA (https://aka.ms/MinecraftEULA) for the test servers
# targets = ["paper", "fabric"]            # default: every target whose platform has a test server
# when = ">=1.16"                          # only these Minecraft versions
# parallel = 2                             # servers at the same time in one build job
# memory = "2G"                            # Java heap for one server
# timeout = 300                            # seconds a server may take to start
# block = true                             # a jar that does not load is not released
```

- **Only what is new.** Each build job starts one server per Minecraft version it just built a jar for. A Paper plugin built once is started on every Minecraft version it is new for, a Velocity plugin once on the newest Velocity. On a normal day nothing is new, so nothing starts.
- **What counts as loaded:** the server printed that it is done, it named your plugin or mod as loaded, and nothing reported an error while loading it. Then VersionLoom stops the server (`stop`, or `end` on Velocity). Each platform says it its own way: Paper and Folia print `Enabling <plugin>`, Velocity `Loaded plugin <id>`, Fabric and Quilt list the mod id, NeoForge and Forge list it among the mod files they found. The name comes from the jar itself: `plugin.yml`, `velocity-plugin.json`, `fabric.mod.json`, `quilt.mod.json`, `neoforge.mods.toml`, `mods.toml` or, before 1.13, `mcmod.info`.
- **A quick, quiet server:** a flat world without structures or mobs, offline mode, a small view distance. Fabric targets with `fabric_api = true` get the Fabric API they were built against (for older Fabric API releases, whose Maven jar only lists its modules, each module is put in the mods folder).
- **Each server runs on the Java its Minecraft version asks for** (Velocity on Java 25). The workflow installs those Java versions in the build job.
- **Each platform's own server.** Paper and Folia from PaperMC, Velocity's newest release, the Fabric server launcher, and the official Quilt, NeoForge and Forge installers. Folia refuses a plugin without `folia-supported: true` in its `plugin.yml`, and the test says so.
- **Downloads are cached.** The servers, installers and the Minecraft server they download are kept in the Actions cache, so running the same job again starts at once.
- **When a test fails,** that version's release waits, as if its build had failed, and the job summary shows the reason. The job log shows the part of the server log around the problem, and the whole log is in the build job's artifact under `server-tests/`. With `block = false` the result is only reported.

What it costs, measured in VersionLoom's own self-test on GitHub's standard runner (Minecraft 1.20.4 to 1.21.1): one server takes 30 to 50 seconds on Paper and 27 to 57 seconds on Fabric, from starting Java until it has stopped, including the first download of the Minecraft server. Two at a time, five versions add about two minutes to a build job. A new Minecraft version therefore adds about a minute per target, and a first backfill of 40 versions roughly 15 minutes per target. The other platforms, from the same self-test: Folia about 30 seconds, Velocity 5, Quilt about 50, NeoForge and Forge 20 to 50 seconds plus about 30 for their installer the first time.

## Commands and expected text

Loading is the first check. To check that your plugin or mod actually does something, give the server commands to run once it has started, and text its log has to show:

```toml
[smoke]
eula = true
commands = ["list", "myplugin info"]       # sent to the console once the server is done starting
expect = ["players online", "MyPlugin is enabled"]   # each must appear in the server log
```

The commands go to the server console one by one, before `stop`, so what they print is in the log. A jar whose log never shows one of the `expect` texts fails its test the same way as one that does not load, and the reason names the missing text. A leading `/` is dropped, and a command must be one line.

A target can have its own lists, which replace the ones in `[smoke]` for that target, for example when a Fabric mod and a Paper plugin answer different commands:

```toml
[[target]]
id = "fabric"
# ...
[target.smoke]
commands = ["mymod status"]
expect = ["MyMod is ready"]
```
