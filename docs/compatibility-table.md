# Compatibility table and card

Every release already knows which Minecraft versions and loaders it has a jar for, and the [server test](/server-test) knows which of those jars really loaded on a real server. VersionLoom shows that in three places, kept up to date after every release:

- **The loom card**: one picture of every Minecraft version and loader, woven like cloth. Versions run up as threads, loaders across, and each crossing is colored by what is known there.
- **A badge** for the top of your README: the version span and how many versions loaded on a real server.
- **A table** in your README, one row per Minecraft version.

![An example loom card: Paper, Fabric and NeoForge across Minecraft 1.8.8 to 26.2](/compatibility-example.svg)

<sub>An example card. Green loaded on a real server, amber was built, purple was carried back by Labs, red failed.</sub>

![An example badge](/compatibility-badge-example.svg)

Release notes get the same facts: a release whose jars were started on a server has a **Server test** column in its download table, for example *loaded on 1.20.1 and 1.20.4*.

## Setting it up

Put these two lines in your README where the table should go:

```markdown
<!-- versionloom:compatibility -->
<!-- /versionloom:compatibility -->
```

and add

```toml
[table]
# file = "README.md"
card = ".github/compatibility.svg"         # the loom card, shown above the table
badge = ".github/compatibility-badge.svg"  # the badge
# credit = true                            # a small "Kept up to date by VersionLoom" line under the table
```

For the badge, add it near the top of the README once:

```markdown
![Minecraft versions](.github/compatibility-badge.svg)
```

After every release, the workflow's `table` step writes the card and the badge and fills in the table. It commits a file to your default branch only when it actually changed. Nothing outside the two markers is touched. `card` and `badge` are optional; without them you get the table alone, as before.

## What the colors mean

| Card | Table | Meaning |
|:--|:--|:--|
| green | ✅ | A jar for this version started on a real server in a test and loaded. |
| amber | ✓ | A jar was built for this version; no server test ran on it. |
| purple | ✅ Labs | [Labs](/labs) carried the jar back to this version, and it loaded on a real server. |
| light purple | ✓ Labs | Labs carried the jar back; no server test ran on it. |
| red | – | The build or its server test failed. |
| none | – | No jar. |

Which versions get a server test is up to `[smoke]` (see [Server test](/server-test)). Versions a release covers that were not started stay amber: the card only says *loaded* where a server really loaded the jar.

## For releases made before 2.5

Older releases did not record their server tests, so they show as built (amber, ✓) until a new plugin version or a `rebuild` publishes them again with the test results.
