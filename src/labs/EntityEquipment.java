package versionloom.shims.org.bukkit.inventory;

/** Before Minecraft 1.9 a mob has one hand. */
public final class EntityEquipment {
    private EntityEquipment() {}

    public static org.bukkit.inventory.ItemStack getItemInMainHand(org.bukkit.inventory.EntityEquipment equipment) {
        return equipment.getItemInHand();
    }

    public static void setItemInMainHand(org.bukkit.inventory.EntityEquipment equipment, org.bukkit.inventory.ItemStack item) {
        equipment.setItemInHand(item);
    }

    public static org.bukkit.inventory.ItemStack getItemInOffHand(org.bukkit.inventory.EntityEquipment equipment) {
        return new org.bukkit.inventory.ItemStack(org.bukkit.Material.AIR);
    }
}
