//! Local integer coordinates and a bounded fan-out hierarchy double as a
//! spatial index. Each tile uses its gate (0, 0) as its coordinate origin.
use super::{
    grouping::{Group, Grouping},
    history::{Parcel, States},
};
use std::collections::BTreeMap;

pub use super::wire::{Lot, Point, Tile, Ward};

pub struct Atlas {
    pub root: Ward,
    pub tiles: Vec<Tile>,
    pub dependency_page: Option<axum::body::Bytes>,
    parents: Vec<Option<usize>>,
    addresses: BTreeMap<String, usize>,
}
impl Atlas {
    pub fn locate(&self, path: &str, grouping: &dyn Grouping) -> Vec<usize> {
        let mut here = Some(path);
        while let Some(name) = here {
            if let Some(&id) = self.addresses.get(name) {
                return std::iter::successors(Some(id), |i| self.parents[*i]).collect();
            }
            here = grouping.fallback(name);
        }
        vec![self.root.id]
    }
}

pub fn seed(path: &str) -> u32 {
    path.bytes().fold(2166136261u32, |h, b| {
        (h ^ u32::from(b)).wrapping_mul(16777619)
    })
}
fn add(a: Point, b: Point) -> Point {
    [a[0] + b[0], a[1] + b[1]]
}
fn turn([x, y]: Point, dir: u32) -> Point {
    match dir % 4 {
        1 => [-y, x],
        2 => [-x, -y],
        3 => [y, -x],
        _ => [x, y],
    }
}
fn distance(p: Point) -> i32 {
    let n = i64::from(p[0]).pow(2) + i64::from(p[1]).pow(2);
    n.isqrt() as i32 + 1
}
fn translate(lot: &Lot, by: Point) -> Lot {
    Lot {
        at: add(lot.at, by),
        door: add(lot.door, by),
        ..lot.clone()
    }
}

fn is_alive(lot: &Lot) -> bool {
    lot.states.last().is_some_and(|s| s.1 >= 0)
}
fn lot_spans(states: &States) -> Vec<[i64; 2]> {
    let mut out = vec![];
    let mut open: Option<i64> = None;
    for &(at, tier) in states {
        if tier >= 0 && open.is_none() {
            open = Some(at);
        } else if tier < 0
            && let Some(start) = open.take()
        {
            out.push([start, at]);
        }
    }
    if let Some(start) = open {
        out.push([start, -1]);
    }
    out
}
fn merge_spans(mut spans: Vec<[i64; 2]>) -> Vec<[i64; 2]> {
    spans.sort_by_key(|s| s[0]);
    let mut out: Vec<[i64; 2]> = vec![];
    for [start, end] in spans {
        let Some(last) = out.last_mut() else {
            out.push([start, end]);
            continue;
        };
        if last[1] < 0 {
            break;
        }
        if start <= last[1] {
            last[1] = if end < 0 { -1 } else { last[1].max(end) };
        } else {
            out.push([start, end]);
        }
    }
    out
}
fn lot(path: String, parcel: Parcel, at: Point, door: Point) -> Lot {
    Lot {
        importers: parcel.importers,
        path,
        at,
        door,
        loc: parcel.loc,
        states: parcel.states,
    }
}

fn hamlet_cluster(mut files: Vec<(String, Parcel)>, dir: u32) -> Tile {
    let mut tile = Tile::default();
    let n = files.len();
    if n == 1
        && let Some((path, parcel)) = files.pop()
    {
        let at = turn([0, -6], dir);
        let door = turn([0, -3], dir);
        tile.streets.push([[0, 0], door]);
        tile.lots.push(lot(path, parcel, at, door));
        return tile;
    }
    let step = std::f64::consts::TAU / n as f64;
    let base = (dir % 360) as f64 * (std::f64::consts::TAU / 360.0);
    for (i, (path, parcel)) in files.into_iter().enumerate() {
        let h = seed(&path);
        let jitter = ((h % 19) as f64 - 9.0) * 0.025;
        let angle = base + i as f64 * step + jitter;
        let rad = 10.0 + (h % 4) as f64;
        let at = [
            (angle.cos() * rad).round() as i32,
            (angle.sin() * rad).round() as i32,
        ];
        let door = [
            (angle.cos() * (rad - 4.0)).round() as i32,
            (angle.sin() * (rad - 4.0)).round() as i32,
        ];
        tile.streets.push([[0, 0], door]);
        tile.lots.push(lot(path, parcel, at, door));
    }
    tile
}
fn file_lane(files: Vec<(String, Parcel)>, dir: u32) -> Tile {
    if files.len() <= 6 {
        return hamlet_cluster(files, dir);
    }
    let mut tile = Tile::default();
    let mut previous = [0, 0];
    let middle = (files.len() as i32 - 1) / 4;
    for (i, (path, parcel)) in files.into_iter().enumerate() {
        let row = i as i32 / 2 - middle;
        let side = if i % 2 == 0 { 1 } else { -1 };
        let stagger = if side < 0 { 5 } else { 0 };
        let h = seed(&path);
        let x_pos = row * 12 + stagger;
        let bend = ((x_pos as f64 * 0.08).sin() * 5.0).round() as i32;
        let spine = turn([x_pos, bend], dir);
        let setback = 7 + (h % 3) as i32;
        let at = add(spine, turn([0, side * setback], dir));
        let door = add(spine, turn([0, side * 3], dir));
        if i % 2 == 0 {
            tile.streets.push([previous, spine]);
            previous = spine;
        } else {
            tile.streets.push([previous, spine]);
        }
        tile.streets.push([spine, door]);
        tile.lots.push(lot(path, parcel, at, door));
    }
    tile
}

