//! The server's side of [`crate::online::zones`]: what only an online server runs of it
//! (docs/design/online-server.md §26.155). Moved here unchanged from that file.

#[allow(unused_imports)]
pub(crate) use crate::online::zones::*;
use crate::online::OnlineState;
use bevy::prelude::*;
use nvf_net::repl;

/// A reference's zone radius when its line gives none (units).
pub const DEFAULT_RADIUS: f32 = 500.0;

/// A line read: the form as written, the radius and the name given.
pub(super) fn parse(line: &str) -> (bool, &str, Option<f32>, Option<&str>) {
    let (cell, rest) = match line.strip_prefix("cell:") {
        Some(r) => (true, r.trim()),
        None => (false, line),
    };
    let mut w = rest.splitn(2, char::is_whitespace);
    let form = w.next().unwrap_or("");
    let tail = w.next().map(str::trim).unwrap_or("");
    if cell {
        return (true, form, None, Some(tail).filter(|t| !t.is_empty()));
    }
    let mut t = tail.splitn(2, char::is_whitespace);
    match t.next().and_then(|r| r.parse::<f32>().ok()) {
        Some(r) => (false, form, Some(r), t.next().map(str::trim).filter(|n| !n.is_empty())),
        None => (false, form, None, Some(tail).filter(|t| !t.is_empty())),
    }
}

/// The server, each frame (module notes).
pub fn safe_zones_server(online_state: Res<OnlineState>, mut zones: ResMut<Zones>, sessions: Res<crate::online::Sessions>, script: Option<Res<nvf_play::script::ScriptState>>, sim: Option<Res<nvf_play::sim::SimState>>) {
    let Some(link) = online_state.link.as_ref() else {
        if zones.zones.is_some() {
            *zones = Zones::default();
        }
        return;
    };
    let (Some(rt), Some(sim)) = (script.as_deref().and_then(|s| s.rt.as_ref()), sim.as_deref()) else { return };
    let st = &mut *zones;
    if st.zones.is_none() {
        let lines = LINES.get().cloned().unwrap_or_default();
        let mut zones = Vec::new();
        for l in &lines {
            let (cell, form, radius, name) = parse(l);
            let shape = if cell {
                sim.refs.cell_by_edid(form).or_else(|| fnv_game::functions::console::form(&rt.game, form).ok()).map(Shape::Cell)
            } else {
                fnv_game::functions::console::form(&rt.game, form).ok().and_then(|r| sim.world.placed.get(r)).and_then(|p| Some(Shape::Sphere { cell: p.cell?, at: p.pos, radius: radius.unwrap_or(DEFAULT_RADIUS) }))
            };
            match shape {
                Some(shape) => {
                    let name = name.map(str::to_string).unwrap_or_else(|| form.to_string());
                    zones.push(Zone { shape, name });
                }
                None => warn!("zones: {l:?}: no such cell or placed reference: left out"),
            }
        }
        info!("zones: {} safe zones (of {} listed): {}", zones.len(), lines.len(), zones.iter().map(|z| z.name.clone()).collect::<Vec<_>>().join(", "));
        st.zones = Some(zones);
    }
    // Who entered or left one.
    st.told.retain(|s, _| sessions.live(*s));
    for (id, p) in online_state.peers.slots() {
        let Some(actor) = p.actor else { continue };
        let Some(session) = sessions.session(id) else { continue };
        let now_in = st.zone_at(&sim.world, actor).map(str::to_string);
        let was = st.told.get(&session).cloned().flatten();
        if st.told.contains_key(&session) && was == now_in {
            continue;
        }
        st.told.insert(session, now_in.clone());
        let line = match (&now_in, &was) {
            (Some(z), _) => format!("Safe zone: {z}. No player can hurt you here."),
            (None, Some(_)) => "You left the safe zone.".to_string(),
            // Joined outside every zone: nothing to say.
            (None, None) => continue,
        };
        info!("zones: player {} {}", id + 1, if now_in.is_some() { "entered a safe zone" } else { "left a safe zone" });
        link.send_reliable(Some(id), repl::pack_notice(&line));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_zone_line_reads_its_form_radius_and_name() {
        assert_eq!(parse("cell:GSProspectorSaloonInterior Prospector Saloon"), (true, "GSProspectorSaloonInterior", None, Some("Prospector Saloon")));
        assert_eq!(parse("0x00107583 3000 Goodsprings"), (false, "0x00107583", Some(3000.0), Some("Goodsprings")));
        assert_eq!(parse("0x00107583"), (false, "0x00107583", None, None));
        assert_eq!(parse("GSChetRef the store"), (false, "GSChetRef", None, Some("the store")));
    }
}
