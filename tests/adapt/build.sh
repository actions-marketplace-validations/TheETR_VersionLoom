#!/usr/bin/env bash
# VersionLoom by TheETR (https://github.com/TheETR/VersionLoom). MIT License, see LICENSE.
#
# Builds one of the adapt test plugins with javac and jar only, against stubs of the Bukkit API.
# The build for Minecraft 1.21.4 fails on purpose, like a project whose build broke on a new version.
#
#   build.sh JDK_HOME MINECRAFT paper|drifting
set -euo pipefail
jdk=$1 minecraft=$2 kind=$3
if [ "$minecraft" = "1.21.4" ]; then
  echo "This test project does not build for 1.21.4 on purpose." >&2
  exit 1
fi
here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/stub/org/bukkit/plugin/java" "$work/src/dev/versionloom/adapt" "$work/classes"
rm -rf "$here/out/$kind" && mkdir -p "$here/out/$kind"
printf '%s\n' "package org.bukkit; public interface Server { String getMinecraftVersion(); }" > "$work/stub/org/bukkit/Server.java"
# Only the drifting plugin calls a method that Paper does not have.
printf '%s\n' "package org.bukkit; public final class Bukkit { public static String getNoSuchThing() { return null; } }" > "$work/stub/org/bukkit/Bukkit.java"
printf '%s\n' 'package org.bukkit.plugin; public interface Plugin { }' > "$work/stub/org/bukkit/plugin/Plugin.java"
printf '%s\n' 'package org.bukkit.plugin.java; public abstract class JavaPlugin implements org.bukkit.plugin.Plugin { public void onEnable() { } public final org.bukkit.Server getServer() { return null; } public java.util.logging.Logger getLogger() { return null; } }' > "$work/stub/org/bukkit/plugin/java/JavaPlugin.java"
later=""
[ "$kind" = drifting ] && later="public String later() { return org.bukkit.Bukkit.getNoSuchThing(); }"
cat > "$work/src/dev/versionloom/adapt/Fixture.java" <<JAVA
package dev.versionloom.adapt;

public class Fixture extends org.bukkit.plugin.java.JavaPlugin {
    @Override
    public void onEnable() {
        getLogger().info("VersionLoom adapt fixture works on " + getServer().getMinecraftVersion());
    }

    // Never runs: it only has to be in the jar for the API check to find it.
    $later
}
JAVA
"$jdk/bin/javac" --release 21 -d "$work/stubclasses" $(find "$work/stub" -name '*.java')
"$jdk/bin/javac" --release 21 -cp "$work/stubclasses" -d "$work/classes" "$work/src/dev/versionloom/adapt/Fixture.java"
cat > "$work/classes/plugin.yml" <<YML
name: VersionLoomAdapt${kind^}
main: dev.versionloom.adapt.Fixture
version: 0.1.0
api-version: '1.21'
YML
"$jdk/bin/jar" --create --file "$here/out/$kind/VersionLoomAdapt-$kind-0.1.0.jar" -C "$work/classes" .
echo "built $kind for $minecraft"
