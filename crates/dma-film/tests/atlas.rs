//! Implements 13:14:3h, 13:14:10a: `dma_film::atlas` on made-up art: an atlas and a scene pack read the same from
//! their folder and from their `.tar.zst`, every cell has its declared size, and a cell of the wrong size or an atlas
//! of another `ATLAS_VERSION` is refused rather than drawn.

mod common;

use common::{art, pack, tmp};
use dma_film::atlas::{Character, Scene};

#[test]
fn a_packed_atlas_loads_as_its_folder() {
    let (_a, s, l, _) = art();
    let d = tmp("pack");
    pack(&l, &d.join("left.tar.zst"));
    pack(&s, &d.join("scene.tar.zst"));
    let a = Character::load(&l).unwrap();
    let b = Character::load(&d.join("left.tar.zst")).unwrap();
    assert_eq!(a.bytes(), b.bytes());
    assert_eq!(a.head.px, b.head.px);
    assert_eq!(
        a.poses["sip"].over.as_ref().unwrap().px,
        b.poses["sip"].over.as_ref().unwrap().px
    );
    let (sa, sb) = (
        Scene::load(&s).unwrap(),
        Scene::load(&d.join("scene.tar.zst")).unwrap(),
    );
    assert_eq!(sa.bg, sb.bg);
    assert_eq!(sa.under_k, sb.under_k);
}

#[test]
fn an_atlas_holds_what_its_json_says() {
    let (_a, _, l, r) = art();
    for (p, facing) in [(l, "right"), (r, "left")] {
        let c = Character::load(&p).unwrap();
        assert_eq!(c.facing, facing);
        let mut poses: Vec<&String> = c.poses.keys().collect();
        poses.sort();
        assert_eq!(poses, ["hold", "mid", "raise", "rest", "sip"]);
        assert_eq!(c.eyes.len(), 2);
        assert_eq!(c.eyes[0].lids.len(), 3);
        assert_eq!(c.mouths.len(), 5);
        assert!(c.ellipses.contains_key(&(19, 20)));
        assert!(c.poses["rest"].over.is_none() && c.poses["sip"].over.is_some());
    }
}

#[test]
fn a_short_cell_or_another_version_is_refused() {
    let (_a, _, l, _) = art();
    std::fs::write(l.join("cells/face_mouth_O.raw"), [0u8; 10]).unwrap();
    assert!(
        Character::load(&l)
            .unwrap_err()
            .to_string()
            .contains("face_mouth_O")
    );
    let (_b, _, l, _) = art();
    let j = std::fs::read_to_string(l.join("atlas.json")).unwrap();
    std::fs::write(
        l.join("atlas.json"),
        j.replace(dma_film::atlas::ATLAS_VERSION, "atlas-0"),
    )
    .unwrap();
    assert!(Character::load(&l).is_err());
}
