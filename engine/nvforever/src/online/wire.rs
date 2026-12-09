//! How the game's own payloads go over the link (`nvf_net::net` carries them as bytes): a
//! player's look, a hit and a hurt. Shared by the server and the players.

use nvf_net::net::PlayerId;
use crate::online::*;

/// A look as it goes over the link: 0 for the player record's own; else 1, the race, sex,
/// hair (0 for bald), hair colour (a flag and RGB), eyes (0 for the race's), the head
/// parts, and the three FaceGen lists, each list a count and its items. After it the
/// character's name: its length and its UTF-8 bytes (at most [`NAME_MAX`]; 0 for none).
/// After the name, when the player chose one, the head the others draw this player as on
/// their maps: its length and the icon's path (`nvf_play::online::heads`, at most
/// [`HEAD_MAX`] bytes; nothing for the plain Vault Boy).
pub fn encode_look(look: Option<&Look>, name: &str, head: &str) -> Vec<u8> {
    let mut b = look_only(look);
    let push = |b: &mut Vec<u8>, s: &str, max: usize| {
        let mut end = s.len().min(max);
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        b.push(end as u8);
        b.extend_from_slice(&s.as_bytes()[..end]);
    };
    push(&mut b, name, NAME_MAX);
    if !head.is_empty() && head.len() <= HEAD_MAX {
        push(&mut b, head, HEAD_MAX);
    }
    b
}

/// The longest map head path sent (bytes) [design: the icons' paths are under 100].
pub const HEAD_MAX: usize = 160;

/// The longest character name sent (bytes) [design: the name menu's names fit].
pub const NAME_MAX: usize = 48;

pub(in crate::online) fn look_only(look: Option<&Look>) -> Vec<u8> {
    let Some(l) = look else { return vec![0] };
    let mut b = vec![1];
    let id = |b: &mut Vec<u8>, f: Option<FormId>| b.extend_from_slice(&f.map_or(0, |f| f.0).to_le_bytes());
    id(&mut b, Some(l.race));
    b.push(l.female as u8);
    id(&mut b, l.hair);
    match l.hair_color {
        Some(c) => b.extend_from_slice(&[1, c[0], c[1], c[2]]),
        None => b.extend_from_slice(&[0, 0, 0, 0]),
    }
    id(&mut b, l.eyes);
    let parts = &l.head_parts[..l.head_parts.len().min(16)];
    b.push(parts.len() as u8);
    for p in parts {
        id(&mut b, Some(*p));
    }
    for list in [&l.fggs, &l.fgga, &l.fgts] {
        let list = &list[..list.len().min(64)];
        b.push(list.len() as u8);
        for v in list {
            b.extend_from_slice(&v.to_le_bytes());
        }
    }
    b
}

/// [`encode_look`] read back, the look, the name (empty for none, and from a game that
/// sent no name) and the map head (empty for the plain Vault Boy); None for one that is
/// not a look.
pub fn decode_look(b: &[u8]) -> Option<(Option<Look>, String, String)> {
    let mut rd = Reader(b.get(1..)?);
    let look = match *b.first()? {
        0 => None,
        1 => Some(read_look(&mut rd)?),
        _ => return None,
    };
    let text = |rd: &mut Reader| -> Option<String> {
        if rd.0.is_empty() {
            return Some(String::new());
        }
        let n = rd.u8()? as usize;
        let s = rd.0.get(..n)?;
        rd.0 = &rd.0[n..];
        Some(String::from_utf8_lossy(s).into_owned())
    };
    let name = text(&mut rd)?;
    let head = text(&mut rd)?;
    if !rd.0.is_empty() {
        return None;
    }
    Some((look, name, head))
}

pub(in crate::online) fn read_look(rd: &mut Reader) -> Option<Look> {
    let race = FormId(rd.u32()?);
    let female = rd.u8()? != 0;
    let hair = Some(rd.u32()?).filter(|&h| h != 0).map(FormId);
    let c = [rd.u8()?, rd.u8()?, rd.u8()?, rd.u8()?];
    let hair_color = (c[0] != 0).then_some([c[1], c[2], c[3]]);
    let eyes = Some(rd.u32()?).filter(|&e| e != 0).map(FormId);
    let n = rd.u8()? as usize;
    let head_parts = (0..n).map(|_| rd.u32().map(FormId)).collect::<Option<Vec<_>>>()?;
    let list = |rd: &mut Reader| -> Option<Vec<f32>> {
        let n = rd.u8()? as usize;
        (0..n).map(|_| rd.u32().map(f32::from_bits)).collect()
    };
    let (fggs, fgga, fgts) = (list(rd)?, list(rd)?, list(rd)?);
    Some(Look { race, female, hair, hair_color, eyes, head_parts, fggs, fgga, fgts })
}

