// VersionLoom by TheETR (https://github.com/TheETR/VersionLoom). MIT License, see LICENSE.

//! Labs end to end with javac and java: a plugin built against a newer stub API is carried back to an
//! older one, then run on the older one, where the JVM verifies every rewritten class.
//! Skipped when no JDK is on PATH.

use std::path::{Path, PathBuf};
use std::process::Command;

use versionloom::labs::{self, Outcome};

fn jdk() -> bool {
    Command::new("javac").arg("-version").env_remove("JAVA_TOOL_OPTIONS").output().is_ok_and(|o| o.status.success())
}

fn write(root: &Path, files: &[(&str, &str)]) {
    for (path, text) in files {
        let p = root.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
}

fn run(cmd: &mut Command) -> String {
    let out = cmd.env_remove("JAVA_TOOL_OPTIONS").output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{cmd:?} failed:\n{text}");
    text
}

fn sources(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            out.extend(sources(&p));
        } else if p.extension().is_some_and(|e| e == "java") {
            out.push(p);
        }
    }
    out
}

fn javac(src: &Path, classpath: &str, out: &Path) {
    let mut cmd = Command::new("javac");
    cmd.args(["--release", "8", "-nowarn", "-Xlint:-options", "-d"]).arg(out);
    if !classpath.is_empty() {
        cmd.args(["-cp", classpath]);
    }
    run(cmd.args(sources(src)));
}

fn jar(classes: &Path, dest: &Path) {
    run(Command::new("jar").arg("cf").arg(dest).arg("-C").arg(classes).arg("."));
}

const COMMON: &[(&str, &str)] = &[
    ("org/bukkit/Location.java", "package org.bukkit; public class Location {}"),
    ("org/bukkit/World.java", "package org.bukkit; public interface World { Object dropItem(Location l, org.bukkit.inventory.ItemStack i); }"),
    ("org/bukkit/inventory/ItemStack.java", "package org.bukkit.inventory; public class ItemStack { private final org.bukkit.Material t; public ItemStack(org.bukkit.Material t) { this.t = t; } public org.bukkit.Material getType() { return t; } }"),
    ("org/bukkit/inventory/Inventory.java", "package org.bukkit.inventory; public interface Inventory { ItemStack[] getContents(); void setContents(ItemStack[] i); java.util.HashMap<Integer, ItemStack> addItem(ItemStack... i); }"),
    ("org/bukkit/entity/HumanEntity.java", "package org.bukkit.entity; public interface HumanEntity { org.bukkit.World getWorld(); org.bukkit.Location getLocation(); }"),
    ("org/bukkit/event/Listener.java", "package org.bukkit.event; public interface Listener {}"),
    ("org/bukkit/event/Event.java", "package org.bukkit.event; public class Event {}"),
    ("org/bukkit/event/EventHandler.java", "package org.bukkit.event; @java.lang.annotation.Retention(java.lang.annotation.RetentionPolicy.RUNTIME) public @interface EventHandler {}"),
];

const PLUGIN: &str = r#"package com.example.demo;
import org.bukkit.Material;
import org.bukkit.event.*;
import org.bukkit.event.player.PlayerSwapHandItemsEvent;
import org.bukkit.inventory.*;
public class Demo implements Listener {
    public static String run(PlayerInventory inv) {
        StringBuilder sb = new StringBuilder();
        sb.append(Material.AIR.isAir());
        sb.append(",").append(Material.OAK_PLANKS);
        sb.append(",").append(inv.getItemInMainHand().getType());
        java.util.function.Function<PlayerInventory, ItemStack> f = PlayerInventory::getItemInMainHand;
        sb.append(",").append(f.apply(inv).getType());
        switch (Material.STONE) { case OAK_PLANKS: sb.append(",planks"); break; case STONE: sb.append(",stone"); break; default: }
        sb.append(",").append(inv.getItemInOffHand().getType());
        return sb.toString();
    }
    public static void notRun(PlayerInventory inv) { inv.newOnly(); }
    @EventHandler public void onSwap(PlayerSwapHandItemsEvent e) { Runnable r = () -> System.out.println(e); r.run(); }
    @EventHandler public void onOther(Event e) {}
}
"#;

const RUNNER: &str = r#"import org.bukkit.Material;
import org.bukkit.inventory.*;
public class Runner {
    public static void main(String[] a) throws Exception {
        PlayerInventory inv = (PlayerInventory) java.lang.reflect.Proxy.newProxyInstance(Runner.class.getClassLoader(), new Class<?>[]{PlayerInventory.class},
            (p, m, args) -> m.getName().equals("getItemInHand") ? new ItemStack(Material.STONE) : null);
        Class<?> demo = Class.forName("com.example.demo.Demo");
        System.out.println("methods " + demo.getDeclaredMethods().length);
        System.out.println(demo.getMethod("run", PlayerInventory.class).invoke(null, inv));
    }
}
"#;

