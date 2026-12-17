# Release notes and announcements

## Your changelog in every release

Point VersionLoom at your changelog and the part for each plugin version goes into its releases, under **What's new in v1.2.0**:

```toml
[release]
changelog = "CHANGELOG.md"
```

The part for a version starts at a heading that names it and ends at the next heading of the same level. These all count as the heading of 1.2.0:

```md
## 1.2.0
## v1.2.0
## [1.2.0] - 2026-12-16
```

The same text goes to Modrinth, CurseForge and Hangar as the file's changelog, since they get the release notes. When the changelog has no part for a version, its releases simply have none. `versionloom init` fills in `changelog` when it finds a `CHANGELOG.md`.

## Discord

VersionLoom can post to a Discord channel when a run made new releases:

```toml
[announce.discord]
text = "**{{name}} v{{version}}** is out."   # the first line; also {{count}}, the number of new releases
# ping = false                             # let role and user mentions in the text ping
# username = "Releases"                    # the name the message is sent under
```

The message is that line, then a link to each new release (ten at most, then a link to the releases page). Updating an existing release, for example when a new Minecraft version joins it, sends nothing.

1. In Discord, open the channel's **Edit Channel → Integrations → Webhooks → New Webhook** and copy its URL.
2. In your repository, add it as the secret `DISCORD_WEBHOOK_URL` (**Settings → Secrets and variables → Actions**).

The reusable workflow passes the secret on by itself. Without it, the run notes that it sent nothing. A failed post is reported in the run but never fails it, because the releases are already made. A dry run shows the first line in the run summary instead of sending it.
