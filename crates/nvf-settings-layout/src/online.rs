//! The settings page on an online server (nvforever's docs/design/online-server.md §26.163;
//! the owner's choice of 2026-12-17): which rows are the server's rules, the same for
//! every player, which are hidden there, and which only an admin sees. Every other row is
//! the player's own, as off a server.
//!
//! - **The server's rules** ([`SERVER`]): what changes how the game plays for everyone or
//!   what the server checks (experience and level-ups, movement and Action Points, weight,
//!   damage, locks and stealing, trade, fast travel, NPC rules, NVF Features' movement).
//!   On a server each takes the server's value: the original's (the row's state before the
//!   INI is read), or the one its `server.toml` `[settings]` names, or [`SERVER_DEFAULTS`]
//!   for the few the owner wants on for everyone. The page greys them.
//! - **Hidden** ([`HIDDEN`]): what an online game has no use for or does not allow (saves,
//!   waiting and sleeping, the difficulty, kill cameras, companions, god mode tweaks, aim
//!   assist, the console). On a server each takes the original's value, or the one
//!   [`HIDDEN_FORCED`] names, and the page does not show it.
//! - **An admin's** ([`ADMIN_TABS`]): the Debug tab, shown only to a server's admin.
//!
//! Each player's own INI keeps the player's own values for all of these: the server's are
//! taken only while the game plays on a server. Shared with the launcher, as the rest of
//! this crate.

