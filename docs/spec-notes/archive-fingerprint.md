# An archive's fingerprint: what its files hold, but for a translation's folders

NVForever's own construction (`fnv_bsa::fingerprint`), not a format of the original: a way to
tell whether two copies of one of the game's archives hold the same meshes, textures,
animations and sounds when their language differs. The online server compares the game's
own archives by it (docs/design/online-server.md §26.24); `fnvtool masters archives --data
<Data>` prints it [design].

## What goes in

For each file of the archive whose path is not in one of the left-out folders below, in the
order of its path in lower case with `\` between folders [design]:
- its path, a zero byte,
- the SHA-256 of its bytes as the game reads them: decompressed, an embedded name stripped
  (bsa.md). How a file is stored (compressed or not, the archive's flags, its place in the
  file) is not what it holds, so an archive packed again with the same files has the same
  fingerprint.

A top folder's digest (`meshes`, `textures`, `sound`…) is the SHA-256 of its files' parts
above; the archive's is the SHA-256 of the format name `nvf-archive-fingerprint-1` and, for
each top folder by name, its name, a zero byte, its file count (u64, little-endian) and its
digest [design].

## Left out

`sound\voice\`, `menus\`, `fonts\`, `textures\interface\` (what a translation of the game
changes [hypothesis: not measured against another language's copy; the voices are the
language's, the menus and fonts its letters]), and `music\`, `sound\songs\`, `video\`,
`shaders\` (nothing a cheat comes from) [design]. An archive with no file left in
(`Fallout - Voices1.bsa`) is not compared.

## Measured

The owner's install (the Steam copy, 2026-12-05) [observed: fnvtool on the device's Linux
VM, its Data shared from Windows]: all 25 of the game's archives in 31 s on 4 threads,
`Fallout - Meshes.bsa` (19 587 files counted) 5.4 s, `Fallout - Textures.bsa` 6.2 s;
`Fallout - Voices1.bsa` has no file counted. `Fallout - Invalidation.bsa` (83 bytes, made by
a mod manager) holds one empty picture, `textures\dummy.dds`; it is not one of the game's
files and is not compared.
