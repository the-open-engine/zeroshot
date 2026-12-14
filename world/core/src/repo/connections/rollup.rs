use super::Edge;
use std::collections::BTreeMap;

pub fn divergence(a: &str, b: &str) -> Option<(String, String, String)> {
    let a: Vec<_> = a.split('/').collect();
    let b: Vec<_> = b.split('/').collect();
    let common = a.iter().zip(&b).take_while(|(a, b)| a == b).count();
    if common >= a.len().min(b.len()) {
        return None;
    }
    Some((
        a[..common].join("/"),
        a[..=common].join("/"),
        b[..=common].join("/"),
    ))
}
pub fn rollup(edges: &[Edge], k: usize) -> Vec<Edge> {
    let mut groups = BTreeMap::<(String, String, String), Edge>::new();
    for edge in edges {
        let Some((_, mut a, mut b)) = divergence(&edge.source, &edge.target) else {
            continue;
        };
        if edge.channel == "co_change" && a > b {
            std::mem::swap(&mut a, &mut b);
        }
        let group = groups
            .entry((edge.channel.clone(), a.clone(), b.clone()))
            .or_insert(Edge {
                source: a,
                target: b,
                channel: edge.channel.clone(),
                score: 0.0,
                support: 0,
            });
        group.score += edge.score;
        group.support += edge.support;
    }
    cap(groups.into_values().collect(), k)
}
// Wire order is descending score, then (channel, source, target) in Unicode
// scalar order, equivalent to Rust's UTF-8 string order.
pub fn cap(mut edges: Vec<Edge>, k: usize) -> Vec<Edge> {
    edges.sort_by(|a, b| {
        b.score.total_cmp(&a.score).then_with(|| {
            (&a.channel, &a.source, &a.target).cmp(&(&b.channel, &b.source, &b.target))
        })
    });
    let mut degrees = BTreeMap::<(String, String, String), usize>::new();
    edges
        .into_iter()
        .filter(|e| {
            let level = divergence(&e.source, &e.target)
                .map(|v| v.0)
                .unwrap_or_default();
            let a = (e.channel.clone(), level.clone(), e.source.clone());
            let b = (e.channel.clone(), level, e.target.clone());
            if *degrees.get(&a).unwrap_or(&0) >= k || *degrees.get(&b).unwrap_or(&0) >= k {
                return false;
            }
            *degrees.entry(a).or_default() += 1;
            *degrees.entry(b).or_default() += 1;
            true
        })
        .collect()
}
