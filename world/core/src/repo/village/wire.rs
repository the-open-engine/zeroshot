//! Village HTTP records. The generated web contract comes from these types.
use super::history::States;
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub type Point = [i32; 2];
#[derive(Clone, Serialize, schemars::JsonSchema)]
pub struct Lot {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub importers: Option<usize>,
    pub path: String,
    pub at: Point,
    pub door: Point,
    pub loc: i64,
    pub states: States,
}
#[derive(Clone, Serialize, schemars::JsonSchema)]
pub struct Ward {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// The path is a community label, not a folder in the checkout.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub cluster: bool,
    pub id: usize,
    pub path: String,
    pub at: Point,
    pub r: i32,
    pub hull: Vec<Point>,
    pub count: usize,
    pub alive: usize,
    pub loc: i64,
    pub spans: Vec<[i64; 2]>,
    pub landmarks: Vec<Lot>,
}
#[derive(Default, Serialize, schemars::JsonSchema)]
#[schemars(rename = "VillageTile")]
pub struct Tile {
    pub wards: Vec<Ward>,
    pub lots: Vec<Lot>,
    pub streets: Vec<[Point; 2]>,
}

#[derive(Default, Serialize, schemars::JsonSchema)]
pub struct VillagePage<'a> {
    pub grouping: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub loading: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub root: Option<&'a Ward>,
    pub tiles: BTreeMap<String, &'a Tile>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locations: Option<BTreeMap<&'a str, Vec<usize>>>,
}

/// Compact, SHA-free static folder atlas for hosted interactive embeds.
pub(super) fn public_folder_page(atlas: &super::layout::Atlas) -> Value {
    let compact: Vec<_> = atlas
        .tiles
        .iter()
        .map(|tile| Tile {
            wards: tile
                .wards
                .iter()
                .map(|w| Ward {
                    hull: vec![],
                    landmarks: vec![],
                    ..w.clone()
                })
                .collect(),
            lots: tile.lots.clone(),
            streets: vec![],
        })
        .collect();
    let root = Ward {
        hull: vec![],
        landmarks: vec![],
        ..atlas.root.clone()
    };
    let page = VillagePage {
        grouping: "folders",
        version: Some("public"),
        root: Some(&root),
        tiles: compact
            .iter()
            .enumerate()
            .map(|(id, tile)| (id.to_string(), tile))
            .collect(),
        ..Default::default()
    };
    json!(page)
}

/// Prepared on the village worker. The web layout needs containment and history
/// but draws its own streets, so don't transmit duplicate landmark files or hulls.
pub(super) fn dependency_page(tiles: &[Tile]) -> axum::body::Bytes {
    let compact: Vec<_> = tiles
        .iter()
        .map(|tile| Tile {
            wards: tile
                .wards
                .iter()
                .map(|w| Ward {
                    hull: vec![],
                    landmarks: vec![],
                    ..w.clone()
                })
                .collect(),
            lots: tile.lots.clone(),
            streets: vec![],
        })
        .collect();
    let page = VillagePage {
        grouping: "dependencies",
        tiles: compact
            .iter()
            .enumerate()
            .map(|(id, tile)| (id.to_string(), tile))
            .collect(),
        ..Default::default()
    };
    serde_json::to_vec(&page).unwrap_or_default().into()
}

impl super::Repository {
    pub(super) fn revision(&self, id: &str) -> Option<&super::layout::Atlas> {
        if id == self.version {
            return self.atlas.as_ref();
        }
        self.recent_atlases
            .iter()
            .find(|(v, _)| v == id)
            .map(|(_, atlas)| atlas)
    }

    pub(super) fn page(&self, query: super::TileQuery<'_>) -> (u16, Value) {
        let super::TileQuery {
            version,
            ids,
            paths,
            ..
        } = query;
        let atlas = match version {
            None => match self.atlas.as_ref() {
                Some(atlas) => atlas,
                None => return (503, json!({"error":"Could not read village history"})),
            },
            Some(id) => match self.revision(id) {
                Some(prev) => prev,
                None => return (409, json!({"error":"Village revision changed"})),
            },
        };
        let tiles: BTreeMap<_, _> = ids
            .iter()
            .filter_map(|id| atlas.tiles.get(*id).map(|tile| (id.to_string(), tile)))
            .collect();
        if version.is_some() {
            let locations: BTreeMap<_, _> = paths
                .iter()
                .map(|p| (p.as_str(), atlas.locate(p, self.grouping.as_ref())))
                .collect();
            return (
                200,
                json!(VillageResponse::Page(VillagePage {
                    grouping: self.grouping.name(),
                    tiles,
                    locations: Some(locations),
                    ..VillagePage::default()
                })),
            );
        }
        (
            200,
            json!(VillageResponse::Page(VillagePage {
                grouping: self.grouping.name(),
                version: Some(&self.version),
                root: Some(&atlas.root),
                tiles: BTreeMap::from([(atlas.root.id.to_string(), &atlas.tiles[atlas.root.id])]),
                ..VillagePage::default()
            })),
        )
    }
}

/// A dependency grouping can be unavailable while folder pages keep working.
#[derive(Serialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum VillageResponse<'a> {
    Page(VillagePage<'a>),
    Unavailable { unavailable: &'a str },
}
