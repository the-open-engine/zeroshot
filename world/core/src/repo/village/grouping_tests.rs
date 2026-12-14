use super::{
    TileQuery,
    grouping::{FOLDERS, Group, Grouping},
    history::{Parcel, Parcels},
    layout,
};
use std::{collections::BTreeMap, sync::Arc};

struct Named;
static NAMED: Named = Named;
impl Grouping for Named {
    fn name(&self) -> &'static str {
        "test-named"
    }
    fn tree(&self, mut parcels: Parcels) -> Group {
        let own = parcels
            .remove("source/owner.rs")
            .map(|p| ("source/owner.rs".into(), p));
        Group {
            name: "village".into(),
            groups: vec![Group {
                name: "unrelated-group".into(),
                file: own,
                files: parcels.into_iter().collect(),
                ..Group::default()
            }],
            ..Group::default()
        }
    }
}

#[test]
fn named_groups_locate_unrelated_files_and_preserve_their_own_building() {
    let parcel = Parcel {
        importers: None,
        states: vec![(1, 0)],
        loc: 7,
    };
    let tree = NAMED.tree(BTreeMap::from([
        ("source/owner.rs".into(), parcel.clone()),
        ("elsewhere/leaf.rs".into(), parcel),
    ]));
    let atlas = layout::build(tree);
    assert_eq!(atlas.root.path, "unrelated-group");
    assert_eq!(atlas.root.file.as_deref(), Some("source/owner.rs"));
    assert_eq!(atlas.root.count, 2);
    assert_eq!(atlas.root.loc, 14);
    for path in ["source/owner.rs", "elsewhere/leaf.rs"] {
        let route = atlas.locate(path, &NAMED);
        assert!(atlas.tiles[route[0]].lots.iter().any(|l| l.path == path));
    }
    let serialized = serde_json::to_value(&atlas.root).unwrap();
    assert_eq!(serialized["file"], "source/owner.rs");
}

#[test]
fn lookup_fallback_belongs_to_the_grouping_and_an_own_file_prevents_collapse() {
    let parcel = || Parcel {
        importers: None,
        states: vec![(1, 0)],
        loc: 7,
    };
    let atlas = layout::build(Group {
        name: "root".into(),
        files: vec![("top.rs".into(), parcel())],
        groups: vec![Group {
            name: "source".into(),
            file: Some(("owner.rs".into(), parcel())),
            groups: vec![Group {
                name: "child".into(),
                files: vec![("elsewhere/leaf.rs".into(), parcel())],
                ..Group::default()
            }],
            ..Group::default()
        }],
        ..Group::default()
    });
    let group = atlas.tiles[atlas.root.id]
        .wards
        .iter()
        .find(|w| w.path == "source")
        .unwrap();
    assert_eq!(group.file.as_deref(), Some("owner.rs"));
    assert_eq!((group.count, group.loc), (2, 14));
    assert_eq!(
        atlas.locate("source/missing.rs", &FOLDERS),
        vec![group.id, atlas.root.id]
    );
    assert_eq!(
        atlas.locate("source/missing.rs", &NAMED),
        vec![atlas.root.id]
    );
    let route = atlas.locate("elsewhere/leaf.rs", &NAMED);
    assert_eq!(route[1..], [group.id, atlas.root.id]);
    assert!(
        atlas.tiles[route[0]]
            .lots
            .iter()
            .any(|lot| lot.path == "elsewhere/leaf.rs")
    );
    assert_eq!(atlas.root.count, 3);
}

struct SameNamed {
    nested: bool,
}
impl Grouping for SameNamed {
    fn name(&self) -> &'static str {
        "test-same-named"
    }
    fn tree(&self, mut parcels: Parcels) -> Group {
        let own = parcels.remove("module.rs").unwrap();
        let group = Group {
            name: "module.rs".into(),
            file: Some(("module.rs".into(), own)),
            files: parcels.into_iter().collect(),
            ..Group::default()
        };
        if self.nested {
            Group {
                name: "root".into(),
                groups: vec![
                    group,
                    Group {
                        name: "sibling".into(),
                        files: vec![(
                            "anchor.rs".into(),
                            Parcel {
                                importers: None,
                                states: vec![(1, 0)],
                                loc: 1,
                            },
                        )],
                        ..Group::default()
                    },
                ],
                ..Group::default()
            }
        } else {
            group
        }
    }
}

#[test]
fn same_named_own_files_resolve_to_lots_in_root_and_nested_wide_groups() {
    static ROOT: SameNamed = SameNamed { nested: false };
    static NESTED: SameNamed = SameNamed { nested: true };
    for grouping in [&ROOT, &NESTED] {
        let parcels = std::iter::once("module.rs".into())
            .chain((0..30).map(|i| format!("leaf{i}.rs")))
            .map(|path| {
                (
                    path,
                    Parcel {
                        importers: None,
                        states: vec![(1, 0)],
                        loc: 1,
                    },
                )
            })
            .collect();
        let atlas = layout::build(grouping.tree(parcels));
        let route = atlas.locate("module.rs", grouping);
        assert!(
            atlas.tiles[route[0]]
                .lots
                .iter()
                .any(|lot| lot.path == "module.rs"),
            "nested={}: route {route:?} must start at the exact file's lot",
            grouping.nested
        );
        assert_eq!(route.last(), Some(&atlas.root.id));
        assert!(route.len() >= if grouping.nested { 3 } else { 2 });
        // Exercise the tile-page path used by HTTP, not just the address index.
        let mut repository = super::Repository {
            grouping: Arc::new(SameNamed {
                nested: grouping.nested,
            }),
            ..super::Repository::default()
        };
        repository.install_atlas("test-version".into(), atlas);
        let paths = ["module.rs".into()];
        let (status, page) = repository.page(TileQuery {
            grouping: Some(grouping.name()),
            version: Some("test-version"),
            active_files: &[],
            ids: &[route[0]],
            paths: &paths,
        });
        assert_eq!(status, 200);
        assert_eq!(page["locations"]["module.rs"], serde_json::json!(route));
        assert!(
            page["tiles"][route[0].to_string()]["lots"]
                .as_array()
                .unwrap()
                .iter()
                .any(|lot| lot["path"] == "module.rs")
        );
    }
}
