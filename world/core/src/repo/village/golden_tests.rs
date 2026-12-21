use super::{
    history::{Parcel, Parcels},
    layout,
};

// Captured using the unmodified layout from f28ab65ae74eba24153b9a9e6de7af37c1c8fabe.
fn fixture() -> Parcels {
    (0..320)
        .map(|i| {
            let path = match i {
                0..=79 => format!("wide/file{i:03}.rs"),
                80..=179 => format!("packages/p{:02}/src/deep/file{i:03}.rs", i / 5),
                180..=219 => format!("retired/old{i:03}.rs"),
                220 => "single/child/folder/chain/only.rs".into(),
                _ => format!("root{i:03}.md"),
            };
            let mut states = vec![(1000 + i % 7, (i % 7) as i8)];
            if (180..220).contains(&i) || i % 17 == 0 {
                states.push((2000, -1));
            }
            if i % 34 == 0 {
                states.push((3000, 2));
            }
            (
                path,
                Parcel {
                    importers: None,
                    states,
                    loc: i * 3,
                },
            )
        })
        .collect()
}

#[test]
fn folders_match_base_tiles() {
    let atlas = layout::build(super::grouping::Grouping::tree(
        &super::grouping::FOLDERS,
        fixture(),
    ));
    assert_eq!(atlas.root.count, 320);
    let actual = serde_json::json!({
        "root": atlas.root, "tiles": atlas.tiles,
    });
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/village-folders-base.json");
    let expected: serde_json::Value =
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(actual, expected);
}
