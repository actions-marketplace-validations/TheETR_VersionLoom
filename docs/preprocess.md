# Preprocessor

Minecraft's code changes between versions, so a project that spans many of them usually needs a few lines that differ. VersionLoom can switch those lines for each version it builds, with no Gradle plugin and no second copy of your sources.

```java
//#if MC >= 1.20.5
int max = stack.getMaxStackSize();
//#else
int max = 64;
//#endif
```

Name the files or folders in the target:

```toml
[[target]]
id = "fabric"
platform = "fabric"
build = "per-version"
preprocess = ["fabric/src/main/java", "fabric/src/main/resources/fabric.mod.json5"]
```

Before each build of that target, VersionLoom keeps the lines that apply to the Minecraft version being built and blanks the others, runs your build command, and then puts every file back as it was. Your build tool needs to know nothing about it.

## Conditions

| Directive | Meaning |
|:--|:--|
| `//#if <condition>` | Start a block |
| `//#elseif <condition>` | Another branch, if no branch before it applied |
| `//#else` | The branch when none before it applied |
| `//#endif` | End the block |

Blocks can be nested. A condition is made of parts:

- `MC >= 1.20.5`: the Minecraft version being built, compared with `>=`, `>`, `<=`, `<`, `==` or `!=`.
- `JAVA >= 21`: the Java version that Minecraft version needs.
- `FABRIC`, `PAPER`, `NEOFORGE`...: true when the target's platform is that one.
- `!` in front of a part turns it around. `&&` joins parts and binds tighter than `||`: `MC >= 1.19 && FABRIC || PAPER`.

## Which files

| Files | Directives start with |
|:--|:--|
| `.java`, `.kt`, `.kts`, `.groovy`, `.gradle`, `.scala`, `.js`, `.ts`, `.json5` | `//#` |
| `.yml`, `.yaml`, `.properties`, `.toml`, `.cfg`, `.conf`, `.mcfunction` | `#` (so `#if MC >= 1.20.5`) |

Other files in a listed folder are left alone. Paths are relative to the project and cannot leave it.

## Good to know

- **Line numbers stay the same.** Lines that do not apply are blanked, not removed, so a stack trace from any version points at the right line of your source.
- **Your sources always come back.** VersionLoom keeps a copy of each file it changes in `.versionloom-preprocess/` for the length of the build. If a build is killed halfway, the next run puts those copies back first. Add `.versionloom-preprocess/` to your `.gitignore`.
- **A target with `build = "once"`** has no single Minecraft version, so only platform names (`FABRIC`, `PAPER`...) work there. Using `MC` in its files is an error that names the file and line.
- **Checked before anything is built.** `versionloom validate` reads every block for the target's oldest and newest version and reports a missing `//#endif` or a condition it cannot read, with its file and line.
- **Your IDE sees the file as it is**, with every block. Keep the file valid with every block in it, for example by setting a default before a block and changing it inside, as the template does, and it keeps compiling there.
- **Try it locally.** `versionloom preprocess --minecraft 1.20.4` checks the files of the target that preprocesses; add `--out build/pre` to write the files for that version into a folder and read them.

The syntax is the same as the `//#if MC >= ...` blocks many projects already keep for their own Gradle preprocessor, so existing blocks work as they are.
