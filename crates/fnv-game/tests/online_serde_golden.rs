//! The JSON a server keeps for a character (its database row, `characters.state`) and the
//! level-up choice it is sent, fixed: they read and write back as the same bytes. A change
//! of names in the code must not change the keys; a change of the format is a migration.

use fnv_game::online::character::OnlineCharacter;
use fnv_game::online::kills::{HitCredit, KillCredit};
use fnv_game::online::rules::LevelUpChoice;

fn same<T: serde::Serialize + serde::de::DeserializeOwned>(json: &str) {
    let value: T = serde_json::from_str(json).unwrap();
    assert_eq!(serde_json::to_string(&value).unwrap(), json);
}

#[test]
fn a_character_row_writes_back_the_same() {
    same::<OnlineCharacter>(PLAYER);
}

#[test]
fn credits_and_choices_write_back_the_same() {
    same::<LevelUpChoice>(r#"{"level":4,"skills":[[32,10],[41,5]],"perks":["0x000004D2"]}"#);
    same::<KillCredit>(r#"{"player":"0xFF000002","target":"0x00100000","target_base":"0x00001234","npc":true,"xp":20.0,"karma":-5.0,"killer":true,"infamy":[["0x00001388",1.0]]}"#);
    same::<HitCredit>(r#"{"player":"0xFF000002","target":"0x00100000","weapon":"0x000010E1","part":2,"dealt":12.5,"critical":false,"crippled":true}"#);
}

const PLAYER: &str = r#"{"slot":2,"actor":{"base":"0x00000007","cell":"0x0010480A","pos":[1.5,-2.0,300.0],"rot":[0.0,0.0,1.25],"enabled":true,"deleted":false,"count":1,"open":false,"actor_values":{"strength":6.0},"scale":1.0},"heading_deg":90.0,"pitch_deg":-10.0,"character":{"name":"Courier","female":true,"race":"0x000199B3","level":5,"xp":1234.5,"perks":{"0x000004D2":1},"tag_skills":[32,41,43],"skill_points":{"32":25.0},"notes":["0x000015B3"],"casino_earnings":{"0x00001A0A":250},"character_id":42}}"#;
