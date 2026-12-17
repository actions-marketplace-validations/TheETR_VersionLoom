package versionloom.shims.org.bukkit;

/** A project's own shim: Server.getMinecraftVersion() came with Paper 1.16. */
public final class Server {
    private Server() {}

    public static String getMinecraftVersion(org.bukkit.Server server) {
        String version = server.getBukkitVersion();
        int dash = version.indexOf('-');
        return dash < 0 ? version : version.substring(0, dash);
    }
}