#[test]
fn a_plugin_runs_on_the_older_api_after_labs() {
    if !jdk() {
        eprintln!("no JDK on PATH; skipping");
        return;
    }
    let dir = std::env::temp_dir().join(format!("versionloom-labs-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let old = dir.join("old");
    let new = dir.join("new");
    write(&old, COMMON);
    write(&old, &[
        ("org/bukkit/Material.java", "package org.bukkit; public enum Material { AIR, STONE, WOOD }"),
        ("org/bukkit/inventory/PlayerInventory.java", "package org.bukkit.inventory; public interface PlayerInventory extends Inventory { ItemStack getItemInHand(); void setItemInHand(ItemStack i); org.bukkit.entity.HumanEntity getHolder(); }"),
    ]);
    write(&new, COMMON);
    write(&new, &[
        ("org/bukkit/Material.java", "package org.bukkit; public enum Material { AIR, STONE, WOOD, OAK_PLANKS; public boolean isAir() { return this == AIR; } }"),
        ("org/bukkit/inventory/PlayerInventory.java", "package org.bukkit.inventory; public interface PlayerInventory extends Inventory { ItemStack getItemInHand(); void setItemInHand(ItemStack i); ItemStack getItemInMainHand(); ItemStack getItemInOffHand(); void newOnly(); org.bukkit.entity.HumanEntity getHolder(); }"),
        ("org/bukkit/event/player/PlayerSwapHandItemsEvent.java", "package org.bukkit.event.player; public class PlayerSwapHandItemsEvent extends org.bukkit.event.Event {}"),
    ]);
    write(&dir.join("plugin"), &[("com/example/demo/Demo.java", PLUGIN)]);
    write(&dir.join("runner"), &[("Runner.java", RUNNER)]);
    for (src, out) in [(&old, "old-classes"), (&new, "new-classes")] {
        javac(src, "", &dir.join(out));
    }
    jar(&dir.join("old-classes"), &dir.join("old.jar"));
    jar(&dir.join("new-classes"), &dir.join("new.jar"));
    javac(&dir.join("plugin"), &dir.join("new.jar").to_string_lossy(), &dir.join("plugin-classes"));
    std::fs::write(dir.join("plugin-classes/plugin.yml"), "name: Demo\nmain: com.example.demo.Demo\nversion: 1\n").unwrap();
    jar(&dir.join("plugin-classes"), &dir.join("demo.jar"));
    javac(&dir.join("runner"), &dir.join("old.jar").to_string_lossy(), &dir.join("runner-classes"));

    let settings = labs::Settings {
        check: vec![],
        api: "paper".into(),
        shims: None,
        java: 8,
        local_api: vec![("1.8.8".into(), vec![dir.join("old.jar")])],
    };
    let (out, report) = labs::run(&std::fs::read(dir.join("demo.jar")).unwrap(), "demo.jar", &settings, &|_| None, &|_| {}).unwrap();
    assert_eq!(report.count(Outcome::Shimmed), 4, "{}", report.markdown());
    assert_eq!(report.count(Outcome::ByName), 1);
    assert_eq!(report.count(Outcome::TurnedOff), 1);
    assert_eq!(report.count(Outcome::Guarded), 1);
    assert_eq!(report.count(Outcome::Unresolved), 1);
    assert!(report.markdown().contains("PlayerInventory.newOnly()"));
    std::fs::write(dir.join("demo-labs.jar"), out).unwrap();

    let sep = if cfg!(windows) { ";" } else { ":" };
    let cp = |plugin: &str| format!("{}{sep}{}{sep}{}", dir.join("old.jar").display(), dir.join(plugin).display(), dir.join("runner-classes").display());
    let before = Command::new("java").env_remove("JAVA_TOOL_OPTIONS").args(["-cp", &cp("demo.jar"), "Runner"]).output().unwrap();
    assert!(!before.status.success(), "the original jar should not run on the old API");
    let after = run(Command::new("java").args(["-cp", &cp("demo-labs.jar"), "Runner"]));
    assert!(after.contains("methods 3"), "{after}");
    assert!(after.contains("true,null,STONE,STONE,stone,AIR"), "{after}");
    let _ = std::fs::remove_dir_all(&dir);
}
