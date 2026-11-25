# Online server: which of the masters' quests run (decision D2)

**Ruled by the owner, 2026-11-25:** "we only need the vendors and the doctors" (of the
groups below that were for the owner to decide). Companions and `VStoryStateQuest` are
barred. The towns' freeform quests stay barred, but their service lines are offered to
the server's players all the same: trade, repair, crafting, a doctor's services, a
casino's chips, Caravan, and the lines leading to them (`Game::online_services`,
`crate::dialogue`, the co-op guests' `Game::guest_lines`). The 120 system quests of the
keep list stay as proposed.

For the owner (docs/design/online-server.md §4, §13 D2). An online server with
`--server-quests own` (the default) runs no quest of the official masters but those its
keep list names. This note proposes that list. [observed 2026-11-25: `fnvtool coop
online-quests` on the ten masters: 361 start-game-enabled quests; 67 with objectives
(the Pip-Boy's quest list), 220 with dialogue lines but no objectives, 74 with neither.]

What a barred quest takes away: its scripts do not run, no stage of it is set, and its
dialogue lines are never offered (a line is offered only while its quest runs). So an
NPC whose lines all belong to barred quests says nothing but what kept quests give it.

The proposed list is `tools/online/keep-quests.txt`; pass it with `--keep-quests`.

## Keep (120): systems, not story

- **Generic behaviour, combat and hit barks** (19):
  Generic, GenericAdult, GenericAdultCombat, GenericFeralGhoul, GenericFiend,
  GenericIdleChatter, GenericKids, GenericRobot, GenericPlayer, GenericSupermutant,
  GenericSupMutBehemoth, DLC01GenericTrog, CreatureHits, UniqueFriendlyFire,
  GenericFriendlyFire, GenericFriendlyFireCustomVoice, NVDLC02GenericAdultCombat,
  vDialogueCaesarsLegionMilitaryCombat, vDialogueNCRMilitaryCombat

- **Generic faction and civilian talk** (37):
  vDialogueMojaveCivilian, vDialogueNCRCivilian, vDialogueNCRMilitary,
  vDialogueCaesarsLegionMilitary, vDialogueCaesarsLegionSlave, vDialogueSuperMutant,
  vDialogueSuperMutantFirstGen, vDialogueNightkin, vDialogueSecuritron,
  vDialoguePowderGangerGeneric, vDialogueGreatKhansGeneric, vDialogueBoulderCityGeneric,
  vDialogueCrimsonCaravanGeneric, vDialogueGomorrahGeneric, vDialogueGunRunnerGeneric,
  vDialogueJacobstownGeneric, vDialogueJacobstownMercenaryGeneric,
  vDialogueJacobstownNightkinGeneric, vDialogueNCRCFGeneric, vDialogueNovacGeneric,
  vDialogueSharecropperGeneric, vDialogueSloanGeneric, vDialogueTheFortGeneric,
  vDialogueVault19Generic, vDialogueVault21Guests, vDialogueFreesideDrunk,
  VDialogueGenericNCRTrooper, VDialogueGoodspringsGeneric, VDialogueWestsideGeneric,
  VNellisGenericBoomerBanter, NVDLC02DeadHorseGenericDialogue,
  NVDLC02SorrowsGenericDialogue, NVDLC02WhiteLegsGenericDialogue,
  NVDLC03GenericDialogueCorpseSuit, NVDLC03GenericDialogueRoboScorpion,
  NVDLC03GenericDialogueRoboScorpionGiant, NVDLC03GenericDialogueSecuritronDamaged

- **Services: doctors, casinos, caravan, vendors** (9):
  Doctors, VDoctors, vDialogueCasinoCashier, vCasinoCompsGomorrah, VCasinoCompsUltraLuxe,
  NVDLC01CasinoComps, vCaravanQuest, NVDLC01HoloVendor, vDialogueGunRunner

- **Radio and music** (17):
  RadioNewVegas, RadioBlackMountain, RadioRepconQuest, StripRadioQuest, TopsRadioQuest,
  vCountryRadioQuest, vGomorrahRadioQuest, vUltraLuxeRadioQuest, vCampGuardianRadio,
  vGSRadioQuest, RadioTenpenny, RadioVault101PA, HD00JukeboxMusic, NVDLC01RadioAMBMusic,
  NVDLC01RadioCasino, NVDLC01RadioDeanMusic, NVDLC01RadioSpeakers

- **Reputation, karma, crime, hit squads** (7):
  vGenericReputationQuest, DialogueCrimeKarma, VFactionSquad, VStreetReputation,
  DialogueBoSSniffer, DialogueLegionSniffer, DialogueNCRSniffer

- **Perks, challenges, achievements, controller** (10):
  PerkWildWasteland, NVDLC02GenericPerkQUEST, NVDLC03GenericPerkQUEST,
  NVDLC04GenericPerkQUEST, NVDLC01Challenges, AchievementQuest, NVDLC04Achievements,
  NQlvl, ControlRumble, NVDLC04AutoInjectQuest

- **World: lighting, weather, fluff NPCs, random encounters** (21):
  VNightTimeQuest, VOuterVegasLighting, VStreetLighting, VHiddenValleyDustStorm,
  NVDLC02RainQuest, VStreetFluffNPC, VVault21FluffNPC, VOuterVegasFiends, VStreetCombat,
  vMojaveExpressControl, VERElDorado01, VERGoodsprings01, VERIvanpah01, VERLegionVets,
  VERNovac01, VERShadows01, VERStalkersSouth01, VERSewers01, vElDoradoSubstationNCRBark,
  nvNelsonExplorerBark, VCampGolfBarkstrings

## Were for you to decide (45)

- **Companions (hiring, their talk and perks); how companions work with many players is not designed** (16):
  VNPCFollowers, NVDLC01Followers, NVDLC02FollowersQuest, FollowersHireRL3,
  VFollowerDialogueRose, VDialogueArcadeGannon, VDialogueCass, VDialogueCraigBoone,
  VDialogueVeronica, VDialogueRaul, vDialogueLily, vDialogueEDE, NVDLC04DialogueEDE,
  VDialogueRex, NVDLC03X8DogFollowerDialogue, NVDLC03X8RobobrainDialogue
  *Question:* Keep them (any player can hire one; how a companion follows one of 150 players and what its perks do is still to design), or bar them (no companions on the server; your own plugin may add some)?

- **Town and place talk (freeform): the vendors' trade lines (Chet, Mick and Ralph, the Gun Runners...) are here, mixed with that place's quests** (28):
  VFreeform188, VFreeformBlackMountain, VFreeformBoulderCity, VFreeformCampGolf,
  VFreeformCasaMadrid, VFreeformCottonwoodCove, VFreeformFreeside, VFreeformFreeside2,
  VFreeformGoodsprings, VFreeformHooverDam, VFreeformMcCarran, VFreeformMcCarran2,
  VFreeformMcCarran3, VFreeformNCRCF, VFreeformNellis, VFreeformNovac, VFreeformSSHQ,
  VFreeformTheFort, VFreeformTheStreet01, VFreeformUnderpass, VFreeformVault11,
  VFreeformVault22, vFreeformCampGuardian, vFreeformForlornHope02, vFreeformForlornHope03,
  vFreeformSloan, vFreeformTheStreet02, vfreeformlucky38
  *Question:* Keep them (the vendors trade, and every town quest in them can be started and given stages by any player, for the whole server), or bar them (no masters' vendors or town talk; your own plugin adds vendors)? There is no keeping the trade without the quests: they are the same records.

- **Story state the masters' conditions read** (1):
  VStoryStateQuest
  *Question:* Keep it (the masters' conditions that read its variables work as in a new game), or bar it (they read 0)?

## Barred, proposed (13)

- **Pre-order and DLC item packs (the server gives its own starting kit)** (6):
  VPreorderCaravan, VPreorderClassic, VPreorderMercenary, VPreorderTribal, VDLCPackQuest,
  PreordVault13CanteenQuest

- **Tests, debug, the opening's tutorial** (7):
  CGTutorial, VCG01Test, NVDLC01EnemyTest, NVDLC03DebugTopics, vDialogueTestaclesDebug,
  VDialogueTEST, TempMan

## Barred: story, single NPCs, DLC story (183)

The main quest, side quests, single characters' dialogue and the DLCs' story. Barred by default; any of them can still be named in the keep list.

AudioHolotapes, DialogueJeannieMayCrawford, DialogueMSMini, DialogueNobark,
DialogueOldLadyGibson, L38TimerQuest, MeatOfChampions, PrimmNashDialogue,
REPCONHQFreeform, VCG01, VCampGolfHanlon, VDeadSea, VDialogueBenny, VDialogueBetsy,
VDialogueBitterSprings, VDialogueBlackMountain, VDialogueBrotherhoodOfSteelFaction,
VDialogueCaesar, VDialogueChrisHaversam, VDialogueCliffBriscoe, VDialogueCrimsonCaravan,
VDialogueHiddenValley, VDialogueJasonBright, VDialogueLucky38Entrance,
VDialogueLucky38Penthouse, VDialogueMrHouse, VDialogueNovac, VDialogueRemnants,
VDialogueTops, VDialogueVault21, VDialogueVegasNorth, VDialogueVickyVance,
VDialogueWhiteGloveSociety, VEFR00LegionMix2CaesarsHire, VEFR00NCRMixed2LimitedAccess,
VEFR01LegionGood2CaesarsFavor, VEFR01NCRGood2EmergencyRadio, VEFR02LegionBad2CaesarsFoe,
VEFR02NCRBad2MostWanted, VES01VictorGSMyBodyguard, VES01aVictorInNovac,
VES01bVictorInBoulder, VES02DialogueGeckoman, VES03DialogueWastelandHunterGS,
VES04FactReactPrimmArea01PowderGangers, VES05NightkinTumbleweedRancher, VES08CampGolf,
VES09BoulderCity, VES34Vault, VHDAssassinationDialog, VHDLegionBattle, VMQ05, VMQ06,
VMQCaesarFail, VMQHouse, VMQHouse1, VMQNCRFail, VMQTops, VMQYesManFailsafe,
VMQYesManSupport, VMS01Nightkin, VMS01REPCONGhouls, VMS03, VMS07, VMS08, VMS10, VMS11,
VMS18, VMS21a, VMS22, VMS25, VMS26, VMS29, VMS29a, VMS30, VMS31, VMS34, VMS36, VMS37,
VMS38, VMS40, VMS42, VMS43, VMS44, VMS45, VMS46, VMS47, VMS55, VMS57,
VMSRSGlobalCommBreakdown, VMSTopsPerformances, VMSTopsTalentPool, VNelson, VNipton, VT74,
VTechatticup, VVault21Tour, Vault106DialogueShell, Vault108DialogueShell, WaterBeggars,
nVPrimmDeputyConv, nVPrimmVanceGun, vCrucifiedFaction, vDialogueCC,
vDialogueCaesarsLegionCrucified, vDialogueCampForlornHope, vDialogueCampGolf,
vDialogueFollowersApocalypse, vDialogueFreeside, vDialogueGomorrah,
vDialogueGoodspringsPowderGanger, vDialogueGrubnGulp, vDialogueHooverDam,
vDialogueJacobstown, vDialogueKings, vDialogueMedicalClinic,
vDialogueNCREldoradoSubstation, vDialogueOuterVegas, vDialoguePrimm,
vDialogueRangerStationAlpha, vDialogueRangerStationBravo, vDialogueRangerStationCharlie,
vDialogueRangerStationDelta, vDialogueRangerStationEcho, vDialogueRangerStationFoxtrot,
vDialogueRedRockCanyon, vDialogueSL, vDialogueSharecropper, vDialogueTheStrip,
vDialogueTheTops, vDialogueVegasEast2, vDialogueWestside, vMojave, vMojaveGhost,
vNiptonVulpes, vSafehouse, NVDLC01ArcadeGoodbye, NVDLC01BombCollarQuest,
NVDLC01ChristineDialogue, NVDLC01DeanDialogue, NVDLC01DogDialogue, NVDLC01ElijahDialogue,
NVDLC01HoloSupport, NVDLC01MQ00, NVDLC01RadioElijah, NVDLC01StarletDialogue,
NVDLC01WTSupport, NVDLC02DeathTracker, NVDLC02DialogueCaravanMaster,
NVDLC02DialogueDaniel, NVDLC02DialogueFollowsChalk, NVDLC02DialogueJoshua,
NVDLC02DialogueRicky, NVDLC02DialogueSaltUponWounds, NVDLC02DialogueShaman,
NVDLC02DialogueStella, NVDLC02DialogueWakingCloud, NVDLC02MQ00, NVDLC02MS01, NVDLC02MS02,
NVDLC03AuralStealthSuitQUEST, NVDLC03Dialogue0, NVDLC03Dialogue8, NVDLC03DialogueArcade,
NVDLC03DialogueBorous, NVDLC03DialogueDala, NVDLC03DialogueHQBuddies,
NVDLC03DialogueKlein, NVDLC03DialogueMobius, NVDLC03DialoguePlayerBrain,
NVDLC03HQBuddyBarkTimer, NVDLC03HoloSupport, NVDLC03Holotapes, NVDLC03MQ00,
NVDLC03MobiusForbiddenBarkTimer, NVDLC03RadarFence, NVDLC03ThinkTankDoctorBorous,
NVDLC03X8NightstalkerQuest, NVDLC04AudioHolotapes, NVDLC04DialogueUlysses,
NVDLC04DivideSupport, NVDLC04MQ00, NVDLC05MQ00
