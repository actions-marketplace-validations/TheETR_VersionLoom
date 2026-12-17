package versionloom.shims.org.bukkit.inventory.meta;

/** Before Minecraft 1.11 unbreakable is on meta.spigot(). */
public final class ItemMeta {
    private ItemMeta() {}

    public static void setUnbreakable(org.bukkit.inventory.meta.ItemMeta meta, boolean unbreakable) {
        meta.spigot().setUnbreakable(unbreakable);
    }

    public static boolean isUnbreakable(org.bukkit.inventory.meta.ItemMeta meta) {
        return meta.spigot().isUnbreakable();
    }
}