/// The rows that are the server's rules on an online server (module notes): 230.
pub const SERVER: &[&str] = &[
    "reload-slows", "sound-cover", "npc-weapon-mods", "sneak-bounding-box", "localized-dt-dr", "physics-rate",
    "advanced-movement", "movement-weight", "movement-inertia", "weapon-handling", "advanced-recoil", "sprint",
    "poker-tables", "grass-fire", "light-campfires", "seamless-doors", "tweak-perks-per-level",
    "tweak-free-wild-wasteland", "tweak-frenzy-kill-xp", "tweak-no-skill-tags", "tweak-custom-skill-points",
    "tweak-skill-point-base", "tweak-skill-points-per-int", "tweak-cap-skills-by-special",
    "tweak-cap-skills-spare-tagged", "tweak-skill-cap-base", "tweak-skill-cap-most", "tweak-skill-cap-per-special",
    "tweak-skill-cap-per-luck", "tweak-key-xp-share", "tweak-password-xp-share", "tweak-kill-xp-per-level",
    "tweak-max-level", "tweak-special-points", "tweak-armor-sinks", "tweak-no-aiming-slowdown",
    "tweak-jump-swims-up", "tweak-speed-scales-jump", "tweak-jump-ap-cost", "tweak-jump-ap-danger-only",
    "tweak-jump-without-enough-ap", "tweak-run-ap-cost", "tweak-sneak-run-ap-cost", "tweak-sneak-run-ap-endurance",
    "tweak-agility-speed", "tweak-agility-jump", "tweak-back-pace", "tweak-crippled-leg-jump", "tweak-strafe-pace",
    "tweak-breath-regain", "tweak-walk-angle", "tweak-wading-pace", "tweak-full-reload-swaps", "tweak-hold-breath",
    "tweak-breath-ap", "tweak-breath-sway", "tweak-jam-reload-pace", "tweak-npcs-earn-casings",
    "tweak-per-bullet-reload", "tweak-reload-press-queue", "tweak-reload-rounds-per-press",
    "tweak-power-attack-if-blocking", "tweak-reload-while-firing", "tweak-weapons-unhurt-by-hits",
    "tweak-no-wear-on-dead", "tweak-melee-reach", "tweak-semi-auto-queue", "tweak-vats-target-projectiles",
    "tweak-vats-target-mines", "tweak-vats-ignore-non-explosive", "tweak-vats-target-own-projectiles",
    "tweak-vats-drops-disarmed-shots", "tweak-vats-hip-fire", "tweak-contact-mines-npcs",
    "tweak-contact-mines-player", "tweak-disarm-needs-skill", "tweak-disarm-mult", "tweak-disarm-explode-mult",
    "tweak-explosion-radius-buff", "tweak-blasts-spare-items", "tweak-npcs-drop-live-grenades",
    "tweak-planting-needs-skill", "tweak-knockdown-by-strength", "tweak-aid-at-full-health",
    "tweak-crit-ignores-fire-rate", "tweak-character-radiation", "tweak-character-radiation-stages",
    "tweak-crippling-never-disarms", "tweak-drowning-drains-ap", "tweak-hardcore-tweaks",
    "tweak-hardcore-ammo-weight", "tweak-no-npc-addiction", "tweak-no-player-stagger", "tweak-power-armor-radiation",
    "tweak-power-armor-no-training", "tweak-standing-sneak-attacks", "tweak-armor-condition-penalty",
    "tweak-crippled-fall-pain", "tweak-fall-height-endurance", "tweak-power-armor-fall", "tweak-power-armor-limbs",
    "tweak-grabbed-weighs", "tweak-run-overencumbered", "tweak-over-jump-ap", "tweak-over-run-ap",
    "tweak-weightless-worn-armor", "tweak-weightless-worn-power-armor", "tweak-encumbered-ap-regen",
    "tweak-pickpocket-caught-detects", "tweak-force-spares-lock", "tweak-grabbing-is-theft",
    "tweak-grabbing-is-theft-min-value", "tweak-hack-dud-when-full", "tweak-hack-spare-guessed",
    "tweak-hack-no-repeat-words", "tweak-hack-no-single-chars", "tweak-hack-replenish-bonus", "tweak-no-grab-owned",
    "tweak-no-terminal-lockout", "tweak-pick-without-skill", "tweak-pickpocket-overhaul", "tweak-pp-reward-xp",
    "tweak-pp-free-items", "tweak-pp-agility", "tweak-pp-base", "tweak-pp-detection", "tweak-pp-value",
    "tweak-pp-weight", "tweak-pp-luck", "tweak-pp-sneak", "tweak-pp-perception", "tweak-pp-worn",
    "tweak-pickpocket-fleeing", "tweak-stealing-no-alarm", "tweak-remember-pin-health", "tweak-loot-unconscious",
    "tweak-auto-unlock-terminals", "tweak-skip-easy-locks", "tweak-lockpick-force-near", "tweak-barter-by-kind",
    "tweak-barter-water-unscaled", "tweak-barter-buy-aid", "tweak-barter-buy-ammo", "tweak-barter-buy-armor",
    "tweak-barter-buy-misc", "tweak-barter-buy-weapon", "tweak-barter-buy-weapon-mod", "tweak-barter-sell-aid",
    "tweak-barter-sell-ammo", "tweak-barter-sell-armor", "tweak-barter-sell-misc", "tweak-barter-sell-weapon",
    "tweak-barter-sell-weapon-mod", "tweak-repair-scales-crafting", "tweak-vendor-lists",
    "tweak-repair-caps-container", "tweak-repair-at-workbench", "tweak-modding-needs-skill",
    "tweak-barter-repair-discount", "tweak-repair-xp", "tweak-free-item-price", "tweak-hostiles-prefer-player",
    "tweak-prefer-player-start", "tweak-prefer-player-mid", "tweak-prefer-player-detection",
    "tweak-travel-costs-bottle", "tweak-fast-travel-encumbered", "tweak-no-lock-encounter-zone-levels",
    "tweak-disable-fast-travel", "tweak-no-travel-crippled-leg", "tweak-quick-use", "tweak-no-healing-in-combat",
    "tweak-no-pipboy-in-combat", "tweak-kill-reward-ap", "tweak-vats-burst-stops-on-kill", "tweak-vats-entry-ap",
    "tweak-no-sneak-criticals", "tweak-npcs-sneak-crit-player", "tweak-sneak-criticals-head",
    "tweak-sneak-criticals-melee", "tweak-crit-damage-scale", "tweak-npcs-disarm-player",
    "tweak-npc-melee-part-damage", "tweak-no-condition-damage-buffer", "tweak-no-condition-damage-penalty",
    "tweak-no-spin-up", "tweak-npc-dr-ignores-condition", "tweak-npc-dt-ignores-condition",
    "tweak-npc-weapons-whole", "tweak-weapon-requirements-matter", "tweak-power-attack-ap", "tweak-no-self-meltdown",
    "tweak-no-self-explosion-damage", "tweak-no-self-explosion-non-hostiles", "tweak-repeat-jumping",
    "tweak-move-during-pipboy-raise", "tweak-no-land-clip", "tweak-holster-real-time",
    "tweak-no-weapon-move-penalty", "tweak-npcs-drop-holstered", "tweak-empty-reload-swaps-ammo",
    "tweak-swap-ammo-holstered", "tweak-equip-broken-items", "tweak-keep-broken-equipped",
    "tweak-repair-needs-weapon-skill", "tweak-unequip-broken-armor", "tweak-pick-locks-with-key",
    "tweak-unsafe-fast-travel", "tweak-midair-fast-travel", "tweak-repair-any-armor", "tweak-no-exit-hacking",
    "tweak-weightless-aid", "tweak-weightless-ammo", "tweak-weightless-armor", "tweak-weightless-misc",
    "tweak-weightless-weapons", "tweak-hack-without-skill", "tweak-no-casino-bans", "tweak-no-max-casino-bet",
    "tweak-pickpocket-after-caught", "tweak-pickpocket-worn", "tweak-fast-travel-enemies", "tweak-lethal-knockdowns",
    "tweak-no-selling", "tweak-no-skill-books-at-max", "tweak-no-ammo-casings", "tweak-pick-up-disarmed",
    "tweak-no-container-after-pick", "tweak-no-door-after-pick", "tweak-region-borders-message-only",
];

