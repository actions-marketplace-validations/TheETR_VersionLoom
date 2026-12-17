package versionloom.shims.org.bukkit;

/** Before Minecraft 1.17 every world starts at height 0. */
public final class World {
    private World() {}

    public static int getMinHeight(org.bukkit.World world) {
        return 0;
    }
}
