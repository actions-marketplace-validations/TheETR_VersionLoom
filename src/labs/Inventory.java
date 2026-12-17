package versionloom.shims.org.bukkit.inventory;

/** Before Minecraft 1.9 the contents of an inventory are its storage. */
public final class Inventory {
    private Inventory() {}

    public static org.bukkit.inventory.ItemStack[] getStorageContents(org.bukkit.inventory.Inventory inventory) {
        return inventory.getContents();
    }

    public static void setStorageContents(org.bukkit.inventory.Inventory inventory, org.bukkit.inventory.ItemStack[] items) {
        inventory.setContents(items);
    }
}
