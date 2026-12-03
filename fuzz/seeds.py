#!/usr/bin/env python3
"""Seeds the corpora of the fuzz targets from a local Dota 2 install.

    python3 -I fuzz/seeds.py <.../dota 2 beta/game/dota>

Reads small files out of pak01_dir.vpk and the small map packages, and
bundles the files a model or a world reads into one input each (the layout
`heatel::fuzzing::files` reads). Writes corpus/<target>/seed-* under
$FUZZ_DATA (default ~/.cache/heatel-fuzz), outside the repository: they are
Valve's files. The synthetic snapshots of fuzz/seeds/particle are copied in as well.

Other fuzz suites may import this module for its package reader and
bundling (`Package`, `bundle`, `reachable`, `excerpt`, `spread`, `write`).
"""
import os
import re
import struct
import sys
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
DATA = os.environ.get("FUZZ_DATA") or os.path.join(
    os.environ.get("XDG_CACHE_HOME") or os.path.expanduser("~/.cache"), "heatel-fuzz"
)
# Resource kinds worth a seed each, with how many.
KINDS = {
    "vmat_c": 6, "vmdl_c": 6, "vpcf_c": 6, "vsndevts_c": 3, "vdata_c": 3, "vphys_c": 3,
    "vanim_c": 3, "vagrp_c": 3, "vseq_c": 3, "vmorf_c": 3, "vrman_c": 3, "vents_c": 3,
    "vsnap_c": 3, "vpost_c": 3, "vnmgraph_c": 3, "vnmclip_c": 3, "vnmskel_c": 3, "vnmvar_c": 3,
    "vcdlist_c": 3, "vmix_c": 3, "vjs_c": 3, "vcss_c": 3, "vxml_c": 3,
}
MAX_RESOURCE = 64 << 10
MAX_TEXTURE = 128 << 10
MAX_SOUND = 48 << 10
MAX_KV3 = 64 << 10
# The separator of the files of one input (`heatel::fuzzing::files`).
SEPARATOR = b"\n%%heatel-file%%\n"
MAX_BUNDLE = 1 << 20


def write(target, name, data):
    folder = os.path.join(DATA, "corpus", target)
    os.makedirs(folder, exist_ok=True)
    with open(os.path.join(folder, "seed-" + name), "wb") as out:
        out.write(data)


def bundle(files):
    """One input of (path, bytes) files."""
    return SEPARATOR.join(path.encode() + b"\n" + data for path, data in files)


def cstr(tree, at):
    end = tree.index(b"\0", at)
    return tree[at:end].decode(), end + 1


class Package:
    """A VPK's files by path, read on demand: pak01_dir.vpk with its parts, or one file."""

    def __init__(self, game, dir_path):
        self.game, self.dir_path = game, dir_path
        with open(os.path.join(game, dir_path), "rb") as vpk:
            _, version, tree_len = struct.unpack("<III", vpk.read(12))
            header = 28 if version == 2 else 12
            vpk.seek(header)
            tree = vpk.read(tree_len)
        self.data_start = header + tree_len
        self.files = {}
        at = 0
        while True:
            ext, at = cstr(tree, at)
            if not ext:
                return
            while True:
                folder, at = cstr(tree, at)
                if not folder:
                    break
                while True:
                    name, at = cstr(tree, at)
                    if not name:
                        break
                    record = struct.unpack_from("<IHHII", tree, at)
                    at += 18
                    preload = tree[at : at + record[1]]
                    at += record[1]
                    path = f"{'' if folder == ' ' else folder + '/'}{name}.{ext}"
                    self.files[path] = (ext, record[0], preload, record[2], record[3], record[4])

    def size(self, path):
        entry = self.files[path]
        return len(entry[2]) + entry[5]

    def read(self, path):
        entry = self.files.get(path)
        if entry is None:
            return None
        _, crc, preload, archive, offset, length = entry
        tail = b""
        if length:
            if archive == 0x7FFF:
                part, offset = self.dir_path, offset + self.data_start
            else:
                part = self.dir_path.replace("_dir.vpk", f"_{archive:03}.vpk")
            with open(os.path.join(self.game, part), "rb") as file:
                file.seek(offset)
                tail = file.read(length)
        data = preload + tail
        return data if zlib.crc32(data) == crc else None


def blocks(data):
    """(kind, bytes, offset) of every block of a compiled resource."""
    if len(data) < 16:
        return
    table, count = struct.unpack_from("<II", data, 8)
    at = 8 + table
    for _ in range(min(count, 64)):
        if at + 12 > len(data):
            return
        kind = data[at : at + 4]
        offset, size = struct.unpack_from("<II", data, at + 4)
        start = at + 4 + offset
        yield kind.decode("latin-1"), data[start : start + size], start
        at += 12


