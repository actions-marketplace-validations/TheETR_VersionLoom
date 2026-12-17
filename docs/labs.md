# Labs: older Minecraft versions

::: warning Labs
This is new and still taking shape. Your plugin keeps working where it worked before; Labs only adds versions it could not run on.
:::

A Paper plugin (or a Fabric mod, [see below](#fabric-mods)) built against today's API often calls methods that older servers do not have, so it fails on 1.12 or 1.8 with `NoSuchMethodError` or `NoClassDefFoundError`. Labs reads the built jar, finds every call the older API is missing, and rewrites those calls to small stand-ins (shims) that do the same job with what the older server has. Your source stays as it is.

```toml
[[target]]
platform = "paper"
minecraft = ">=1.8.8"

[target.labs]
check = ["1.8.8", "1.12.2"]      # the oldest API versions to carry the jar to
# api = "paper"                  # paper or spigot
# shims = "shims"                # your own shims, as Java sources
# java = 8                       # the Java release the shims are compiled for
# strict = false                 # fail the build when anything is left unresolved
```

The jar keeps its name and the release gets the rewritten jar. A target's `requirements` text can show the one-line result with <code v-pre>{{labs}}</code>.

## What happens to each missing call

| In the report | What Labs did |
|:--|:--|
| **Redirected to a shim** | The call now goes to a shim that does the same job on the older server, for example `getItemInMainHand()` becomes `getItemInHand()`. |
| **Looked up by name** | A missing enum constant such as `Material.OAK_PLANKS` is looked up by name at run time and is `null` where it does not exist. |
| **Turned off** | An `@EventHandler` whose event does not exist on the older server is taken out, so the listener still registers. |
| **Already guarded** | The plugin catches the error itself (a `try` around it, or a `switch` on an enum), so nothing needs to change. |
| **Not resolved** | Nothing could stand in. The plugin still loads; only the code that reaches this call fails, and only when it runs. |

Every jar gets a report, `META-INF/versionloom-labs.md` inside the jar and `<target>-<label>.labs.md` next to it, listing each call with the class and method it was found in. The build summary shows one line, for example *4 redirected to a shim, 1 looked up by name, 1 turned off*.

## Your own shims

When the report lists a call as not resolved, write a shim for it. A shim is a static method in a class named after the API class, under the package `versionloom.shims`:

```java
// shims/versionloom/shims/org/bukkit/Server.java
package versionloom.shims.org.bukkit;

public final class Server {
    // An instance method gets the object first, then the call's own arguments.
    public static String getMinecraftVersion(org.bukkit.Server self) {
        String v = self.getBukkitVersion();
        int dash = v.indexOf('-');
        return dash < 0 ? v : v.substring(0, dash);
    }
}
```

- **Instance methods** take the object as the first parameter; **static methods** keep the same parameters.
- **Fields** are read with `get$NAME` and written with `set$NAME`.
- A shim for a type also serves its subtypes: a shim on `org.bukkit.entity.Entity` covers the same call made on a `Player`.
- Shims are compiled against the oldest API in `check`, so a shim that uses something the old server lacks is caught at build time.
- They are moved into your plugin's own package (`<main package>.shims`), so two plugins with Labs never clash.

Your shims take priority over the ones that come with VersionLoom, which cover the most common gaps: main and off hand items, storage contents, passengers, `isAir`, unbreakable items, titles, the player's locale and the world's minimum height.

## Trying it by hand

`versionloom labs` runs the same step on any jar:

```sh
versionloom labs --jar build/libs/MyPlugin.jar --check 1.8.8,1.12.2
```

It writes `MyPlugin-labs.jar` and `MyPlugin-labs.md`. With `--strict` it exits with an error when anything is left unresolved.

## Testing on the old servers

Put the old versions in `[ci]` or the plugin's Minecraft range, and the [server test](/server-test) starts each one with the rewritten jar, so a release only lists versions where the plugin really loaded. With `[target.labs]` the build job also sets up Java 8 (or the `java` you set), which the old servers run on.

## Fabric mods

A Fabric mod is usually built per Minecraft version, and older versions often cannot compile the same source at all. With `from`, VersionLoom builds the mod for `from` only and carries that jar back to every older version of the target, one by one:

```toml
[[target]]
id = "fabric"
platform = "fabric"
build = "per-version"
minimum = "1.18.2"                # the oldest version to carry the jar to

[target.labs]
from = "1.21.1"                   # the oldest version your source really builds for
# strict = false                  # fail the build when anything is left unresolved
```

Versions from `from` up build as usual. For each older version, the build job reuses the `from` jar (built once per job) and checks it against that version:

- **Minecraft itself**: Mojang's server and client jars, read under Fabric's intermediary names, which is what a built mod calls.
- **Fabric API** of that version, when the target uses it.
- **Java**: the classes of the Java that version runs (Java 17 for 1.18 to 1.20.4), read from a newer JDK's `ct.sym`. The build job installs Java 25 for this.

Then it rewrites the jar for that version:

| In the report | What Labs did |
|:--|:--|
| **Redirected to a shim** | A call the version lacks goes to a built-in stand-in. Today these cover `Identifier.of(namespace, path)`, `Identifier.of(id)` and `Identifier.ofVanilla(path)`, which became the way to make an Identifier in 1.21. |
| **Turned off** | A mixin whose target class, method or field the version does not have is taken out of the mixin config, so the game still starts. What that mixin did is missing on that version. |
| **Not resolved** | A call nothing could stand in for, or a call into a mixin that was turned off. The mod still loads; only that code fails, and only when it runs. |

It also marks the class files for that version's Java (when they use nothing newer), lowers the mixin configs' `compatibilityLevel` to match, and rewrites `fabric.mod.json` so Fabric Loader accepts the jar there: `depends.minecraft` becomes the version, `java` its Java, and Fabric API module ranges are relaxed.

Like every other jar, each carried jar goes through the [server test](/server-test) on its own version, so a release only lists versions where the mod really loaded. Versions whose carried jars come out the same share one release.

To try it on a jar by hand:

```sh
versionloom labs --platform fabric --jar build/libs/mymod-1.21.1.jar --minecraft 1.20.1 --fabric-api 0.92.13+1.20.1
```

The self-test does exactly this with a small mod built for 1.21.1 that calls `Identifier.of` and has a mixin into it: Labs redirects the call, turns that mixin off, keeps the other one, and the jar loads on real Fabric 1.20.1 and 1.18.2 servers.

## Limits

- Paper (and Spigot) plugins and Fabric mods. Quilt, NeoForge and Forge are not covered yet.
- Fabric: only versions that use intermediary names (up to 1.21.11). Mods for 26.1 and newer, which ship with Mojang's own names, are not carried back to older versions. Your own shims (`shims`) are for Paper only for now.
- Fabric: class files are marked for the older Java without changing their code. Calls into Java classes or methods the older Java lacks are listed as not resolved.
- A class the older server does not have at all, used outside an event handler, is reported but not replaced.
- Paper: the API index comes from the published API jars; the Java runtime is read from a Java 8 install (`JAVA_HOME_8_X64` or `VERSIONLOOM_JAVA8_HOME`). Without one, calls into the JDK are not checked, and the report says so.
