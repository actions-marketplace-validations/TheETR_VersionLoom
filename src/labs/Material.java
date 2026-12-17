package versionloom.shims.org.bukkit;

/** Before Minecraft 1.13 there is one kind of air. */
public final class Material {
    private Material() {}

    public static boolean isAir(org.bukkit.Material material) {
        return material == org.bukkit.Material.AIR;
    }
}
