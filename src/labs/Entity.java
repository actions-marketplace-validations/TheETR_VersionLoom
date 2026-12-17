package versionloom.shims.org.bukkit.entity;

/** Before Minecraft 1.11.2 an entity carries at most one passenger. */
public final class Entity {
    private Entity() {}

    public static java.util.List<org.bukkit.entity.Entity> getPassengers(org.bukkit.entity.Entity entity) {
        org.bukkit.entity.Entity passenger = entity.getPassenger();
        if (passenger == null) {
            return new java.util.ArrayList<org.bukkit.entity.Entity>();
        }
        java.util.List<org.bukkit.entity.Entity> list = new java.util.ArrayList<org.bukkit.entity.Entity>();
        list.add(passenger);
        return list;
    }

    public static boolean addPassenger(org.bukkit.entity.Entity entity, org.bukkit.entity.Entity passenger) {
        if (entity.getPassenger() != null) {
            return false;
        }
        return entity.setPassenger(passenger);
    }

    public static boolean removePassenger(org.bukkit.entity.Entity entity, org.bukkit.entity.Entity passenger) {
        if (entity.getPassenger() == null || !entity.getPassenger().equals(passenger)) {
            return false;
        }
        return entity.eject();
    }
}
