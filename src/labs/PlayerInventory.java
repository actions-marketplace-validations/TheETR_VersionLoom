package versionloom.shims.org.bukkit.inventory;

/** Before Minecraft 1.9 a player has one hand. */
public final class PlayerInventory {
    private PlayerInventory() {}

    public static org.bukkit.inventory.ItemStack getItemInMainHand(org.bukkit.inventory.PlayerInventory inventory) {
        return inventory.getItemInHand();
    }

    public static void setItemInMainHand(org.bukkit.inventory.PlayerInventory inventory, org.bukkit.inventory.ItemStack item) {
        inventory.setItemInHand(item);
    }

    public static org.bukkit.inventory.ItemStack getItemInOffHand(org.bukkit.inventory.PlayerInventory inventory) {
        return new org.bukkit.inventory.ItemStack(org.bukkit.Material.AIR);
    }

    /** There is no off hand: the item goes into the inventory, and what does not fit is dropped. */
    public static void setItemInOffHand(org.bukkit.inventory.PlayerInventory inventory, org.bukkit.inventory.ItemStack item) {
        if (item == null || item.getType() == org.bukkit.Material.AIR) {
            return;
        }
        org.bukkit.entity.HumanEntity holder = inventory.getHolder();
        for (org.bukkit.inventory.ItemStack left : inventory.addItem(item).values()) {
            if (holder != null) {
                holder.getWorld().dropItem(holder.getLocation(), left);
            }
        }
    }
}