/// The rows an online game hides (module notes): 101.
pub const HIDDEN: &[&str] = &[
    "difficulty", "difficulty-player-damage", "difficulty-npc-damage", "difficulty-kill-xp",
    "child-world-door-handoff", "vats-slowdown", "kill-camera", "menu-pause", "autosave-travel",
    "autosave-fast-travel", "autosave-wait", "autosave-sleep", "autosave-scripts", "controls:bind:Rest",
    "controls:bind:QuickSave", "controls:bind:QuickLoad", "controls:bind:No Collision", "sky-clock",
    "tweak-god-mode-no-jams", "tweak-hardcore-essential-companions", "tweak-hardcore-sleep-heals",
    "tweak-keep-fall-height-on-load", "tweak-sleep-heal-min-hours", "tweak-sleep-misc-stat-requires-duration",
    "tweak-light-step-companions", "tweak-no-companion-item-damage", "tweak-revive-companions",
    "tweak-revive-down-seconds", "tweak-revive-on-cell-change", "tweak-map-summon-companions",
    "tweak-summon-unconscious", "tweak-sleep-on-chairs", "tweak-wait-only-seated", "tweak-vats-ignores-companions",
    "tweak-no-disarm-companions", "tweak-teammates-meltdown", "tweak-no-companion-kill-xp", "tweak-hold-to-wait",
    "tweak-no-knockdown-god", "tweak-quiet-followers", "tweak-robots-heal-with-scrap", "tweak-robot-heal-base",
    "tweak-robot-heal-per-repair", "tweak-robot-heal-expert", "tweak-faster-sleep-wait", "tweak-pause-on-load",
    "tweak-god-mode-quiet-landing", "tweak-skip-death-cam", "tweak-skip-death-cam-attack", "tweak-kill-cam-exit-key",
    "tweak-companion-pip", "tweak-companions-location-font", "tweak-no-min-companion-distance",
    "tweak-map-unconscious-companions", "tweak-quantity-companion-cap", "tweak-minigames-timescale",
    "tweak-continue-shows-save", "tweak-quick-load-in-menus", "tweak-console-homes", "tweak-god-mode-free-crafting",
    "tweak-reallocate-skill-points", "tweak-sleep-in-owned-beds", "tweak-wait-anywhere",
    "tweak-quiet-teammate-steps", "tweak-kill-cam-hit-location", "tweak-kill-cam-outside-vats",
    "tweak-vats-stop-following-dead", "tweak-kill-cam-chance", "tweak-better-flycam", "tweak-help-is-console",
    "tweak-auto-continue", "tweak-god-mode-off-on-load", "tweak-no-respec", "tweak-no-name-limit",
    "tweak-no-travel-time", "codemod-asset-budget", "codemod-gltf-max-texture-dim", "codemod-gltf-max-file-mb",
    "codemod-gltf-max-texture-mb", "codemod-gltf-max-textures", "codemod-gltf-max-nodes",
    "codemod-gltf-max-vertices", "codemod-gltf-max-keyframes", "codemod-shader-max-loops",
    "codemod-shader-max-textures", "codemod-shader-max-statements", "codemod-shader-max-expressions", "hardcore",
    "tweak-xp-multiplier", "aim-assist", "aim-slowdown", "aim-lock", "tweak-print-plugin-names",
    "tweak-console-output-file", "tweak-console-model-details", "tweak-console-text-shadow",
    "tweak-console-timestamps", "tweak-console-compress-repeats", "tweak-remember-console-history",
    "tweak-console-skips-player", "controls:bind:Console",
];

