# heatel_dota

Dota 2 file parsers built on top of [`heatel`](../../README.md):

- **Install discovery (`locate`):** re-exports Dota 2 install helpers (`DOTA_FOLDER`, `DOTA_GAME`, `find_installs`, `install_in`, `find_game_dir`).
- **NPC, item & ability scripts (`scripts`, `shops`, `portraits`, `items_game`):** `scripts/npc/items.txt`, `npc_abilities.txt`, `npc_units.txt`, `npc_heroes.txt`, `heroes/*.txt`, `scripts/shops.txt`, `neutral_items.txt`, `scripts/npc/portraits.txt`, and `scripts/items/items_game.txt` (including `default_wearables`).
- **Raw tooltip data (`tooltips`):** parses `abilities_english.txt`, `dota_english.txt`, and ability/item/hero KV1 scripts into immutable data (`TooltipData`, `AbilityDefinition`, `RawAbilityValue`, `ValueModifier`, `Hero`, `Facet`, `AbilityTags`, raw unrendered strings) without runtime UI evaluation or HTML rendering.
- **Navigation grid (`gridnav`):** `maps/*.gnv` binary navigation grids (`GridNav`).
- **World & environment (`world`):** Dota entity key hash table (`DOTA_ENTITY_KEYS`, `active_entity_lumps`), regional day/night lighting (`ent_dota_lightinfo`), fog-of-war markers, day/night world particles (`dota_world_particle_system`), multiblend/water surfaces, and `DOTA_LAYERED_SHADERS`.
- **Material, animation & sound helpers (`material`, `anim`, `sound`):** `hero`/`multiblend`/`water_dota` shading parameter extraction (`DotaMaterialExt`, `DotaSource2MaterialExt`, `sample_fresnel_lut`), `AE_DOTA_PLAY_SOUND_ATTACK` (`attack_sound`), and `volume_use_FOW` / `volume_FOW_radius` (`fog_of_war`).

`heatel_dota` ships no Valve content and is not affiliated with or endorsed by Valve Corporation.