// Four support intervals approximate the convex contour. Unlike a radius
// around the gate they leave both sides of a long, narrow street available.
const AXES: [Point; 4] = [[1, 0], [0, 1], [1, 1], [-1, 1]];
type Bounds = [[i32; 2]; 4];
fn dot(a: Point, b: Point) -> i32 {
    a[0] * b[0] + a[1] * b[1]
}
fn bounds(w: &Ward) -> Bounds {
    AXES.map(|axis| {
        let mut low = 0;
        let mut high = 0;
        for &point in &w.hull {
            let d = dot(point, axis);
            low = low.min(d);
            high = high.max(d);
        }
        // Parcel slack is quantized so small extensions keep the same supports.
        [low.div_euclid(6) * 6, (high + 5).div_euclid(6) * 6]
    })
}
fn spaced(at: Point, shape: &Bounds, placed: &[(Point, Bounds)]) -> bool {
    placed.iter().all(|(base, other)| {
        AXES.iter().enumerate().any(|(i, &axis)| {
            let offset = dot([at[0] - base[0], at[1] - base[1]], axis);
            offset + shape[i][0] >= other[i][1] + 3 || offset + shape[i][1] <= other[i][0] - 3
        })
    })
}
fn place(shape: &Bounds, placed: &[(Point, Bounds)], rotation: u32) -> Point {
    let Some(right) = placed.iter().map(|(p, b)| p[0] + b[0][1]).max() else {
        return [0, 0];
    };
    let mut best = [right - shape[0][0] + 6, 0];
    for (base, other) in placed {
        for step in 0..8 {
            let k = ((step + rotation) % 8) as usize;
            let i = k % 4;
            let [x, y] = AXES[i];
            let gap = if k < 4 {
                other[i][1] - shape[i][0] + 8
            } else {
                other[i][0] - shape[i][1] - 8
            };
            let offset = gap / (x * x + y * y);
            let p = add(*base, [x * offset, y * offset]);
            if distance(p) < distance(best) && spaced(p, shape, placed) {
                best = p;
            }
        }
    }
    best
}
fn avenue(mut wards: Vec<Ward>, rotation: u32) -> Tile {
    let mut tile = Tile::default();
    // Live dominant wards occupy the plaza; deleted historical wards settle on the rim.
    wards.sort_by_key(|w| (w.alive == 0, std::cmp::Reverse(w.r), seed(&w.path), w.id));
    let mut placed = Vec::new();
    for mut ward in wards {
        let shape = bounds(&ward);
        ward.at = place(&shape, &placed, rotation);
        placed.push((ward.at, shape));
        let nearest = tile
            .wards
            .iter()
            .min_by_key(|w| distance([ward.at[0] - w.at[0], ward.at[1] - w.at[1]]));
        tile.streets
            .push([nearest.map_or([0, 0], |w| w.at), ward.at]);
        tile.wards.push(ward);
    }
    tile
}

// A fixed set of support directions keeps the enclosing outline compact on the
// wire. Its vertices come from actual parcels and child outlines, in local space.
fn outline(tile: &Tile) -> Vec<Point> {
    let mut points = vec![[0, 0]];
    for w in &tile.wards {
        points.extend(w.hull.iter().map(|p| add(w.at, *p)));
    }
    points.extend(tile.lots.iter().map(|l| l.at));
    const DIRS: [Point; 12] = [
        [10, 0],
        [9, 5],
        [5, 9],
        [0, 10],
        [-5, 9],
        [-9, 5],
        [-10, 0],
        [-9, -5],
        [-5, -9],
        [0, -10],
        [5, -9],
        [9, -5],
    ];
    let margin = if tile.lots.is_empty() { 3 } else { 8 };
    DIRS.iter()
        .filter_map(|&[x, y]| {
            let p = points
                .iter()
                .max_by_key(|p| i64::from(x) * i64::from(p[0]) + i64::from(y) * i64::from(p[1]))?;
            Some(add(*p, [x * margin / 10, y * margin / 10]))
        })
        .collect()
}

