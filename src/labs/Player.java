package versionloom.shims.org.bukkit.entity;

/** Calls that moved onto Player in later versions. Old servers are reached by reflection, so the same
 * shim works whether or not a server has Spigot's extras. */
public final class Player {
    private Player() {}

    /** Before Minecraft 1.12 the locale is on player.spigot(); "en_us" when it cannot be read. */
    public static String getLocale(org.bukkit.entity.Player player) {
        try {
            Object spigot = player.getClass().getMethod("spigot").invoke(player);
            Object locale = spigot.getClass().getMethod("getLocale").invoke(spigot);
            return locale == null ? "en_us" : locale.toString().toLowerCase(java.util.Locale.ROOT);
        } catch (Exception e) {
            return "en_us";
        }
    }

    /** Before Minecraft 1.11 a title has the default timings. Nothing is shown where titles do not exist. */
    public static void sendTitle(org.bukkit.entity.Player player, String title, String subtitle, int fadeIn, int stay, int fadeOut) {
        try {
            player.getClass().getMethod("sendTitle", String.class, String.class).invoke(player, title, subtitle);
        } catch (Exception e) {
            // no titles on this server
        }
    }
}
