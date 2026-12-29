//! Every message (`super::msg`) into bytes and back: the packet's magic and version,
//! its kind, then its fields, little-endian. `decode` takes bytes from anyone (a player
//! or a stranger) and gives `None` for anything it cannot read whole.

use super::*;

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Msg {
    /// `epoch`: the host's stream this guest still follows. A Hello naming the stream the
    /// host has for it is answered with that stream's Welcome again and changes nothing; one
    /// naming another asks for a new one (a stream seen stopped; online-server.md §26.50).
    /// 0: it follows none, a game that just started; with the token of a guest that had
    /// spoken from another address, that guest's game ended and this is a new one (§26.260).
    Hello { token: u64, epoch: u16, name: String },
    /// `epoch`: the host's number for this guest's reliable stream (its generation): a
    /// guest follows a new one at once, and a Welcome for the one it follows changes nothing.
    Welcome { id: u8, epoch: u16 },
    Full,
    /// The host does not know the sender: say Hello again.
    Who,
    /// `id`: the player's public id ([`PlayerId`]; the host's own: 0). A guest's own
    /// messages name it too; the host goes by the sender's address, whatever they say.
    State { id: PlayerId, seq: u32, state: PlayerState },
    /// "Still here", from a game with no state to send (a guest choosing its save).
    Ping,
    Bye { id: PlayerId },
    /// The host is going away to start again (its `restart`, online-server.md §26.51): a
    /// guest waits for it and joins it again rather than leaving, for [`super::GRACE`].
    Restarting,
    /// Every player's name, from the host (the host is id 0), by public id: a guest learns
    /// the host's and the other guests' names from it, and `you`, its own player's public id
    /// (0 before its character is loaded).
    Names { you: PlayerId, names: Vec<(PlayerId, String)> },
    /// How player `id` looks (race, face, hair...; the game's own encoding).
    Look { id: PlayerId, look: Vec<u8> },
    /// Some of the host's NPCs (all of one round share its `seq`).
    Npcs { seq: u32, npcs: Vec<NpcState> },
    /// A guest's hit on an NPC, for the host to apply (the game's own encoding).
    Hit { id: u16, hit: Vec<u8> },
    /// A door, container or terminal (`terminal`) was unlocked.
    Unlock { reference: u32, terminal: bool },
    /// The host's game clock.
    Clock(ClockView),
    /// The lines the host's NPCs are saying now (the newest `seq` wins).
    Lines { seq: u32, lines: Vec<LineView> },
    /// Page `page` of `pages` of one of the host's lists (`list`: [`LIST_ENABLED`], each
    /// placed reference whose own enabled flag differs from the one its plugin gives it,
    /// with the flag; [`LIST_OPEN`], the same for the open flag). `serial` changes when
    /// the list does; the pages go round, one at a time.
    Presence { list: u8, serial: u32, page: u16, pages: u16, refs: Vec<(u32, bool)> },
    /// What some of the host's NPCs wear and hold, as its game draws them: each NPC's
    /// reference and its worn armour and weapon (the whole set, so each entry stands
    /// alone). The host sends a page every [`WEAR_EVERY`], round and round.
    Wear { npcs: Vec<(u32, Vec<u32>)> },
    /// A door was opened (`open`) or closed by a player (to the host, and from it to
    /// everyone) or in the host's world.
    Door { reference: u32, open: bool },
    /// A guest lit campfire `reference` (or kept it burning): to the host, which lights it
    /// and lists it ([`LIST_CAMPFIRE`]).
    Campfire { reference: u32 },
    /// Player `id` at a minigame table: what it shows (a view, the newest wins) or an
    /// action for the table's owner (`game` with [`TABLE_ACTION`]). `table` names the
    /// table (a casino's FormID, a dartboard's reference), `blob` is the game's own
    /// encoding. The host passes each on to the other guests.
    Table { id: PlayerId, table: u32, game: u8, seq: u32, blob: Vec<u8> },
    /// Player `id` plays an animation for an item ([`AnimCue`]).
    Anim { id: PlayerId, seq: u16, cue: AnimCue },
    /// Shared progression from player `id` ([`Progress`]).
    Progress { id: PlayerId, seq: u16, what: Progress },
    /// The reliable stream between the host and one guest ([`crate::rel`]), both ways;
    /// `epoch` is the host's number for the stream, new each time the guest says Hello.
    /// One lane's frame (`crate::rel::Lane` as its number).
    Rel { epoch: u16, lane: u8, frame: Frame },
    /// The host's moving actors, for one guest (the compact stream, [`ActorPose`]); all
    /// packets of one round share `seq`.
    /// `ms`: the host's clock when the round went (its session's milliseconds), so a
    /// guest can tell how late each round is.
    Actors { seq: u32, ms: u32, poses: Vec<ActorPose> },
    /// A guest's movement steps from number `first` on (§18.2).
    Inputs { first: u32, frames: Vec<InputFrame> },
    /// The host's answer to a guest's steps.
    MoveAck(MoveAck),
    /// 20 ms of a player's voice ([`VoiceFrame`], online-server.md §26.145): to the server,
    /// which passes it on to the players in its voice range only (`id`: the speaker's
    /// public id; a guest's own names nobody, the server goes by the sender's address).
    Voice { id: PlayerId, seq: u16, level: u8, frame: Vec<u8> },
    /// Falling bodies now ([`Fall`], online-server.md §26.303). From the server its world's
    /// (`id` nobody, each by its reference); a player's own body, dead or knocked down, to
    /// the server, which passes it on by the player's public id. `ms`: the clock of the
    /// game that has the body fall, when it was so.
    Falls { id: PlayerId, ms: u32, falls: Vec<Fall> },
}