fn save(tiles: &mut Vec<Tile>, (path, cluster): (&str, bool), tile: Tile) -> Ward {
    let hull = outline(&tile);
    let extent = hull.iter().copied().map(distance).max().unwrap_or(8);
    // Spare ground around a ward accommodates new lots before adjoining gates move.
    let step = ((extent / 12).max(8) as u32).next_power_of_two() as i32;
    let r = (extent + step - 1) / step * step;
    let count = tile.lots.len() + tile.wards.iter().map(|w| w.count).sum::<usize>();
    let alive = tile.lots.iter().filter(|l| is_alive(l)).count()
        + tile.wards.iter().map(|w| w.alive).sum::<usize>();
    let loc = tile
        .lots
        .iter()
        .filter(|l| is_alive(l))
        .map(|l| l.loc)
        .sum::<i64>()
        + tile.wards.iter().map(|w| w.loc).sum::<i64>();
    let spans = merge_spans(
        tile.lots
            .iter()
            .flat_map(|l| lot_spans(&l.states))
            .chain(tile.wards.iter().flat_map(|w| w.spans.iter().copied()))
            .collect(),
    );
    let mut landmarks: Vec<_> = tile
        .lots
        .iter()
        .cloned()
        .chain(
            tile.wards
                .iter()
                .flat_map(|w| w.landmarks.iter().map(|l| translate(l, w.at))),
        )
        .collect();
    landmarks.sort_by_cached_key(|l| {
        (
            !is_alive(l),
            std::cmp::Reverse(l.states.iter().map(|s| s.1).max()),
            seed(&l.path),
        )
    });
    landmarks.truncate(5);
    let id = tiles.len();
    tiles.push(tile);
    Ward {
        file: None,
        cluster,
        id,
        at: [0, 0],
        path: path.into(),
        r,
        count,
        alive,
        loc,
        spans,
        hull,
        landmarks,
    }
}

const BLOCK: usize = 16;
fn assemble(mut group: Group, tiles: &mut Vec<Tile>) -> Ward {
    if !group.keep
        && group.file.is_none()
        && group.files.is_empty()
        && group.groups.len() == 1
        && let Some(only) = group.groups.pop()
    {
        return assemble(only, tiles);
    }
    let file = group.file.as_ref().map(|(path, _)| path.clone());
    group.files.extend(group.file.take());
    let mut ward = assemble_contents(group, tiles);
    ward.file = file;
    ward
}

fn assemble_contents(group: Group, tiles: &mut Vec<Tile>) -> Ward {
    let Group {
        name: path,
        groups,
        mut files,
        cluster,
        ..
    } = group;
    let rotation = seed(&path);
    let mut wards: Vec<_> = groups.into_iter().map(|g| assemble(g, tiles)).collect();
    files.sort_by_cached_key(|(name, parcel)| (parcel.states[0].0, seed(name)));
    if wards.is_empty() && files.len() <= 24 {
        return save(tiles, (&path, cluster), file_lane(files, rotation));
    }
    let mut files = files.into_iter().peekable();
    while files.peek().is_some() {
        let group = files.by_ref().take(BLOCK).collect();
        wards.push(save(tiles, (&path, cluster), file_lane(group, rotation)));
    }
    while wards.len() > 24 {
        wards = wards
            .chunks(BLOCK)
            .map(|group| save(tiles, (&path, cluster), avenue(group.to_vec(), rotation)))
            .collect();
    }
    save(tiles, (&path, cluster), avenue(wards, rotation))
}

pub fn build(tree: Group) -> Atlas {
    let mut tiles = vec![];
    let root = assemble(tree, &mut tiles);
    let mut parents = vec![None; tiles.len()];
    let mut addresses = BTreeMap::new();
    for (parent, tile) in tiles.iter().enumerate() {
        for ward in &tile.wards {
            parents[ward.id] = Some(parent);
            // Parents are emitted last. A real directory supersedes its visual blocks.
            addresses.insert(ward.path.clone(), ward.id);
        }
    }
    addresses.insert(root.path.clone(), root.id);
    // A group's own file may share its key. Exact files win over group and
    // visual-block addresses, including when the root itself is a building.
    for (id, tile) in tiles.iter().enumerate() {
        addresses.extend(tile.lots.iter().map(|lot| (lot.path.clone(), id)));
    }
    Atlas {
        root,
        tiles,
        dependency_page: None,
        parents,
        addresses,
    }
}
