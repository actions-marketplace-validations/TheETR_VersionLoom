---
layout: home

hero:
  name: VersionLoom
  text: Every Minecraft version, one config file
  tagline: Builds your plugin or mod for every Minecraft version it supports, starts each jar on a real server, and keeps one GitHub release per version up to date. In GitHub Actions, for a few seconds a day.
  image:
    src: /mark.svg
    alt: VersionLoom
  actions:
    - theme: brand
      text: Get started
      link: /getting-started
    - theme: alt
      text: Use the template
      link: https://github.com/TheETR/VersionLoom-Template
    - theme: alt
      text: GitHub
      link: https://github.com/TheETR/VersionLoom

features:
  - title: One line of workflow
    details: "<code>versionloom init</code> reads your Gradle or Maven project and writes the config and a workflow whose whole job is <code>uses: TheETR/VersionLoom/.github/workflows/versionloom.yml@v3</code>."
  - title: Seven platforms
    details: Paper, Folia, Velocity, Fabric, Quilt, NeoForge and Forge, from the oldest Minecraft version you support to the newest release.
  - title: Bends instead of breaking
    details: When a new Minecraft version breaks your build, VersionLoom checks the nearest working jar against it call by call and ships it if everything is there. If not, you get an API break warning that names each missing call.
  - title: Tested on a real server
    details: Each new jar is started on a real server for every Minecraft version it is new for. A jar that does not load is held back, with the reason.
  - title: One set of sources
    details: "A built-in preprocessor switches <code>//#if MC &gt;= 1.20.5</code> blocks for each version before it is built, and your changelog goes into every release."
  - title: Cheap to run
    details: One backfill, then a daily check of a few seconds with no Java and no Gradle. Builds start only when something is missing.
  - title: Honest grouping
    details: Neighbouring versions share a release only when their jars are the same code, and a release never spans a gap.
  - title: Out to the stores
    details: The same jars go on to Modrinth, CurseForge and Hangar, each listed for exactly the versions it was built for. Tokens stay in your repository secrets.
---
