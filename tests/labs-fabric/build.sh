#!/usr/bin/env bash
# VersionLoom by TheETR (https://github.com/TheETR/VersionLoom). MIT License, see LICENSE.
#
# Builds the Fabric Labs test mod for Minecraft 1.21.1 with javac and jar only, against stubs of the
# game, Fabric Loader and Mixin. The stubs are left out of the jar; on the server the real ones are
# used. The mod calls Identifier.of (new in 1.21) and has two mixins into Identifier: one into
# toString, which every version has, and one into Identifier.of, which Labs has to turn off before 1.21.
#
#   build.sh JDK_HOME
set -euo pipefail
jdk=$1
here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/stub" "$work/stubs" "$work/src" "$work/classes"
rm -rf "$here/out" && mkdir -p "$here/out"
put() { # root, file, source
  mkdir -p "$1/$(dirname "$2")"
  printf '%s\n' "$3" > "$1/$2"
}
put "$work/stub" net/fabricmc/api/ModInitializer.java 'package net.fabricmc.api; public interface ModInitializer { void onInitialize(); }'
put "$work/stub" net/minecraft/class_2960.java 'package net.minecraft; public class class_2960 { public static class_2960 method_60655(String namespace, String path) { return null; } public String toString() { return ""; } }'
put "$work/stub" org/spongepowered/asm/mixin/Mixin.java 'package org.spongepowered.asm.mixin; import java.lang.annotation.*; @Retention(RetentionPolicy.CLASS) @Target(ElementType.TYPE) public @interface Mixin { Class<?>[] value() default {}; String[] targets() default {}; int priority() default 1000; boolean remap() default true; }'
put "$work/stub" org/spongepowered/asm/mixin/injection/At.java 'package org.spongepowered.asm.mixin.injection; import java.lang.annotation.*; @Retention(RetentionPolicy.RUNTIME) @Target({}) public @interface At { String value(); }'
put "$work/stub" org/spongepowered/asm/mixin/injection/Inject.java 'package org.spongepowered.asm.mixin.injection; import java.lang.annotation.*; @Retention(RetentionPolicy.RUNTIME) @Target(ElementType.METHOD) public @interface Inject { String[] method() default {}; At[] at(); boolean cancellable() default false; boolean remap() default true; }'
put "$work/stub" org/spongepowered/asm/mixin/injection/callback/CallbackInfo.java 'package org.spongepowered.asm.mixin.injection.callback; public class CallbackInfo { }'
put "$work/stub" org/spongepowered/asm/mixin/injection/callback/CallbackInfoReturnable.java 'package org.spongepowered.asm.mixin.injection.callback; public class CallbackInfoReturnable<R> extends CallbackInfo { }'

put "$work/src" dev/versionloom/labs/Fixture.java '
package dev.versionloom.labs;

import net.fabricmc.api.ModInitializer;
import net.minecraft.class_2960;

public class Fixture implements ModInitializer {
    private static volatile boolean seen;
    private static volatile int made;

    public static void seen() { seen = true; }

    public static void made() { made++; }

    @Override
    public void onInitialize() {
        // Identifier.of is new in 1.21: Labs swaps in its built-in stand-in on older versions.
        class_2960 id = class_2960.method_60655("versionloom", "labs");
        String text = id.toString();
        if (!"versionloom:labs".equals(text) || !seen) {
            throw new IllegalStateException("Labs fixture: wrong answers " + text + " " + seen);
        }
        System.out.println("VersionLoom Labs fixture works: " + text + ", toString mixin ran, Identifier.of mixin ran " + made + " time(s)");
    }
}'
put "$work/src" dev/versionloom/labs/mixin/GoodMixin.java '
package dev.versionloom.labs.mixin;

import dev.versionloom.labs.Fixture;
import net.minecraft.class_2960;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Inject;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfoReturnable;

// Identifier.toString exists on every version, so this mixin stays.
@Mixin(class_2960.class)
public abstract class GoodMixin {
    @Inject(method = "toString", at = @At("HEAD"))
    private void versionloom$seen(CallbackInfoReturnable<String> info) {
        Fixture.seen();
    }
}'
put "$work/src" dev/versionloom/labs/mixin/NewMixin.java '
package dev.versionloom.labs.mixin;

import dev.versionloom.labs.Fixture;
import net.minecraft.class_2960;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Inject;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfoReturnable;

// Identifier.of is new in 1.21: before it, the target is missing and Labs has to take this mixin out.
@Mixin(class_2960.class)
public abstract class NewMixin {
    @Inject(method = "method_60655", at = @At("HEAD"))
    private static void versionloom$made(String namespace, String path, CallbackInfoReturnable<class_2960> info) {
        Fixture.made();
    }
}'

"$jdk/bin/javac" --release 21 -nowarn -d "$work/stubs" $(find "$work/stub" -name '*.java')
"$jdk/bin/javac" --release 21 -nowarn -cp "$work/stubs" -d "$work/classes" $(find "$work/src" -name '*.java')

cat > "$work/classes/fabric.mod.json" <<'JSON'
{
  "schemaVersion": 1,
  "id": "versionloom_labs",
  "version": "0.1.0",
  "name": "VersionLoom Labs fixture",
  "environment": "*",
  "entrypoints": { "main": ["dev.versionloom.labs.Fixture"] },
  "mixins": ["versionloom_labs.mixins.json"],
  "depends": { "fabricloader": ">=0.15", "minecraft": "1.21.1", "java": ">=21" }
}
JSON
cat > "$work/classes/versionloom_labs.mixins.json" <<'JSON'
{
  "required": true,
  "minVersion": "0.8",
  "package": "dev.versionloom.labs.mixin",
  "compatibilityLevel": "JAVA_21",
  "mixins": ["GoodMixin", "NewMixin"],
  "injectors": { "defaultRequire": 1 },
  "refmap": "versionloom_labs.refmap.json"
}
JSON
# What Loom's annotation processor would write: the mixins' targets in intermediary names.
cat > "$work/classes/versionloom_labs.refmap.json" <<'JSON'
{
  "mappings": {
    "dev/versionloom/labs/mixin/GoodMixin": { "toString": "Lnet/minecraft/class_2960;toString()Ljava/lang/String;" },
    "dev/versionloom/labs/mixin/NewMixin": { "method_60655": "Lnet/minecraft/class_2960;method_60655(Ljava/lang/String;Ljava/lang/String;)Lnet/minecraft/class_2960;" }
  }
}
JSON
(cd "$work/classes" && "$jdk/bin/jar" --create --file "$here/out/versionloom-labs-fabric-0.1.0.jar" .)
echo "built out/versionloom-labs-fabric-0.1.0.jar"