pub(super) fn encode(msg: &Msg) -> Vec<u8> {
    let mut b = Vec::with_capacity(64);
    b.extend_from_slice(&MAGIC);
    b.extend_from_slice(&VERSION.to_le_bytes());
    match msg {
        Msg::Hello { token, epoch, name } => {
            b.push(1);
            b.extend_from_slice(&token.to_le_bytes());
            b.extend_from_slice(&epoch.to_le_bytes());
            b.push(name.len() as u8);
            b.extend_from_slice(name.as_bytes());
        }
        Msg::Welcome { id, epoch } => {
            b.extend_from_slice(&[2, *id]);
            b.extend_from_slice(&epoch.to_le_bytes());
        }
        Msg::Full => b.push(3),
        Msg::Who => b.push(6),
        Msg::Ping => b.push(7),
        Msg::Names { you, names } => {
            let names: Vec<_> = names.iter().take(NAMES_PAGE).collect();
            b.push(21);
            b.extend_from_slice(&you.to_le_bytes());
            b.push(names.len() as u8);
            for (id, name) in names {
                let name = truncate(name);
                b.extend_from_slice(&id.to_le_bytes());
                b.push(name.len() as u8);
                b.extend_from_slice(name.as_bytes());
            }
        }
        Msg::Look { id, look } => {
            b.push(8);
            b.extend_from_slice(&id.to_le_bytes());
            b.extend_from_slice(&(look.len() as u16).to_le_bytes());
            b.extend_from_slice(look);
        }
        Msg::State { id, seq, state } => {
            b.push(4);
            b.extend_from_slice(&id.to_le_bytes());
            b.extend_from_slice(&seq.to_le_bytes());
            let (kind, form) = match state.place {
                Place::Interior(f) => (0u8, f),
                Place::Exterior(f) => (1u8, f),
            };
            b.push(kind);
            b.extend_from_slice(&form.to_le_bytes());
            for v in state.feet.iter().chain([&state.yaw, &state.pitch]) {
                b.extend_from_slice(&v.to_le_bytes());
            }
            b.push(state.flags);
            b.extend_from_slice(&state.weapon.to_le_bytes());
            b.extend_from_slice(&state.attacks.to_le_bytes());
            b.push(state.attack_kind);
            b.extend_from_slice(&state.reloads.to_le_bytes());
            let worn = state.worn();
            b.push(worn.len() as u8);
            for w in worn {
                b.extend_from_slice(&w.to_le_bytes());
            }
            b.push(state.pipboy);
            b.extend_from_slice(&state.furniture.to_le_bytes());
            b.push(state.more);
            let e = &state.emote;
            b.extend_from_slice(&[e.id, e.variant, e.phase, e.step]);
            b.extend_from_slice(&e.t.to_le_bytes());
            b.push(state.health);
            b.push(state.weapon_mods);
            b.extend_from_slice(&state.ammo.to_le_bytes());
        }
        Msg::Bye { id } => {
            b.push(5);
            b.extend_from_slice(&id.to_le_bytes());
        }
        Msg::Restarting => b.push(28),
        Msg::Npcs { seq, npcs } => {
            b.push(9);
            b.extend_from_slice(&seq.to_le_bytes());
            b.push(npcs.len() as u8);
            for n in npcs {
                b.extend_from_slice(&n.reference.to_le_bytes());
                for v in n.feet.iter().chain([&n.heading, &n.pitch]) {
                    b.extend_from_slice(&v.to_le_bytes());
                }
                b.push(n.flags);
                b.extend_from_slice(&n.weapon.to_le_bytes());
                b.push(n.attacks);
                b.extend_from_slice(&n.furniture.to_le_bytes());
                b.extend_from_slice(&n.base.to_le_bytes());
                b.extend_from_slice(&((n.level & 0x7FFF) | if n.hostile { 0x8000 } else { 0 }).to_le_bytes());
                b.push(n.rolls.min(127) | if n.all_levels { 128 } else { 0 });
                b.extend_from_slice(&n.space.to_le_bytes());
                b.push(n.health);
            }
        }
        Msg::Hit { id, hit } => {
            b.push(10);
            b.extend_from_slice(&id.to_le_bytes());
            b.push(hit.len() as u8);
            b.extend_from_slice(hit);
        }
        Msg::Unlock { reference, terminal } => {
            b.push(12);
            b.extend_from_slice(&reference.to_le_bytes());
            b.push(u8::from(*terminal));
        }
        Msg::Clock(c) => {
            b.push(13);
            for v in [c.year, c.month, c.day, c.hour, c.days_passed, c.scale] {
                b.extend_from_slice(&v.to_le_bytes());
            }
        }
        Msg::Lines { seq, lines } => {
            b.push(17);
            b.extend_from_slice(&seq.to_le_bytes());
            b.push(lines.len() as u8);
            for l in lines {
                for v in [l.speaker, l.target, l.topic, l.info] {
                    b.extend_from_slice(&v.to_le_bytes());
                }
                b.extend_from_slice(&l.remaining.to_le_bytes());
                b.push(l.flags);
                b.extend_from_slice(&l.conversation.to_le_bytes());
            }
        }
        Msg::Presence { list, serial, page, pages, refs } => {
            b.push(19);
            b.push(*list);
            b.extend_from_slice(&serial.to_le_bytes());
            b.extend_from_slice(&page.to_le_bytes());
            b.extend_from_slice(&pages.to_le_bytes());
            b.extend_from_slice(&(refs.len() as u16).to_le_bytes());
            for (r, on) in refs {
                b.extend_from_slice(&r.to_le_bytes());
                b.push(u8::from(*on));
            }
        }
        Msg::Campfire { reference } => {
            b.push(22);
            b.extend_from_slice(&reference.to_le_bytes());
        }
        Msg::Wear { npcs } => {
            b.push(23);
            b.push(npcs.len().min(WEAR_PAGE) as u8);
            for (r, items) in npcs.iter().take(WEAR_PAGE) {
                b.extend_from_slice(&r.to_le_bytes());
                b.push(items.len().min(WEAR_ITEMS) as u8);
                for i in items.iter().take(WEAR_ITEMS) {
                    b.extend_from_slice(&i.to_le_bytes());
                }
            }
        }
        Msg::Door { reference, open } => {
            b.push(20);
            b.extend_from_slice(&reference.to_le_bytes());
            b.push(u8::from(*open));
        }
        Msg::Table { id, table, game, seq, blob } => {
            b.push(15);
            b.extend_from_slice(&id.to_le_bytes());
            b.extend_from_slice(&table.to_le_bytes());
            b.push(*game);
            b.extend_from_slice(&seq.to_le_bytes());
            b.extend_from_slice(&(blob.len() as u16).to_le_bytes());
            b.extend_from_slice(blob);
        }
        Msg::Anim { id, seq, cue } => {
            b.push(16);
            b.extend_from_slice(&id.to_le_bytes());
            b.extend_from_slice(&seq.to_le_bytes());
            b.extend_from_slice(&[cue.kind, cue.style, u8::from(cue.power_armor)]);
            b.extend_from_slice(&cue.item.to_le_bytes());
            for t in [&cue.edid, &cue.clip] {
                let n = t.len().min(ANIM_TEXT_MAX);
                b.push(n as u8);
                b.extend_from_slice(&t.as_bytes()[..n]);
            }
        }
        Msg::Progress { id, seq, what } => {
            b.push(18);
            b.extend_from_slice(&id.to_le_bytes());
            b.extend_from_slice(&seq.to_le_bytes());
            put_progress(&mut b, what);
        }
        Msg::Rel { epoch, lane, frame } => {
            b.push(30);
            b.extend_from_slice(&epoch.to_le_bytes());
            b.push(*lane);
            b.extend_from_slice(&frame.ack.to_le_bytes());
            b.extend_from_slice(&frame.first.to_le_bytes());
            b.extend_from_slice(&(frame.items.len() as u16).to_le_bytes());
            for item in &frame.items {
                b.extend_from_slice(&(item.len() as u16).to_le_bytes());
                b.extend_from_slice(item);
            }
        }
        Msg::Inputs { first, frames } => {
            b.push(11);
            b.extend_from_slice(&first.to_le_bytes());
            let frames: Vec<_> = frames.iter().take(INPUTS_MAX).collect();
            b.push(frames.len() as u8);
            for f in frames {
                let q = |v: f32| (v.clamp(-32_000.0, 32_000.0).round() as i16).to_le_bytes();
                b.extend_from_slice(&q(f.velocity[0]));
                b.extend_from_slice(&q(f.velocity[1]));
                b.extend_from_slice(&q(f.vertical));
                b.push(u8::from(f.jump) | if f.view.is_some() { 2 } else { 0 });
                let a = f.view.map_or(0.0, |v| v[1].atan2(v[0]).rem_euclid(std::f32::consts::TAU));
                b.extend_from_slice(&((a / std::f32::consts::TAU * 65_535.0).round() as u16).to_le_bytes());
            }
        }
        Msg::MoveAck(a) => {
            b.push(24);
            b.extend_from_slice(&a.seq.to_le_bytes());
            let (kind, form) = match a.place {
                Place::Interior(f) => (0u8, f),
                Place::Exterior(f) => (1u8, f),
            };
            b.push(kind);
            b.extend_from_slice(&form.to_le_bytes());
            for v in a.feet.iter().chain([&a.vertical_speed]) {
                b.extend_from_slice(&v.to_le_bytes());
            }
            b.push(u8::from(a.grounded) | if a.swimming { 2 } else { 0 });
        }
        Msg::Voice { id, seq, level, frame } => {
            b.push(32);
            b.extend_from_slice(&id.to_le_bytes());
            b.extend_from_slice(&seq.to_le_bytes());
            b.push(*level);
            b.extend_from_slice(&(frame.len().min(VOICE_MAX) as u16).to_le_bytes());
            b.extend_from_slice(&frame[..frame.len().min(VOICE_MAX)]);
        }
        Msg::Falls { id, ms, falls } => {
            b.push(33);
            b.extend_from_slice(&id.to_le_bytes());
            b.extend_from_slice(&ms.to_le_bytes());
            let falls = &falls[..falls.len().min(FALLS_MAX)];
            b.push(falls.len() as u8);
            for f in falls {
                f.write(&mut b);
            }
        }
        Msg::Actors { seq, ms, poses } => {
            b.push(31);
            b.extend_from_slice(&seq.to_le_bytes());
            b.extend_from_slice(&ms.to_le_bytes());
            b.push(poses.len().min(crate::repl::ACTORS_PER_PACKET) as u8);
            for p in poses.iter().take(crate::repl::ACTORS_PER_PACKET) {
                p.write(&mut b);
            }
        }
    }
    b
}

