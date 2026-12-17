#!/usr/bin/env bash
# VersionLoom by TheETR (https://github.com/TheETR/VersionLoom). MIT License, see LICENSE.
#
# Builds the Labs test plugin with javac and jar only, against stubs of a newer Bukkit API: calls and
# an event that Minecraft 1.8.8 does not have. The stubs are left out of the jar; on the server the
# real API is used, and Labs has to make the jar fit it.
#
#   build.sh JDK_HOME
set -euo pipefail
jdk=$1
here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/stub" "$work/src/dev/versionloom/labs" "$work/classes"
rm -rf "$here/out" && mkdir -p "$here/out"
stub() { # file, source
  mkdir -p "$work/stub/$(dirname "$1")"
  printf '%s\n' "$2" > "$work/stub/$1"
}
stub org/bukkit/plugin/Plugin.java 'package org.bukkit.plugin; public interface Plugin { }'
stub org/bukkit/plugin/PluginManager.java 'package org.bukkit.plugin; public interface PluginManager { void registerEvents(org.bukkit.event.Listener listener, Plugin plugin); }'
stub org/bukkit/plugin/java/JavaPlugin.java 'package org.bukkit.plugin.java; public abstract class JavaPlugin implements org.bukkit.plugin.Plugin { public void onEnable() { } public final org.bukkit.Server getServer() { return null; } public final java.util.logging.Logger getLogger() { return null; } }'
stub org/bukkit/Server.java 'package org.bukkit; public interface Server { java.util.List<World> getWorlds(); org.bukkit.plugin.PluginManager getPluginManager(); String getBukkitVersion(); String getMinecraftVersion(); }'
stub org/bukkit/World.java 'package org.bukkit; public interface World { int getMinHeight(); }'
stub org/bukkit/Material.java 'package org.bukkit; public enum Material { AIR, OAK_PLANKS; public boolean isAir() { return false; } }'
stub org/bukkit/event/Listener.java 'package org.bukkit.event; public interface Listener { }'
stub org/bukkit/event/Event.java 'package org.bukkit.event; public abstract class Event { }'
stub org/bukkit/event/EventHandler.java 'package org.bukkit.event; import java.lang.annotation.*; @Retention(RetentionPolicy.RUNTIME) @Target(ElementType.METHOD) public @interface EventHandler { }'
stub org/bukkit/event/HandlerList.java 'package org.bukkit.event; public class HandlerList { public static java.util.ArrayList<Object> getRegisteredListeners(org.bukkit.plugin.Plugin plugin) { return null; } }'
stub org/bukkit/event/player/PlayerJoinEvent.java 'package org.bukkit.event.player; public class PlayerJoinEvent extends org.bukkit.event.Event { }'
stub org/bukkit/event/player/PlayerSwapHandItemsEvent.java 'package org.bukkit.event.player; public class PlayerSwapHandItemsEvent extends org.bukkit.event.Event { }'

cat > "$work/src/dev/versionloom/labs/Fixture.java" <<'JAVA'
package dev.versionloom.labs;

import java.util.function.ToIntFunction;
import org.bukkit.Material;
import org.bukkit.World;
import org.bukkit.event.EventHandler;
import org.bukkit.event.HandlerList;
import org.bukkit.event.Listener;
import org.bukkit.event.player.PlayerJoinEvent;
import org.bukkit.event.player.PlayerSwapHandItemsEvent;
import org.bukkit.plugin.java.JavaPlugin;

public class Fixture extends JavaPlugin implements Listener {
    @Override
    public void onEnable() {
        // Each line uses something Minecraft 1.8.8 does not have; without Labs, enabling fails here.
        boolean air = Material.AIR.isAir();                      // built-in shim
        Material planks = Material.OAK_PLANKS;                   // looked up by name: null before 1.13
        World world = getServer().getWorlds().get(0);
        int bottom = world.getMinHeight();                       // built-in shim, interface call
        ToIntFunction<World> height = World::getMinHeight;       // built-in shim, method reference
        String version = getServer().getMinecraftVersion();      // the project's own shim
        if (!air || planks != null || bottom != 0 || height.applyAsInt(world) != 0 || version.isEmpty()) {
            throw new IllegalStateException("Labs fixture: wrong answers " + air + " " + planks + " " + bottom + " " + version);
        }
        // The swap-hands handler is taken out, so this listener still registers.
        getServer().getPluginManager().registerEvents(this, this);
        if (HandlerList.getRegisteredListeners(this).isEmpty()) {
            throw new IllegalStateException("Labs fixture: the listener did not register");
        }
        getLogger().info("VersionLoom Labs fixture works on " + version);
    }

    @EventHandler
    public void onJoin(PlayerJoinEvent event) {
    }

    @EventHandler
    public void onSwap(PlayerSwapHandItemsEvent event) {
        Runnable r = () -> getLogger().info("swapped " + event);
        r.run();
    }
}
JAVA

"$jdk/bin/javac" --release 8 -nowarn -d "$work/stub-classes" $(find "$work/stub" -name '*.java')
"$jdk/bin/javac" --release 8 -nowarn -cp "$work/stub-classes" -d "$work/classes" "$work/src/dev/versionloom/labs/Fixture.java"
printf 'name: VersionLoomLabs\nmain: dev.versionloom.labs.Fixture\nversion: 0.1.0\n' > "$work/classes/plugin.yml"
(cd "$work/classes" && "$jdk/bin/jar" cf "$here/out/VersionLoomLabs-0.1.0.jar" .)