/// The server's value of a rule when its `server.toml` names none, where it is not the
/// original's: NVF Features' movement for everyone [design: the owner, 2026-12-17, "let it
/// be on for everyone by default"].
pub const SERVER_DEFAULTS: &[(&str, &str)] = &[
    ("advanced-movement", "1"),
    ("sprint", "1"),
    ("advanced-recoil", "1"),
    ("weapon-handling", "1"),
    ("movement-inertia", "1"),
];

/// A hidden row's value on a server where it is not the original's: aim assist off for
/// everyone [design: the owner, 2026-12-17, "remove it"].
pub const HIDDEN_FORCED: &[(&str, &str)] = &[("aim-assist", "0")];

/// The tabs only a server's admin sees.
pub const ADMIN_TABS: &[&str] = &["Debug"];

/// What row `key` is on an online server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Online {
    /// The server's rule ([`SERVER`]).
    Server,
    /// Hidden ([`HIDDEN`]).
    Hidden,
    /// Shown only to an admin ([`ADMIN_TABS`]).
    Admin,
    /// The player's own.
    Own,
}

/// What row `key` is on an online server (module notes).
pub fn online(key: &str) -> Online {
    if SERVER.contains(&key) {
        Online::Server
    } else if HIDDEN.contains(&key) {
        Online::Hidden
    } else if crate::SECTIONS.iter().any(|s| ADMIN_TABS.contains(&s.placement.tab) && s.keys.contains(&key)) {
        Online::Admin
    } else {
        Online::Own
    }
}

/// The value a server gives rule or hidden row `key` when its settings name none: its own
/// default here, `None` for the original's.
pub fn server_default(key: &str) -> Option<&'static str> {
    SERVER_DEFAULTS.iter().chain(HIDDEN_FORCED).find(|(k, _)| *k == key).map(|(_, v)| *v)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn laid_out(key: &str) -> bool {
        crate::SECTIONS.iter().any(|s| s.keys.contains(&key))
    }

    #[test]
    fn every_listed_row_is_on_the_page_once() {
        for k in SERVER.iter().chain(HIDDEN) {
            assert!(laid_out(k), "{k} is in no category of the page");
        }
        for k in SERVER {
            assert!(!HIDDEN.contains(k), "{k} is both the server's and hidden");
            assert_eq!(SERVER.iter().filter(|x| *x == k).count(), 1, "{k} twice");
        }
        for k in HIDDEN {
            assert_eq!(HIDDEN.iter().filter(|x| *x == k).count(), 1, "{k} twice");
        }
        for (k, _) in SERVER_DEFAULTS {
            assert_eq!(online(k), Online::Server, "{k}");
        }
        for (k, _) in HIDDEN_FORCED {
            assert_eq!(online(k), Online::Hidden, "{k}");
        }
    }

    #[test]
    fn rows_are_sorted_into_the_owners_groups() {
        assert_eq!(online("tweak-run-ap-cost"), Online::Server);
        assert_eq!(online("sprint"), Online::Server);
        assert_eq!(online("autosave-travel"), Online::Hidden);
        assert_eq!(online("aim-assist"), Online::Hidden);
        assert_eq!(online("controls:bind:Console"), Online::Hidden);
        assert_eq!(online("god-mode"), Online::Admin);
        assert_eq!(online("field-of-view"), Online::Own);
        assert_eq!(server_default("sprint"), Some("1"));
        assert_eq!(server_default("tweak-run-ap-cost"), None);
    }
}