def references(data):
    """The paths a resource's RERL block names, compiled (`x.vmat` is `x.vmat_c`)."""
    for kind, block, start in blocks(data):
        if kind != "RERL" or len(block) < 8:
            continue
        list_at = start + struct.unpack_from("<I", data, start)[0]
        count = struct.unpack_from("<I", data, start + 4)[0]
        for i in range(min(count, 256)):
            field = list_at + i * 16 + 8
            if field + 4 > len(data):
                return
            name_at = field + struct.unpack_from("<I", data, field)[0]
            end = data.find(b"\0", name_at)
            if end > 0:
                name = data[name_at:end].decode("utf-8", "replace")
                yield name if name.endswith("_c") else name + "_c"


def reachable(packages, root, data, limit):
    """`root` and the files its references reach in `packages`, within `limit` bytes."""
    files, seen, total = [(root, data)], {root}, len(data)
    at = 0
    while at < len(files):
        for path in references(files[at][1]):
            if path in seen:
                continue
            seen.add(path)
            found = next((p.read(path) for p in packages if path in p.files), None)
            if found is not None and total + len(found) <= limit:
                files.append((path, found))
                total += len(found)
        at += 1
    return files


def is_kv3(block):
    magic = block[:4]
    return magic == b"VKV\x03" or (magic[1:] == b"3VK" and 1 <= magic[0] <= 5)


def kinds(data):
    return {kind for kind, _, _ in blocks(data)}