/// A [`Progress`]'s tag and fields (after a [`Msg::Progress`]'s header).
pub(super) fn put_progress(b: &mut Vec<u8>, what: &Progress) {
    match what {
        Progress::KillCredit { to, target, target_base, npc, xp, karma, killer, infamy } => {
            b.push(9);
            b.push(*to);
            b.extend_from_slice(&target.to_le_bytes());
            b.extend_from_slice(&target_base.to_le_bytes());
            b.push(*npc as u8);
            b.extend_from_slice(&xp.to_le_bytes());
            b.extend_from_slice(&karma.to_le_bytes());
            b.push(*killer as u8);
            let n = infamy.len().min(255);
            b.push(n as u8);
            for (r, d) in &infamy[..n] {
                b.extend_from_slice(&r.to_le_bytes());
                b.extend_from_slice(&d.to_le_bytes());
            }
        }
        Progress::HitCredit { to, target, weapon, part, dealt, critical, crippled, player } => {
            b.push(10);
            b.push(*to);
            for v in [target, weapon, part, dealt, player] {
                b.extend_from_slice(&v.to_le_bytes());
            }
            b.push(*critical as u8);
            b.push(*crippled as u8);
        }
        Progress::TalkStart { npc } => {
            b.push(13);
            b.extend_from_slice(&npc.to_le_bytes());
        }
        Progress::TalkChoose { index } => b.extend_from_slice(&[14, *index]),
        Progress::TalkLeave => b.push(15),
        Progress::TalkSkip { lines, response } => {
            b.push(28);
            b.extend_from_slice(&lines.to_le_bytes());
            b.push(*response);
        }
        Progress::CharacterPart { to, serial, index, total, bytes } => {
            b.extend_from_slice(&[18, *to]);
            b.extend_from_slice(&serial.to_le_bytes());
            b.extend_from_slice(&index.to_le_bytes());
            b.extend_from_slice(&total.to_le_bytes());
            let n = bytes.len().min(u16::MAX as usize);
            b.extend_from_slice(&(n as u16).to_le_bytes());
            b.extend_from_slice(&bytes[..n]);
        }
        Progress::PlayerChange { to, xp, karma, item, count } => {
            b.extend_from_slice(&[17, *to]);
            b.extend_from_slice(&xp.to_le_bytes());
            b.extend_from_slice(&karma.to_le_bytes());
            b.extend_from_slice(&item.to_le_bytes());
            b.extend_from_slice(&count.to_le_bytes());
        }
        Progress::TalkView { to, serial, index, total, bytes } => {
            b.extend_from_slice(&[19, *to]);
            b.extend_from_slice(&serial.to_le_bytes());
            b.extend_from_slice(&index.to_le_bytes());
            b.extend_from_slice(&total.to_le_bytes());
            let n = bytes.len().min(u16::MAX as usize);
            b.extend_from_slice(&(n as u16).to_le_bytes());
            b.extend_from_slice(&bytes[..n]);
        }
        Progress::CharSync { to, serial, index, total, bytes } => {
            b.extend_from_slice(&[20, *to]);
            b.extend_from_slice(&serial.to_le_bytes());
            b.extend_from_slice(&index.to_le_bytes());
            b.extend_from_slice(&total.to_le_bytes());
            let n = bytes.len().min(u16::MAX as usize);
            b.extend_from_slice(&(n as u16).to_le_bytes());
            b.extend_from_slice(&bytes[..n]);
        }
        Progress::CharDelta { to, items, health, xp } => {
            b.extend_from_slice(&[21, *to]);
            let n = items.len().min(CHAR_DELTA_ITEMS);
            b.push(n as u8);
            for (form, count) in &items[..n] {
                b.extend_from_slice(&form.to_le_bytes());
                b.extend_from_slice(&count.to_le_bytes());
            }
            b.push(u8::from(health.is_some()) | if xp.is_some() { 2 } else { 0 });
            if let Some(h) = health {
                b.extend_from_slice(&h.to_le_bytes());
            }
            if let Some(x) = xp {
                b.extend_from_slice(&x.to_le_bytes());
            }
        }
        Progress::Intents { serial, list } => {
            b.push(22);
            b.extend_from_slice(&serial.to_le_bytes());
            let n = list.len().min(INTENTS_MAX);
            b.push(n as u8);
            for (kind, form, value) in &list[..n] {
                b.push(*kind);
                b.extend_from_slice(&form.to_le_bytes());
                b.extend_from_slice(&value.to_le_bytes());
            }
        }
        Progress::Gain { serial, reference, form, count } => {
            b.push(24);
            for v in [serial, reference, form] {
                b.extend_from_slice(&v.to_le_bytes());
            }
            b.extend_from_slice(&count.to_le_bytes());
        }
        Progress::LevelUp { serial, bytes } => {
            b.push(26);
            b.extend_from_slice(&serial.to_le_bytes());
            let n = bytes.len().min(LEVEL_UP_MAX);
            b.extend_from_slice(&(n as u16).to_le_bytes());
            b.extend_from_slice(&bytes[..n]);
        }
        Progress::Special { serial, code } => {
            b.push(27);
            b.extend_from_slice(&serial.to_le_bytes());
            b.extend_from_slice(&code.to_le_bytes());
        }
        Progress::Hurt { cause, amount } => {
            b.extend_from_slice(&[25, *cause]);
            b.extend_from_slice(&amount.to_le_bytes());
        }
        Progress::InvCheck { serial, sum } => {
            b.push(23);
            b.extend_from_slice(&serial.to_le_bytes());
            b.extend_from_slice(&sum.to_le_bytes());
        }
        Progress::OnlineReward { to, quest, xp, caps, item, count } => {
            b.push(12);
            b.push(*to);
            for v in [quest, xp, caps, item, count] {
                b.extend_from_slice(&v.to_le_bytes());
            }
        }
    }
}

