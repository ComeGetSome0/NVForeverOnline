//! The server's side of [`crate::online::resources`]: what only an online server runs of it
//! (docs/design/online-server.md §26.156). Moved here unchanged from that file.

#[allow(unused_imports)]
pub(crate) use crate::online::resources::*;

/// A game's report as bytes, and back (`None`: not one, or too long a one).
pub fn report_from_bytes(b: &[u8]) -> Option<Report> {
    serde_json::from_slice::<Report>(b).ok().filter(|r| r.plugins.len() <= super::plugins::MOST && r.archives.len() <= 1000)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(name: &str, fp: &str, folders: &[&str]) -> ArchivePrint {
        ArchivePrint { name: name.into(), fingerprint: fp.into(), files: 3, folders: folders.iter().map(|s| s.to_string()).collect() }
    }

    #[test]
    fn archives_are_the_same_by_name_order_and_fingerprint() {
        let ours = vec![p("Fallout - Textures.bsa", "aa", &[]), p("Fallout - Meshes.bsa", "bb", &["meshes 3 11", "trees 1 22"]), p("Update.bsa", "cc", &[])];
        let upper: Vec<ArchivePrint> = ours.iter().map(|a| ArchivePrint { name: a.name.to_uppercase(), ..a.clone() }).collect();
        assert_eq!(differs(&ours, &upper), None);
        // Voices only (another language): not compared.
        let mut voices = ours.clone();
        voices.insert(1, ArchivePrint { name: "Fallout - Voices1.bsa".into(), fingerprint: "zz".into(), files: 0, folders: vec![] });
        assert_eq!(differs(&ours, &voices), None);
        let mut edited = ours.clone();
        edited[1] = p("Fallout - Meshes.bsa", "bx", &["meshes 3 19", "trees 1 22"]);
        let why = differs(&ours, &edited).unwrap();
        assert!(why.contains("your Fallout - Meshes.bsa is not the server's") && why.contains("(its meshes differ)"), "{why}");
        let why = differs(&ours, &ours[..2]).unwrap();
        assert!(why.contains("Update.bsa (a part of the game) is needed"), "{why}");
        let mut more = ours.clone();
        more.push(p("Fallout - Walls.bsa", "dd", &[]));
        assert!(differs(&ours, &more).unwrap().contains("Fallout - Walls.bsa is not the server's"));
        let swapped = vec![ours[1].clone(), ours[0].clone(), ours[2].clone()];
        assert!(differs(&ours, &swapped).unwrap().contains("Fallout - Textures.bsa must be number 1"));
        // One that could not be read is never the same.
        let mut unread = ours.clone();
        unread[2].fingerprint.clear();
        assert!(differs(&ours, &unread).is_some());
    }

    #[test]
    fn what_a_server_hands_out_loose() {
        for k in ["meshes\\characters\\_male\\locomotion\\mtrunforward.kf", "textures\\menus\\pool.dds", "sound\\fx\\x.wav", "sound\\voice\\mod.esp\\a.ogg", "menus\\minigames\\pool.xml"] {
            assert!(server_shares_loose(k), "{k}");
        }
        for k in ["music\\loc\\a.mp3", "sound\\songs\\radio\\a.mp3", "video\\fnvintro.bik", "shaders\\shaderpackage002.sdp", "nvse\\plugins\\x.dll", "textures\\fonts\\monofonto_large.fnt", "meshes"] {
            assert!(!server_shares_loose(k), "{k}");
        }
        assert!(compared("Fallout - Meshes.bsa") && compared("DeadMoney - Main.bsa"));
        assert!(!compared("Fallout - Invalidation.bsa") && !compared("NewVegasAdditions - Main.bsa"));
    }

    #[test]
    fn a_player_keeps_its_own_fonts_and_no_walls() {
        for k in ["textures\\fonts\\monofonto_large_0_lod_a.tex", "textures\\interface\\hud\\x.dds", "sound\\voice\\falloutnv.esm\\a.ogg"] {
            assert!(own_loose(k), "{k}");
        }
        for k in ["textures\\architecture\\wall.dds", "meshes\\architecture\\wall.nif", "textures\\fontsx\\a.dds"] {
            assert!(!own_loose(k), "{k}");
        }
    }

    #[test]
    fn a_report_reads_back() {
        let r = Report { plugins: vec![crate::online::plugins::Entry { name: "FalloutNV.esm".into(), size: 3, sha256: "aa".into(), ..Default::default() }], archives: vec![p("Update.bsa", "cc", &[])] };
        assert_eq!(report_from_bytes(&serde_json::to_vec(&r).unwrap()), Some(r));
        assert_eq!(report_from_bytes(b"[]"), None, "a bare list (an older game) is none");
    }
}