def spread(paths, want):
    step = max(1, len(paths) // want)
    return paths[::step][:want]


def pick(pak):
    """Small files of every kind, spread over sizes: the smallest are often empty shells."""
    chosen = {}
    for path, entry in pak.files.items():
        ext = entry[0]
        size = pak.size(path)
        limit = {"vtex_c": MAX_TEXTURE, "vsnd_c": MAX_SOUND}.get(ext, MAX_RESOURCE)
        if 256 <= size <= limit and (ext in KINDS or ext in ("vtex_c", "vsnd_c")):
            chosen.setdefault(ext, []).append(path)
    for ext, group in chosen.items():
        group.sort(key=pak.size)
        yield from spread(group, KINDS.get(ext, 40))


def texture_format(data):
    for kind, block, _ in blocks(data):
        if kind == "DATA" and len(block) > 26:
            return block[26]
    return None


def formats(pak):
    """Seeds of the single-format targets: resources, KV3 blocks, textures, sounds."""
    seen_formats = {}
    kv3_seen = set()
    for path in pick(pak):
        data = pak.read(path)
        if data is None:
            continue
        ext, name = pak.files[path][0], path.replace("/", "_")
        if ext == "vtex_c":
            fmt = texture_format(data)
            if seen_formats.get(fmt, 0) >= 3:
                continue
            seen_formats[fmt] = seen_formats.get(fmt, 0) + 1
            write("vtex", name, data)
            write("vtex_native", name, data)
        elif ext == "vsnd_c":
            write("vsnd", name, data)
        else:
            write("resource", name, data)
            if ext in ("vsndevts_c", "vrr_c", "vpcf_c", "vxml_c", "vcss_c", "vjs_c"):
                write("presentation", name, data)
            if ext in ("vnmgraph_c", "vnmclip_c", "vnmskel_c", "vnmvar_c"):
                write("animgraph2", name, data)
            if ext == "vsndevts_c":
                write("sound_graph", name, data)
        for kind, block, _ in blocks(data):
            key = (ext, kind, block[:1])
            if is_kv3(block) and len(block) <= MAX_KV3 and key not in kv3_seen:
                kv3_seen.add(key)
                write("kv3", f"{name}-{kind}", block)
            if is_kv3(block) and len(block) <= MAX_KV3 and kind == "MRPH":
                write("face", f"{name}-{kind}", block)
            if kind == "NTRO":
                write("resource", f"ntro-{name}", data)


def models(pak):
    """Models whole (meshes, materials, textures), their animations, materials and particle
    systems."""
    paths = sorted((p for p in pak.files if p.endswith(".vmdl_c")), key=pak.size)
    small = [p for p in paths if 8 << 10 <= pak.size(p) <= 256 << 10]
    # The map target's older collision layouts: models whose PHYS hulls keep their corners in
    # m_Vertices (blobs, or arrays of three numbers in blocks decoded from older data).
    phys = [p for p in paths if pak.size(p) <= 64 << 10 and p.startswith(("maps/", "models/heroes/"))]
    for path in spread(phys, 600):
        data = pak.read(path)
        if data is not None and "PHYS" in kinds(data):
            write("map", path.replace("/", "_"), data)
    animated = 0
    for path in spread(small, 400):
        data = pak.read(path)
        if data is None:
            continue
        name = path.replace("/", "_")
        has = kinds(data)
        if {"ANIM", "AGRP"} & has and animated < 16:
            animated += 1
            write("anim", name, data)
            write("animation_set", name, data)
            write("sequence", name, data)
        for kind, block, _ in blocks(data):
            if kind in ("VBIB", "MBUF") and len(block) <= 128 << 10:
                write("vbib", f"{name}-{kind}", block + b"\x03")
    for path in spread(small, 12):
        data = pak.read(path)
        if data is not None:
            seed = bundle(reachable([pak], path, data, MAX_BUNDLE))
            write("model", path.replace("/", "_"), seed)
            write("model_rig", path.replace("/", "_"), seed)
    materials = sorted((p for p in pak.files if p.endswith(".vmat_c")), key=pak.size)
    for path in spread([p for p in materials if pak.size(p) <= 128 << 10], 24):
        data = pak.read(path)
        if data is not None:
            write("material", path.replace("/", "_"), data)
            write("source2_material", path.replace("/", "_"), data)
    systems = sorted((p for p in pak.files if p.endswith(".vpcf_c")), key=pak.size)
    for path in spread([p for p in systems if pak.size(p) <= 64 << 10], 24):
        data = pak.read(path)
        if data is not None:
            write("particle", path.replace("/", "_"), data)
    rig_pair(pak)


def rig_pair(pak):
    """A base hero followed by a wearable, for cross-rig bone merging."""
    paths = ["models/heroes/axe/axe.vmdl_c", "models/items/axe/axe_belt001/axe_belt001.vmdl_c"]
    files = [(path, pak.read(path)) for path in paths]
    if all(data is not None for _, data in files):
        seed = bundle(files)
        if len(seed) <= MAX_BUNDLE:
            write("model_rig", "axe-wearable", seed)


def world_files(package, pak, world, max_file=256 << 10):
    """A world, its small nodes and entities, and bounded referenced files."""
    files = [(world, package.read(world))]
    files += [
        (p, package.read(p))
        for p in package.files
        if p.endswith((".vwnod_c", ".vents_c")) and package.size(p) <= max_file
    ]
    files = [(p, d) for p, d in files if d is not None]
    extra = []
    for path, data in files:
        extra += reachable([package, pak], path, data, MAX_BUNDLE // 2)[1:]
    all_files, total = [], 0
    for path, data in files + extra:
        if total + len(data) <= MAX_BUNDLE and path not in dict(all_files):
            all_files.append((path, data))
            total += len(data)
    return all_files


def worlds(game, pak):
    """The small maps' worlds with what they place, and their entity lumps."""
    maps = os.path.join(game, "maps")
    found = []
    for folder, _, names in os.walk(maps):
        for file in names:
            if file.endswith(".vpk"):
                full = os.path.join(folder, file)
                found.append((os.path.getsize(full), os.path.relpath(full, game)))
    found.sort()
    for _, rel in found[:12]:
        write("vpk", os.path.basename(rel), open(os.path.join(game, rel), "rb").read())
    worlds_written = 0
    for _, rel in found[:40]:
        try:
            package = Package(game, rel)
        except (OSError, struct.error, ValueError):
            continue
        for path in package.files:
            if path.endswith(".vents_c") and package.size(path) <= 256 << 10:
                data = package.read(path)
                if data is not None:
                    write("entities", rel.replace("/", "_") + "-" + os.path.basename(path), data)
            # Navigation grids and the small collision models of map triggers.
            small_phys = path.endswith(".vmdl_c") and "/entities/" in path and package.size(path) <= 64 << 10
            if path.endswith(".gnv") or small_phys:
                data = package.read(path)
                if data is not None:
                    write("map", rel.replace("/", "_") + "-" + os.path.basename(path), data)
        world = next((p for p in package.files if p.endswith("world.vwrld_c")), None)
        if world is None or worlds_written >= 8:
            continue
        seed = bundle(world_files(package, pak, world))
        write("world", rel.replace("/", "_"), seed)
        write("world_descriptors", rel.replace("/", "_"), seed)
        worlds_written += 1

    # The smallest scenes use unsupported binary entities; seed a typed main-map world too.
    if os.path.isfile(os.path.join(game, "maps/dota.vpk")):
        package = Package(game, "maps/dota.vpk")
        world = "maps/dota/world.vwrld_c"
        if world in package.files:
            write("world_descriptors", "dota", bundle(world_files(package, pak, world, 512 << 10)))


def excerpt(text, keys, limit):
    """The lines of a KeyValues text from each line naming one of `keys` to the end of its
    block, within `limit` bytes."""
    lines = text.splitlines(keepends=True)
    out, total, i = [], 0, 0
    while i < len(lines) and total < limit:
        if any(f'"{k}"' in lines[i] for k in keys):
            depth, j = 0, i
            while j < len(lines):
                depth += lines[j].count("{") - lines[j].count("}")
                j += 1
                if depth <= 0 and j > i + 1:
                    break
            chunk = "".join(lines[i:j])
            size = len(chunk.encode())
            if total + size <= limit:
                out.append(chunk)
                total += size
            i = j
        else:
            i += 1
    return "".join(out)


def block_names(text):
    return set(re.findall(r'"([^"\n]+)"\s*\{', text))


def shop_definitions(shops, items):
    """Shop results and their existing recipes, without localization suffixes."""
    names = set(re.findall(r'"item"\s+"(item_[^"]+)"', shops))
    names.update("item_recipe_" + name[5:] for name in tuple(names))
    return excerpt(items, names & block_names(items), 96 << 10)


def hero_scripts(read):
    """Axe's authored abilities and facet metadata, with shared ability defaults."""
    hero = excerpt(read("scripts/npc/heroes/npc_dota_hero_axe.txt"), ["npc_dota_hero_axe"], 24 << 10)
    definitions = excerpt(hero, ["AbilityDefinitions"], 16 << 10)
    abilities = excerpt(read("scripts/npc/npc_abilities.txt"), ["ability_base", "generic_hidden"], 8 << 10)
    abilities += definitions.partition("{")[2].rpartition("}")[0]
    return abilities, '"DOTAHeroes"\n{\n' + hero + '\n}\n'


def localization_excerpt(text, needles, limit):
    """Matching localization lines, kept whole within a UTF-8 byte budget."""
    needles = [needle.lower() for needle in needles]
    lines, total = [], 0
    for line in text.splitlines(keepends=True):
        size = len(line.encode())
        if total + size <= limit and any(needle in line.lower() for needle in needles):
            lines.append(line)
            total += size
    return "".join(lines)


def texts(pak):
    """Shop definitions and authored hero tooltips with matching localization."""
    read = lambda p: (pak.read(p) or b"").decode("utf-8", "replace")
    shops = read("scripts/shops.txt")
    items = shop_definitions(shops, read("scripts/npc/items.txt"))
    abilities, hero = hero_scripts(read)
    item_names = [name for name in block_names(items) if name.startswith("item_")]
    hero_names = [name for name in block_names(hero) if name.startswith("axe_")]
    localization = read("resource/localization/abilities_english.txt")
    loc = localization_excerpt(localization, ["_" + n for n in hero_names], 16 << 10)
    loc += localization_excerpt(localization, ["_" + n for n in item_names], 48 << 10)
    scripts = [items, abilities]
    files = [("", loc.encode())] + [("", s.encode()) for s in scripts]
    write("tooltips", "abilities", bundle(files))
    definitions = [("", ('"DOTAAbilities"\n{\n' + s + '\n}\n').encode()) for s in scripts]
    labels = localization_excerpt(read("resource/localization/dota_english.txt"), ['"DOTA_Tooltip_'], 16 << 10)
    write("tooltip_catalog", "abilities", bundle([files[0], ("", labels.encode())] + definitions + [("", hero.encode())]))
    neutral = read("scripts/npc/neutral_items.txt").encode()
    write("shops_catalog", "shops", bundle([("", shops.encode()), definitions[0], ("", neutral)]))
    write("scripts", "localization", loc.encode())
    for name, script in zip(["items", "abilities"], scripts):
        write("scripts", name, script.encode())
    write("portraits", "excerpt", read("scripts/npc/portraits.txt")[: 200 << 10].encode())
    write("shop", "shops", shops.encode())
    write("soundmixer", "soundmixers", read("scripts/soundmixers.txt").encode())
    soundscape_files = sorted(
        p for p in getattr(pak, "files", ()) if p.startswith("scripts/soundscapes") and p.endswith(".txt")
    )
    if soundscape_files:
        sc_parts = []
        for path in soundscape_files[:8]:
            body = pak.read(path)
            if body:
                sc_parts.append((path, body[: 64 << 10]))
        if sc_parts:
            write("soundscapes", "dota", bundle(sc_parts))
    items = read("scripts/items/items_game.txt")
    start = items.find('\t"items"')
    write("items_game", "items", ("\"items_game\"\n{\n" + items[start : start + (200 << 10)]).encode())


def synthetic():
    """The small synthetic snapshots checked in under seeds/particle (tests/particle_snapshot.rs)."""
    folder = os.path.join(HERE, "seeds", "particle")
    for name in sorted(os.listdir(folder)):
        with open(os.path.join(folder, name), "rb") as seed:
            write("particle", "synthetic-" + name, seed.read())


def main(game):
    synthetic()
    pak = Package(game, "pak01_dir.vpk")
    formats(pak)
    models(pak)
    worlds(game, pak)
    texts(pak)


if __name__ == "__main__":
    main(sys.argv[1])
