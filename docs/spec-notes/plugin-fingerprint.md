# A plugin's fingerprint: its records but for their shown text

NVForever's own construction (`fnv_esm::fingerprint`), not a format of the original: a way
to tell whether two copies of a master load the same records when their language differs.
The online server compares the game's masters by it (docs/design/online-server.md §26.15);
`fnvtool masters fingerprint --data <Data>` prints it [design].

## What goes in

Per record, in file order [design]:
- its type, its flags without the compressed bit (0x00040000: how the record is stored, not
  what it says; esm.md) and its FormID;
- the type and label of the group it sits in (a reference's cell, a cell's block);
- each subrecord that is not shown text: its type, its length (u32) and its bytes, after
  decompression.

Left out [design]: the record header's version-control fields and form version (the
creation kit's bookkeeping, esm.md), the group headers' stamps, and of the `TES4` header
everything but its master names (its record count, next object ID, author and description
are bookkeeping or text).

The records are hashed in runs of 4096 on all threads; a record type's digest is the
SHA-256 of its runs' digests in order, and the plugin's the SHA-256 of the format name
`nvf-plugin-fingerprint-1`, the master names and each type's count and digest in type
order [design]. FalloutNV.esm (245 MB) takes 0.23 s [observed: release-quick build, the
owner's machine, 2026-12-04].

## Shown text

A subrecord is text when it is one of these [hypothesis: the fields a translation
changes, from what each field shows in the game; esm.md "Text": FNV keeps its strings
inline]:

| Record | Fields |
|---|---|
| any | `FULL` (name), `DESC` (description; a book's text), `XATO` (activation prompt) |
| `GMST` | `DATA` of a setting whose editor ID starts with `s` (a string setting) |
| `INFO` | `NAM1` (the line), `NAM2`, `NAM3` (notes), `RNAM` (the player's prompt) |
| `TERM` | `ITXT` (a menu item), `RNAM` (its result text) |
| `MESG` | `ITXT` (a button) |
| `QUST` | `CNAM` (a log entry), `NNAM` (an objective) |
| `NOTE` | `TNAM` (its text) |
| `DIAL` | `TDUM` (a topic's shown text) |
| `REGN` | `RDMP` (a map name) |
| `AVIF` | `ANAM` (a short name) |

The same four letters in other records are not text (a quest's `CNAM` is, an NPC's is not)
[design]. Not looked at: whether a localized FNV install differs from another in any other
field; the report says so field by field (`--fields`), so two installs' reports tell
[hypothesis to check: a friend's install of another language].

## Language plugins

A localized install may keep the English masters and put its text in
`<master>_lang.esp` [observed: a Russian install, fonts.md §2.1]. Such a plugin **changes
only text** when each of its records is one of its master's (its FormID read through its
own master list) and the record, but for its shown text, is the same bytes as the master's
(`fnv_esm::fingerprint::text_only`) [design]. FormIDs inside fields are compared as
bytes: a language plugin whose master list numbers plugins otherwise than its master's own
does not pass, though it may change only text [design: on the safe side]. The owner's
install's `FalloutNV_lang.esp` is 56 bytes with no records [observed].

The Russian language of the Steam install (2026-12-27) [observed: read field by field, counts only]:

- Its masters are the English ones with the same fingerprints; its text is in ten
  `<master>_lang.esp`. Only three of them (Caravan, Classic and Tribal Pack) change text
  alone. `FalloutNV_lang.esp` has 54 453 records: its 22 584 `INFO` have another `PNAM`, 3241
  `NPC_` another `AIDT`, 1720 another `DNAM`; 1255 are string settings (`GMST`) of its own.
- A translated record holds as many of each text field as the master's, in the same order,
  but for 38 `DIAL` and one `NPC_` that have a `FULL` where the master's has none.
- Fields outside the table above hold translated names too: `WEAP` `VANM`, `AMMO` `ONAM`,
  `BPTD` `BPTN`, `PERK` `EPF2`.

So an online server's player takes only the text of its language plugins
(`fnv_esm::text_overlay`) [design]: a text field, one of the table's or of the last line's
(and `AMMO` `QNAM`), is replaced in every loaded plugin's record where its bytes are the
master's, by the translation of that field; the string settings of a language plugin's own
that no plugin defines are added. The fingerprint's own table is not changed: both sides of
a server hash by it. `fnvtool masters text --data <Data> [plugins]` counts it.