pub(in crate::online) struct Reader<'a>(&'a [u8]);
impl Reader<'_> {
    fn u8(&mut self) -> Option<u8> {
        let (&v, rest) = self.0.split_first()?;
        self.0 = rest;
        Some(v)
    }

    fn u32(&mut self) -> Option<u32> {
        let v = u32::from_le_bytes(self.0.get(..4)?.try_into().ok()?);
        self.0 = &self.0[4..];
        Some(v)
    }
}

/// The target word of a hit on another player (protocol 183, §26.57): the player's public
/// id follows it. Its puppet's reference is this screen's only.
const PLAYER_TARGET: u32 = u32::MAX;

/// A guest's hit as it goes to the host: the target, damage, weapon (0 for none),
/// location, critical, then 0 or 1 and the limb's condition, share, damage and kind.
pub(in crate::online) fn encode_hit(h: &RelayedHit) -> Vec<u8> {
    encode_hit_on(h, None)
}

/// [`encode_hit`]; on another player (`player`: its public id) the target is
/// [`PLAYER_TARGET`] and the id.
pub(in crate::online) fn encode_hit_on(h: &RelayedHit, player: Option<PlayerId>) -> Vec<u8> {
    let mut b = Vec::with_capacity(44);
    match player {
        Some(p) => {
            b.extend_from_slice(&PLAYER_TARGET.to_le_bytes());
            b.extend_from_slice(&p.to_le_bytes());
        }
        None => b.extend_from_slice(&h.target.0.to_le_bytes()),
    }
    b.extend_from_slice(&h.dealt.to_le_bytes());
    b.extend_from_slice(&h.weapon.map_or(0, |w| w.0).to_le_bytes());
    b.extend_from_slice(&h.location.to_le_bytes());
    b.push(h.critical as u8);
    match h.limb {
        Some(l) => {
            b.push(1);
            b.extend_from_slice(&l.condition.to_le_bytes());
            b.extend_from_slice(&l.health_percent.to_le_bytes());
            b.extend_from_slice(&l.damage.to_le_bytes());
            b.push(l.points as u8);
        }
        None => b.push(0),
    }
    match h.armour {
        // The server took the armour step already (stage 2): what it wore the player's
        // armour by, its damage before armour (protocol 177, §26.38).
        Some(a) if h.taken => {
            b.push(3);
            b.extend_from_slice(&a.raw.to_le_bytes());
        }
        Some(a) => {
            b.push(1);
            for v in [a.raw, a.floor_base, a.part_mult, a.dt_mod.mul, a.dt_mod.add, a.dr_mod.mul, a.dr_mod.add, a.dt_ignored] {
                b.extend_from_slice(&v.to_le_bytes());
            }
            b.push(a.ignores_armour as u8 | (a.resisted as u8) << 1 | (a.miss as u8) << 2);
        }
        // The server took the armour step already (stage 2).
        None if h.taken => b.push(2),
        None => b.push(0),
    }
    // An explosion's place (`RelayedHit::blast_at`, protocol 176): three floats at the
    // end, only for a blast's hit.
    if let Some(at) = h.blast_at.filter(|_| h.location == -1) {
        for v in at {
            b.extend_from_slice(&v.to_le_bytes());
        }
    }
    b
}

/// [`encode_hit`] read back; None for one that is not a hit.
/// A hit on a guest's actor as it goes to that guest: who dealt it (0 for nobody), then
/// the hit as [`encode_hit`] has it.
pub(in crate::online) fn encode_hurt(by: Option<FormId>, h: &RelayedHit) -> Vec<u8> {
    let mut b = by.map_or(0, |b| b.0).to_le_bytes().to_vec();
    b.extend(encode_hit(h));
    b
}

pub(in crate::online) fn decode_hurt(b: &[u8]) -> Option<(Option<FormId>, RelayedHit)> {
    let by = u32::from_le_bytes(b.get(..4)?.try_into().ok()?);
    Some((Some(FormId(by)).filter(|b| b.0 != 0), decode_hit(&b[4..])?))
}

pub(in crate::online) fn decode_hit(b: &[u8]) -> Option<RelayedHit> {
    decode_hit_on(b).map(|(h, _)| h)
}

