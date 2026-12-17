# Security policy

VersionLoom runs in your GitHub Actions with your repository token and, if you set them, your Modrinth, CurseForge, Hangar and Discord secrets. A security problem in it can matter, so please report one privately.

## Supported versions

| Version | Gets security fixes |
| ------- | ------------------- |
| 3.x (the `v3` tag) | Yes |
| 2.x (the `v2` tag) | No, please move to `v3` |
| 1.x (the `v1` tag) | No, please move to `v3` |

## Reporting a problem

Please do **not** open a public issue for a security problem.

Use **Report a vulnerability** on the repository's [Security tab](https://github.com/TheETR/VersionLoom/security/advisories/new). Only the maintainer can read it. Please include:

- what the problem is and what an attacker could do with it,
- the VersionLoom version, and how it runs (the action, the reusable workflow or the CLI),
- the steps or the config that show it.

You will get an answer within a week. Once a fix is released, the advisory is published with credit to you, unless you would rather stay anonymous.

## What counts

- A way for a pull request, a project's config, a downloaded server or a store's answer to make VersionLoom leak a secret or run code it should not.
- A download that is not checked against its hash where the source gives one.
- Anything that lets someone else change a project's releases or store listings.

A mod or plugin that is itself unsafe is a problem of that project, not of VersionLoom.