/// A [`Progress`] as [`put_progress`] wrote it.
pub(super) fn get_progress(r: &mut Reader) -> Option<Progress> {
    Some(match r.u8()? {
        9 => {
            let (to, target, target_base, npc, xp, karma, killer) = (r.u8()?, r.u32()?, r.u32()?, r.u8()? != 0, r.u32()?, r.u32()? as i32, r.u8()? != 0);
            let n = r.u8()?;
            let infamy = (0..n).map(|_| Some((r.u32()?, r.u32()? as i32))).collect::<Option<Vec<_>>>()?;
            Progress::KillCredit { to, target, target_base, npc, xp, karma, killer, infamy }
        }
        10 => Progress::HitCredit { to: r.u8()?, target: r.u32()?, weapon: r.u32()?, part: r.u32()?, dealt: r.u32()?, player: r.u32()?, critical: r.u8()? != 0, crippled: r.u8()? != 0 },
        13 => Progress::TalkStart { npc: r.u32()? },
        14 => Progress::TalkChoose { index: r.u8()? },
        15 => Progress::TalkLeave,
        28 => Progress::TalkSkip { lines: r.u32()?, response: r.u8()? },
        18 => {
            let (to, serial, index, total) = (r.u8()?, r.u32()?, r.u16()?, r.u16()?);
            let n = r.u16()? as usize;
            Progress::CharacterPart { to, serial, index, total, bytes: (0..n).map(|_| r.u8()).collect::<Option<Vec<u8>>>()? }
        }
        17 => Progress::PlayerChange { to: r.u8()?, xp: r.u32()? as i32, karma: r.u32()? as i32, item: r.u32()?, count: r.u32()? as i32 },
        // 0-8 and 11: story online's (removed, protocol 144); 16: the whole view in one
        // message (protocol 140-142). Neither is sent any more.
        19 => {
            let (to, serial, index, total) = (r.u8()?, r.u32()?, r.u16()?, r.u16()?);
            let n = r.u16()? as usize;
            Progress::TalkView { to, serial, index, total, bytes: (0..n).map(|_| r.u8()).collect::<Option<Vec<u8>>>()? }
        }
        12 => Progress::OnlineReward { to: r.u8()?, quest: r.u32()?, xp: r.u32()?, caps: r.u32()?, item: r.u32()?, count: r.u32()? },
        20 => {
            let (to, serial, index, total) = (r.u8()?, r.u32()?, r.u16()?, r.u16()?);
            let n = r.u16()? as usize;
            Progress::CharSync { to, serial, index, total, bytes: (0..n).map(|_| r.u8()).collect::<Option<Vec<u8>>>()? }
        }
        21 => {
            let to = r.u8()?;
            let n = r.u8()? as usize;
            if n > CHAR_DELTA_ITEMS {
                return None;
            }
            let items = (0..n).map(|_| Some((r.u32()?, r.u32()? as i32))).collect::<Option<Vec<_>>>()?;
            let bits = r.u8()?;
            if bits & !3 != 0 {
                return None;
            }
            let health = if bits & 1 != 0 { Some(r.f32()?).filter(|h| h.is_finite()) } else { None };
            if bits & 1 != 0 && health.is_none() {
                return None;
            }
            let xp = if bits & 2 != 0 { Some(r.u32()? as i32) } else { None };
            Progress::CharDelta { to, items, health, xp }
        }
        22 => {
            let serial = r.u32()?;
            let n = r.u8()? as usize;
            if n > INTENTS_MAX {
                return None;
            }
            let list = (0..n).map(|_| Some((r.u8()?, r.u32()?, r.u32()? as i32))).collect::<Option<Vec<_>>>()?;
            if list.iter().any(|&(k, _, _)| k > intent::CARE) {
                return None;
            }
            Progress::Intents { serial, list }
        }
        23 => Progress::InvCheck { serial: r.u32()?, sum: r.u32()? },
        26 => {
            let serial = r.u32()?;
            let n = r.u16()? as usize;
            if n > LEVEL_UP_MAX {
                return None;
            }
            Progress::LevelUp { serial, bytes: (0..n).map(|_| r.u8()).collect::<Option<Vec<u8>>>()? }
        }
        27 => Progress::Special { serial: r.u32()?, code: r.u16()? },
        25 => {
            let cause = r.u8()?;
            let amount = r.f32()?;
            if !amount.is_finite() || amount < 0.0 {
                return None;
            }
            Progress::Hurt { cause, amount }
        }
        24 => Progress::Gain { serial: r.u32()?, reference: r.u32()?, form: r.u32()?, count: r.u32()? as i32 },
        _ => return None,
    })
}

