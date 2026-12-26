"""Implements 5:4:23, 5:4:23a, 14:2:1x: the built-in date scenes the renderer can draw.

A scene is what the café has for the flat 2D date (5:4:20d): a plate staged like the café's, the colour of the
drawn table (sampled from the plate where its table stands unless given), the candle, the rim light, the place as
the agents are told it, and the songs that suit it. The characters, the drawn table's shape, timeline and captions are
shared. Slugs are the server's (`BUILTIN_SCENES`, 13:7:3c); a test keeps the two lists identical.
"""

from __future__ import annotations

import sys
from dataclasses import dataclass
from pathlib import Path

CAFE = "castle-library-cafe"
WARM = (255, 176, 104)


@dataclass(frozen=True)
class Scene:
    slug: str
    name: str
    setting: str  # what the agents are told (5:4:21b)
    plate: str  # relative to WORK
    candle: str = "drawn"  # plate | drawn | none
    table_rgb: tuple | None = None  # None: sampled from the plate where the table stands
    table_material: str = "wood"  # wood | chrome | stone: the drawn table's grain (5:4:23a)
    rim_rgb: tuple = WARM
    rim_from: tuple = (640, 470)  # screen px the rim light comes from (the candle)
    music: tuple = ()  # preferred song styles from the library (5:4:21h), by index into music.STYLES

    def plate_path(self, work: Path) -> Path:
        return Path(work) / self.plate


SEATED = "You are both seated at a small table, each with a mug of something warm. It is a first date."


def _s(slug: str, name: str, place: str, **kw) -> Scene:
    plate = "bg_flat.png" if slug == CAFE else f"scenes/{slug}/bg_flat.png"
    return Scene(slug, name, f"{name}: {place}. {SEATED}", plate, **kw)


SCENES: dict[str, Scene] = {s.slug: s for s in [
    Scene(CAFE, "Castle Library Café",
          "The Castle Library Café: a coffee shop inside an old castle library, snow falling past tall windows, "
          "book-lined walls, a candle on your small round table. You are both seated, each with a mug of something "
          "warm. It is a first date.", "bg_flat.png", candle="plate", music=tuple(range(10))),
    _s("moon-diner", "Moon Diner", "a chrome 1950s-style diner built on the Moon, the blue Earth rising over grey "
       "craters outside a huge curved window, a jukebox, a pie case and a neon MOON DINER sign", candle="none",
       table_material="chrome", music=(2, 9)),
    _s("seabed-dome", "Seabed Dome Café", "a café inside a glass dome on the ocean floor, a gentle whale drifting "
       "past the curved glass, kelp and glowing lantern fish outside, brass portholes and a pastry counter inside",
       music=(5, 6)),
    _s("tiny-tea", "Tiny Tea Party", "a whimsical giant's tea party in a garden, where you are both thumb-sized, "
       "sitting on twig chairs at an upturned saucer among towering teapots, jam tarts, playing cards and giant "
       "roses", candle="none", table_rgb=(240, 232, 214), table_material="stone", music=(3, 4)),  # a white china saucer
    _s("adventurers-tavern", "Adventurers' Tavern", "a cozy fantasy inn with timber beams, a roaring hearth with a "
       "small green dragon asleep on the rug, a QUESTS notice board and shelves of glowing potion bottles",
       music=(8, 7)),
    _s("sky-island", "Sky Island Picnic", "a picnic on a small floating grassy island high in a bright sky, other "
       "islands drifting by, waterfalls pouring off their edges into the clouds, mushrooms and flowers all around",
       candle="none", rim_rgb=(255, 236, 190), rim_from=(640, -200), music=(1, 7),
       table_rgb=(209, 146, 103)),  # wood: sampled, the plate's checked picnic cloth would draw the table pink (5:4:23f)
    _s("western-saloon", "Western Saloon", "an Old West saloon with swinging doors, an upright piano, a long bar of "
       "bottles under a WHISKEY 10 CENTS sign, oil lamps and a red desert sunset through the window", music=(7, 9)),
    _s("talk-show", "Late-Night Talk Show", "the set of a late-night television talk show, a painted night-time city "
       "skyline behind you, studio lights, a potted plant and an ON AIR sign glowing above", candle="none",
       rim_rgb=(255, 226, 180), rim_from=(640, -200), music=(9, 0)),
    _s("venice-gondola", "Venice Gondola at Dusk", "a gondola gliding down a Venice canal at dusk, lanterns, a stone "
       "bridge, pastel palazzos with flower boxes and warm windows reflected in the water", music=(4, 3)),
    _s("tokyo-izakaya", "Tokyo Alley Izakaya", "a tiny izakaya in a narrow Tokyo back alley at night, red paper "
       "lanterns, steam from the grill, noren curtains and menu boards for ramen, yakitori and sake",
       candle="none", rim_rgb=(255, 150, 110), music=(2, 6)),
    _s("coral-reef", "Coral Reef", "a bright, joyful coral reef, rainbow corals and anemones, schools of cheerful "
       "little fish, sun rays slanting through the water and a giant clam-shell table with a pearl lamp",
       candle="none", rim_rgb=(190, 240, 255), rim_from=(640, -200), table_material="stone", music=(1, 5)),
    _s("bayou", "Bayou Night", "a magical bayou at night, cypress trees hung with Spanish moss, hundreds of "
       "fireflies, a full moon, a lit paddle-wheel riverboat in the distance and friendly critters by a little dock",
       music=(7, 6)),
    _s("spooky-farm", "Spooky Farmhouse", "a spooky-funny farmhouse kitchen alone on an empty prairie at night, a "
       "wood stove, an old TV of static, a cuckoo clock and, through the window, a huge full moon over a bent "
       "windmill", music=(4, 8), table_rgb=(172, 118, 80)),  # dark wood: sampled, the checked cloth reads pink (5:4:23f)
]}

# 14:2:1x: each scene's confessional sets (`locations.confessional`), one a seat, drawn and baked like a scene but
# never a date location, so neither here in SCENES nor in the server's BUILTIN_SCENES.
CONFESSIONAL_SCENES = ("moon-diner",)
CONFESSIONALS: dict[str, Scene] = {
    f"confessional-{b}-{seat}": Scene(
        f"confessional-{b}-{seat}", f"{SCENES[b].name} confessional", "", f"scenes/confessional-{b}-{seat}/bg_flat.png",
        candle="none", table_rgb=SCENES[b].table_rgb, table_material=SCENES[b].table_material,
        rim_rgb=SCENES[b].rim_rgb, rim_from=SCENES[b].rim_from)
    for b in CONFESSIONAL_SCENES for seat in (0, 1)
}


def resolve(slug: str | None, work: Path | None = None, log=None) -> Scene:
    """The scene a transcript's `setting` names (underscores read as hyphens); the café when the slug is unknown or
    its plate is not in WORK."""
    log = log or (lambda m: print(m, file=sys.stderr, flush=True))
    key = (slug or CAFE).replace("_", "-")
    sc = SCENES.get(key) or CONFESSIONALS.get(key)
    if sc is None:
        log(f"scene {slug!r} is not in the catalog; drawing the café")
        return SCENES[CAFE]
    if work is not None and not sc.plate_path(work).exists():
        log(f"scene {key}: no plate at {sc.plate_path(work)}; drawing the café")
        return SCENES[CAFE]
    return sc