/// [`encode_hit_on`] read back: the hit (target 0 for a player's) and the player hit.
pub(in crate::online) fn decode_hit_on(b: &[u8]) -> Option<(RelayedHit, Option<PlayerId>)> {
    let mut rd = Reader(b);
    let (target, player) = match rd.u32()? {
        PLAYER_TARGET => (FormId(0), Some(rd.u32()?)),
        t => (FormId(t), None),
    };
    let dealt = f32::from_bits(rd.u32()?);
    let weapon = Some(rd.u32()?).filter(|&w| w != 0).map(FormId);
    let location = rd.u32()? as i32;
    let critical = rd.u8()? != 0;
    let limb = match rd.u8()? {
        0 => None,
        1 => {
            let condition = u16::from_le_bytes([rd.u8()?, rd.u8()?]);
            let health_percent = f64::from_bits(rd.u32()? as u64 | (rd.u32()? as u64) << 32);
            let damage = f64::from_bits(rd.u32()? as u64 | (rd.u32()? as u64) << 32);
            Some(fnv_game::combat::LimbHit { condition, health_percent, damage, points: rd.u8()? != 0 })
        }
        _ => return None,
    };
    let armour_kind = rd.u8()?;
    let armour = match armour_kind {
        0 | 2 => None,
        1 => {
            let mut v = [0.0f32; 8];
            for x in &mut v {
                *x = f32::from_bits(rd.u32()?);
            }
            if !v.iter().all(|x| x.is_finite()) {
                return None;
            }
            let flags = rd.u8()?;
            use fnv_combat::damage::{Affine, ArmourIn};
            Some(ArmourIn {
                raw: v[0],
                floor_base: v[1],
                part_mult: v[2],
                dt_mod: Affine { mul: v[3], add: v[4] },
                dr_mod: Affine { mul: v[5], add: v[6] },
                dt_ignored: v[7],
                ignores_armour: flags & 1 != 0,
                resisted: flags & 2 != 0,
                miss: flags & 4 != 0,
            })
        }
        3 => {
            let raw = f32::from_bits(rd.u32()?);
            if !raw.is_finite() {
                return None;
            }
            Some(fnv_combat::damage::ArmourIn { raw, floor_base: raw, part_mult: 1.0, ..Default::default() })
        }
        _ => return None,
    };
    let blast_at = if location == -1 && rd.0.len() == 12 {
        let at = [f32::from_bits(rd.u32()?), f32::from_bits(rd.u32()?), f32::from_bits(rd.u32()?)];
        Some(at).filter(|a| a.iter().all(|v| v.is_finite()))
    } else {
        None
    };
    (rd.0.is_empty() && dealt.is_finite()).then_some((RelayedHit { target, dealt, weapon, location, critical, limb, armour, taken: matches!(armour_kind, 2 | 3), blast_at }, player))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A player's look, hit and hurt as a stranger might send them (random bytes, real
    /// ones cut and changed): never a panic (docs/design/online-server.md §26.1, stage 4).
    #[test]
    fn the_payloads_take_any_bytes() {
        let mut x: u64 = 0x2545_F491_4F6C_DD1D;
        let mut next = move || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        let look = encode_look(None, "Cass", "interface/icons/heads/a.dds");
        for _ in 0..20_000 {
            let n = (next() % 300) as usize;
            let b: Vec<u8> = (0..n).map(|_| next() as u8).collect();
            let _ = decode_look(&b);
            let _ = decode_hit(&b);
            let _ = decode_hurt(&b);
            let mut l = look.clone();
            let i = (next() as usize) % l.len();
            l[i] = next() as u8;
            l.truncate((next() as usize) % (l.len() + 1));
            let _ = decode_look(&l);
        }
    }

    /// A hit whose armour step the server took goes with the damage the player's armour
    /// wears by (§26.38); one without it stays taken with none.
    #[test]
    fn a_taken_hit_carries_its_wear() {
        let armour = Some(fnv_combat::damage::ArmourIn { raw: 42.5, floor_base: 42.5, part_mult: 1.0, ..Default::default() });
        let h = RelayedHit { target: FormId(7), dealt: 12.0, weapon: None, location: 1, critical: false, limb: None, armour, taken: true, blast_at: None };
        let back = decode_hurt(&encode_hurt(Some(FormId(0x1234)), &h)).expect("a hurt").1;
        assert!(back.taken);
        assert_eq!((back.dealt, back.armour.map(|a| a.raw)), (12.0, Some(42.5)));
        let bare = decode_hit(&encode_hit(&RelayedHit { armour: None, ..h })).expect("a hit");
        assert!(bare.taken && bare.armour.is_none());
    }

    /// A hit on another player names it by its public id, never its slot or a puppet of the
    /// sender's own (§26.57): read back as that id, the target left for the host to find.
    #[test]
    fn a_hit_on_a_player_names_its_public_id() {
        let h = RelayedHit { target: FormId(0xFE00_C003), dealt: 9.0, weapon: Some(FormId(0x1234)), location: 2, critical: true, limb: None, armour: None, taken: false, blast_at: None };
        let (back, player) = decode_hit_on(&encode_hit_on(&h, Some(70_001))).expect("a hit");
        assert_eq!((back.target, player, back.dealt, back.weapon, back.critical), (FormId(0), Some(70_001), 9.0, Some(FormId(0x1234)), true));
        let (npc, none) = decode_hit_on(&encode_hit(&RelayedHit { target: FormId(0x0010_4C1D), ..h })).expect("a hit");
        assert_eq!((npc.target, none), (FormId(0x0010_4C1D), None));
        assert!(decode_hit_on(&PLAYER_TARGET.to_le_bytes()).is_none(), "an id cut off");
    }
}