pub(super) fn decode(b: &[u8]) -> Option<Msg> {
    let rest = b.strip_prefix(&MAGIC)?;
    let (version, rest) = rest.split_first_chunk::<2>()?;
    if u16::from_le_bytes(*version) != VERSION {
        return None;
    }
    let (&kind, rest) = rest.split_first()?;
    let mut r = Reader(rest);
    let msg = match kind {
        1 => {
            let token = r.u64()?;
            let epoch = r.u16()?;
            let len = r.u8()? as usize;
            if len > NAME_MAX {
                return None;
            }
            Msg::Hello { token, epoch, name: String::from_utf8_lossy(r.take(len)?).into_owned() }
        }
        2 => Msg::Welcome { id: r.u8()?, epoch: r.u16()? },
        30 => {
            let epoch = r.u16()?;
            let lane = r.u8()?;
            let ack = r.u32()?;
            let first = r.u32()?;
            let n = r.u16()? as usize;
            if n > 1500 {
                return None;
            }
            let mut items = Vec::with_capacity(n);
            for _ in 0..n {
                let len = r.u16()? as usize;
                items.push(r.take(len)?.to_vec());
            }
            Msg::Rel { epoch, lane, frame: Frame { ack, first, items } }
        }
        31 => {
            let seq = r.u32()?;
            let ms = r.u32()?;
            let n = r.u8()? as usize;
            if n > crate::repl::ACTORS_PER_PACKET {
                return None;
            }
            let bytes = r.take(n * crate::repl::ACTOR_BYTES)?;
            let mut pr = crate::repl::Reader(bytes);
            let poses = (0..n).map(|_| ActorPose::read(&mut pr)).collect::<Option<Vec<_>>>()?;
            Msg::Actors { seq, ms, poses }
        }
        11 => {
            let first = r.u32()?;
            let count = r.u8()? as usize;
            if count > INPUTS_MAX {
                return None;
            }
            let mut frames = Vec::with_capacity(count);
            for _ in 0..count {
                let (vx, vy, vz) = (r.u16()? as i16, r.u16()? as i16, r.u16()? as i16);
                let bits = r.u8()?;
                let a = f32::from(r.u16()?) / 65_535.0 * std::f32::consts::TAU;
                frames.push(InputFrame { velocity: [f32::from(vx), f32::from(vy)], vertical: f32::from(vz), jump: bits & 1 != 0, view: (bits & 2 != 0).then(|| [a.cos(), a.sin()]) });
            }
            Msg::Inputs { first, frames }
        }
        24 => {
            let seq = r.u32()?;
            let place = match (r.u8()?, r.u32()?) {
                (0, f) => Place::Interior(f),
                (1, f) => Place::Exterior(f),
                _ => return None,
            };
            let feet = [r.f32()?, r.f32()?, r.f32()?];
            let vertical_speed = r.f32()?;
            let bits = r.u8()?;
            if !feet.iter().chain([&vertical_speed]).all(|v| v.is_finite()) {
                return None;
            }
            Msg::MoveAck(MoveAck { seq, place, feet, vertical_speed, grounded: bits & 1 != 0, swimming: bits & 2 != 0 })
        }
        3 => Msg::Full,
        4 => {
            let id = r.u32()?;
            let seq = r.u32()?;
            let place = match (r.u8()?, r.u32()?) {
                (0, f) => Place::Interior(f),
                (1, f) => Place::Exterior(f),
                _ => return None,
            };
            let feet = [r.f32()?, r.f32()?, r.f32()?];
            let (yaw, pitch) = (r.f32()?, r.f32()?);
            if !feet.iter().chain([&yaw, &pitch]).all(|v| v.is_finite()) {
                return None;
            }
            let mut state = PlayerState::at(place, feet, yaw);
            state.pitch = pitch;
            state.flags = r.u8()?;
            state.weapon = r.u32()?;
            state.attacks = r.u16()?;
            state.attack_kind = r.u8()?;
            state.reloads = r.u16()?;
            let n = r.u8()? as usize;
            if n > MAX_WORN {
                return None;
            }
            for w in &mut state.worn[..n] {
                *w = r.u32()?;
            }
            state.worn_len = n as u8;
            state.pipboy = r.u8()?;
            state.furniture = r.u32()?;
            state.more = r.u8()?;
            state.emote = EmoteState { id: r.u8()?, variant: r.u8()?, phase: r.u8()?, step: r.u8()?, t: r.f32()? };
            if !state.emote.t.is_finite() {
                return None;
            }
            state.health = r.u8()?;
            state.weapon_mods = r.u8()? & 7;
            state.ammo = r.u32()?;
            Msg::State { id, seq, state }
        }
        5 => Msg::Bye { id: r.u32()? },
        28 => Msg::Restarting,
        6 => Msg::Who,
        7 => Msg::Ping,
        8 => {
            let id = r.u32()?;
            let len = u16::from_le_bytes(r.take(2)?.try_into().ok()?) as usize;
            if len > LOOK_MAX {
                return None;
            }
            Msg::Look { id, look: r.take(len)?.to_vec() }
        }
        9 => {
            let seq = r.u32()?;
            let n = r.u8()? as usize;
            if n > NPCS_PER_PACKET {
                return None;
            }
            let mut npcs = Vec::with_capacity(n);
            for _ in 0..n {
                let reference = r.u32()?;
                let feet = [r.f32()?, r.f32()?, r.f32()?];
                let (heading, pitch) = (r.f32()?, r.f32()?);
                if !feet.iter().chain([&heading, &pitch]).all(|v| v.is_finite()) {
                    return None;
                }
                let (flags, weapon, attacks, furniture, base, level, look, space, health) = (r.u8()?, r.u32()?, r.u8()?, r.u32()?, r.u32()?, r.u16()?, r.u8()?, r.u32()?, r.u8()?);
                npcs.push(NpcState { reference, feet, heading, pitch, flags, weapon, attacks, furniture, base, level: level & 0x7FFF, all_levels: look & 128 != 0, rolls: look & 127, hostile: level & 0x8000 != 0, space, health });
            }
            Msg::Npcs { seq, npcs }
        }
        10 => {
            let id = r.u16()?;
            let len = r.u8()? as usize;
            if len > HIT_MAX {
                return None;
            }
            Msg::Hit { id, hit: r.take(len)?.to_vec() }
        }
        12 => Msg::Unlock { reference: r.u32()?, terminal: r.u8()? != 0 },
        32 => {
            let (id, seq, level) = (r.u32()?, r.u16()?, r.u8()?);
            let len = r.u16()? as usize;
            if len > VOICE_MAX {
                return None;
            }
            Msg::Voice { id, seq, level, frame: r.take(len)?.to_vec() }
        }
        33 => {
            let (id, ms) = (r.u32()?, r.u32()?);
            let n = r.u8()? as usize;
            if n > FALLS_MAX {
                return None;
            }
            let mut fr = crate::repl::Reader(r.0);
            let falls = (0..n).map(|_| Fall::read(&mut fr)).collect::<Option<Vec<_>>>()?;
            r.0 = fr.0;
            Msg::Falls { id, ms, falls }
        }
        // 14 was a player reviving another: gone with protocol 194 (nobody is revived).
        15 => {
            let (id, table, game, seq) = (r.u32()?, r.u32()?, r.u8()?, r.u32()?);
            let len = r.u16()? as usize;
            if len > TABLE_MAX {
                return None;
            }
            Msg::Table { id, table, game, seq, blob: r.take(len)?.to_vec() }
        }
        16 => {
            let (id, seq) = (r.u32()?, r.u16()?);
            let (kind, style, power_armor, item) = (r.u8()?, r.u8()?, r.u8()? != 0, r.u32()?);
            let mut text = || -> Option<String> {
                let len = r.u8()? as usize;
                if len > ANIM_TEXT_MAX {
                    return None;
                }
                Some(String::from_utf8_lossy(r.take(len)?).into_owned())
            };
            let (edid, clip) = (text()?, text()?);
            Msg::Anim { id, seq, cue: AnimCue { kind, style, power_armor, item, edid, clip } }
        }
        18 => {
            let (id, seq) = (r.u32()?, r.u16()?);
            let what = get_progress(&mut r)?;
            Msg::Progress { id, seq, what }
        }
        13 => Msg::Clock(ClockView { year: r.f32()?, month: r.f32()?, day: r.f32()?, hour: r.f32()?, days_passed: r.f32()?, scale: r.f32().unwrap_or(0.0) }),
        17 => {
            let seq = r.u32()?;
            let n = r.u8()? as usize;
            if n > LINES_MAX {
                return None;
            }
            let mut lines = Vec::with_capacity(n);
            for _ in 0..n {
                let (speaker, target, topic, info) = (r.u32()?, r.u32()?, r.u32()?, r.u32()?);
                let remaining = r.f32()?;
                if !remaining.is_finite() {
                    return None;
                }
                lines.push(LineView { speaker, target, topic, info, remaining, flags: r.u8()?, conversation: r.u16()? });
            }
            Msg::Lines { seq, lines }
        }
        19 => {
            let (list, serial, page, pages, n) = (r.u8()?, r.u32()?, r.u16()?, r.u16()?, r.u16()? as usize);
            if n > PRESENCE_PAGE || page >= pages || list as usize >= LISTS {
                return None;
            }
            let mut refs = Vec::with_capacity(n);
            for _ in 0..n {
                refs.push((r.u32()?, r.u8()? != 0));
            }
            Msg::Presence { list, serial, page, pages, refs }
        }
        20 => Msg::Door { reference: r.u32()?, open: r.u8()? != 0 },
        22 => Msg::Campfire { reference: r.u32()? },
        23 => {
            let n = r.u8()? as usize;
            if n > WEAR_PAGE {
                return None;
            }
            let mut npcs = Vec::with_capacity(n);
            for _ in 0..n {
                let reference = r.u32()?;
                let k = r.u8()? as usize;
                if k > WEAR_ITEMS {
                    return None;
                }
                let mut items = Vec::with_capacity(k);
                for _ in 0..k {
                    items.push(r.u32()?);
                }
                npcs.push((reference, items));
            }
            Msg::Wear { npcs }
        }
        21 => {
            let you = r.u32()?;
            let n = r.u8()? as usize;
            if n > NAMES_PAGE {
                return None;
            }
            let mut names = Vec::with_capacity(n);
            for _ in 0..n {
                let id = r.u32()?;
                let len = r.u8()? as usize;
                if len > NAME_MAX {
                    return None;
                }
                names.push((id, String::from_utf8_lossy(r.take(len)?).into_owned()));
            }
            Msg::Names { you, names }
        }
        _ => return None,
    };
    r.0.is_empty().then_some(msg)
}

pub(super) struct Reader<'a>(pub(super) &'a [u8]);

impl<'a> Reader<'a> {
    pub(super) fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        if self.0.len() < n {
            return None;
        }
        let (head, tail) = self.0.split_at(n);
        self.0 = tail;
        Some(head)
    }
    pub(super) fn u8(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }
    pub(super) fn u16(&mut self) -> Option<u16> {
        self.take(2).map(|b| u16::from_le_bytes(b.try_into().unwrap()))
    }
    pub(super) fn u32(&mut self) -> Option<u32> {
        self.take(4).map(|b| u32::from_le_bytes(b.try_into().unwrap()))
    }
    pub(super) fn u64(&mut self) -> Option<u64> {
        self.take(8).map(|b| u64::from_le_bytes(b.try_into().unwrap()))
    }
    pub(super) fn f32(&mut self) -> Option<f32> {
        self.take(4).map(|b| f32::from_le_bytes(b.try_into().unwrap()))
    }
}

impl Progress {
    /// Its bytes on the wire after the kind (an online server's inbound gate weighs a
    /// player's progress by it).
    pub fn wire_len(&self) -> usize {
        let mut b = Vec::new();
        put_progress(&mut b, self);
        b.len()
    }
}
