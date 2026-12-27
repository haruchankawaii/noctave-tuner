//! The drawing and live controls share physical-string coordinates from the SVG.

use crate::HeadstockRoute;
use noctave_instruments::InstrumentKind;
use std::{collections::HashMap, sync::OnceLock};

fn attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let marker = format!("{name}=\"");
    tag.split_once(&marker)?
        .1
        .split_once('"')
        .map(|(value, _)| value)
}

fn routes(svg: &str) -> Vec<HeadstockRoute> {
    let header = svg.split('>').next().unwrap_or_default();
    let width: f32 = attribute(header, "width")
        .unwrap_or("160")
        .parse()
        .expect("SVG width");
    let height: f32 = attribute(header, "height")
        .unwrap_or("300")
        .parse()
        .expect("SVG height");
    let mut indexed = Vec::new();
    for element in svg.split("<path").skip(1) {
        let tag = element.split('>').next().unwrap_or_default();
        let Some(index) = attribute(tag, "data-target-index") else {
            continue;
        };
        let coordinate = |name| {
            attribute(tag, name)
                .expect("headstock coordinate")
                .parse::<f32>()
                .expect("numeric headstock coordinate")
        };
        let index: usize = index.parse().expect("physical string index");
        indexed.push((
            index,
            HeadstockRoute {
                valid: true,
                nut_x: coordinate("data-nut-x") / width,
                nut_y: coordinate("data-nut-y") / height,
                peg_x: coordinate("data-peg-x") / width,
                peg_y: coordinate("data-peg-y") / height,
                left: attribute(tag, "data-side") == Some("left"),
                row: attribute(tag, "data-row")
                    .expect("headstock key row")
                    .parse()
                    .expect("numeric key row"),
            },
        ));
    }
    indexed.sort_by_key(|(index, _)| *index);
    for (expected, (actual, _)) in indexed.iter().enumerate() {
        assert_eq!(
            expected, *actual,
            "SVG physical string indices must be contiguous"
        );
    }
    indexed.into_iter().map(|(_, route)| route).collect()
}

fn drawings() -> &'static HashMap<InstrumentKind, Vec<HeadstockRoute>> {
    static DRAWINGS: OnceLock<HashMap<InstrumentKind, Vec<HeadstockRoute>>> = OnceLock::new();
    DRAWINGS.get_or_init(|| {
        [
            (
                InstrumentKind::ElectricGuitar6,
                include_str!("../ui/assets/electric-guitar-6.svg"),
            ),
            (
                InstrumentKind::ElectricGuitar7,
                include_str!("../ui/assets/electric-guitar-7.svg"),
            ),
            (
                InstrumentKind::ElectricGuitar8,
                include_str!("../ui/assets/electric-guitar-8.svg"),
            ),
            (
                InstrumentKind::ElectricGuitar9,
                include_str!("../ui/assets/electric-guitar-9.svg"),
            ),
            (
                InstrumentKind::AcousticGuitar,
                include_str!("../ui/assets/acoustic-guitar-6.svg"),
            ),
            (
                InstrumentKind::ClassicalGuitar,
                include_str!("../ui/assets/classical-guitar-6.svg"),
            ),
            (
                InstrumentKind::Guitar12,
                include_str!("../ui/assets/acoustic-guitar-12.svg"),
            ),
            (
                InstrumentKind::Bass4,
                include_str!("../ui/assets/bass-4.svg"),
            ),
            (
                InstrumentKind::Bass5,
                include_str!("../ui/assets/bass-5.svg"),
            ),
            (
                InstrumentKind::Bass6,
                include_str!("../ui/assets/bass-6.svg"),
            ),
            (
                InstrumentKind::Violin,
                include_str!("../ui/assets/violin.svg"),
            ),
            (
                InstrumentKind::UkuleleConcert,
                include_str!("../ui/assets/ukulele-concert.svg"),
            ),
            (
                InstrumentKind::UkuleleTenor,
                include_str!("../ui/assets/ukulele-tenor.svg"),
            ),
        ]
        .into_iter()
        .map(|(kind, svg)| (kind, routes(svg)))
        .collect()
    })
}

/// Canonical headstock art asset ID for instruments that share a physical peg layout.
pub fn headstock_visual_id(kind: InstrumentKind) -> &'static str {
    match kind {
        InstrumentKind::UkuleleSoprano | InstrumentKind::UkuleleBaritone => "ukulele-concert",
        InstrumentKind::Viola | InstrumentKind::Cello | InstrumentKind::DoubleBass => "violin",
        other => other.id(),
    }
}

/// The index is the preset's physical order, including reentrant and paired tunings.
pub fn headstock_route(kind: InstrumentKind, index: usize) -> HeadstockRoute {
    let resolved = match kind {
        InstrumentKind::UkuleleSoprano | InstrumentKind::UkuleleBaritone => {
            InstrumentKind::UkuleleConcert
        }
        InstrumentKind::Viola | InstrumentKind::Cello | InstrumentKind::DoubleBass => {
            InstrumentKind::Violin
        }
        other => other,
    };
    drawings()
        .get(&resolved)
        .and_then(|rows| rows.get(index))
        .cloned()
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drawings_map_every_physical_string_to_a_unique_nut_slot_and_peg() {
        for (kind, routes) in drawings() {
            assert_eq!(
                routes.len(),
                usize::from(kind.string_count().unwrap()),
                "{}",
                kind.id()
            );
            for (index, route) in routes.iter().enumerate() {
                assert!(route.valid);
                assert!(route.row >= 0);
                for coordinate in [route.nut_x, route.nut_y, route.peg_x, route.peg_y] {
                    assert!(
                        (0.0..1.0).contains(&coordinate),
                        "{} string {}",
                        kind.id(),
                        index
                    );
                }
                if index > 0 {
                    assert!(
                        routes[index - 1].nut_x < route.nut_x,
                        "physical nut order: {}",
                        kind.id()
                    );
                }
                for other in routes.iter().skip(index + 1) {
                    assert!(
                        route.peg_x != other.peg_x || route.peg_y != other.peg_y,
                        "shared peg: {}",
                        kind.id()
                    );
                    assert!(
                        route.left != other.left || route.row != other.row,
                        "overlapping keys: {}",
                        kind.id()
                    );
                }
            }
        }
        for kind in [
            InstrumentKind::ElectricGuitar6,
            InstrumentKind::ElectricGuitar7,
            InstrumentKind::ElectricGuitar8,
            InstrumentKind::ElectricGuitar9,
        ] {
            assert!(drawings()[&kind].iter().all(|route| route.left));
        }
    }
}
