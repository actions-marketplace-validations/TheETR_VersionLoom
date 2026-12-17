package com.example.mod;

import net.fabricmc.api.ModInitializer;
import net.fabricmc.fabric.api.event.lifecycle.v1.ServerLifecycleEvents;

public final class ExampleMod implements ModInitializer {
    @Override
    public void onInitialize() {
        // VersionLoom keeps the lines for the Minecraft version being built and blanks the others
        // (preprocess in versionloom.toml), so one source serves every version.
        String since = "older than 1.20.5";
        //#if MC >= 1.20.5
        since = "1.20.5 or newer";
        //#endif
        final String shown = since;
        ServerLifecycleEvents.SERVER_STARTED.register(server -> System.out.println("[Example] Example is enabled (Minecraft " + shown + ")"));
    }
}
