//! Findings that must stay quiet about good models, each beside the real fault
//! it still has to report.
use super::{Report, check};

fn cooked(text: &str) -> Report {
    let run = crate::kernel::recipe::program(text, &Default::default()).unwrap_or_else(|e| panic!("{e:?}"));
    let (model, _) = crate::kernel::eval::evaluate(&run.doc, &mut Default::default()).unwrap_or_else(|e| panic!("{e:?}"));
    check(&model, &run.doc)
}
fn told(text: &str, code: &str) -> Vec<String> {
    cooked(text).findings.into_iter().filter(|f| f.code == code).map(|f| format!("{} {}", f.message, f.fix)).collect()
}

#[test]
fn a_blade_that_ends_in_a_tip_or_an_edge_is_no_thin_wall() {
    let blade = "const s = (w, t, y) => [polygon([[-t, 0], [0, -w], [t, 0], [0, w]]), y]
        part(\"sword\", loft([s(0.025, 0.004, 0), s(0.02, 0.003, 0.6), s(0.015, 0.0024, 0.78), s(0.007, 0.0012, 0.84), s(0.003, 0.0005, 0.855), s(0.0008, 0.00012, 0.86)]))";
    assert!(told(blade, "thin_wall").is_empty());
    let chisel = "const s = (t, y) => [rect(0.03, t), y]
        part(\"chisel\", loft([s(0.02, 0), s(0.006, 0.3), s(0.0012, 0.38), s(0.0002, 0.4)]))";
    assert!(told(chisel, "thin_wall").is_empty());
}

#[test]
fn a_thin_place_counts_by_the_size_of_its_part() {
    let house = |hole: &str| told(&format!("part(\"house\", box(6, 3, 5).on([0, 0, 0]).cut({hole}, \"hole\"))"), "thin_wall");
    // Half a millimetre stays above each of these.
    assert!(house("box(0.01, 0.01, 0.01).move([1, 2.9945, 0])").is_empty());
    assert_eq!(house("box(2, 1, 2).move([0, 2.4995, 0])").len(), 1);
    // As small, but in a small part.
    let tile = "part(\"tile\", box(0.1, 0.02, 0.1).on([0, 0, 0]).cut(box(0.01, 0.01, 0.01).move([0, 0.0149, 0]), \"hole\"))";
    assert_eq!(told(tile, "thin_wall").len(), 1);
}

#[test]
fn faces_buried_in_a_wall_do_not_flicker() {
    let flush = |wall: &str| {
        told(
            &format!(
                "const a = material(\"a\", {{ color: \"#aa3322\" }}), b = material(\"b\", {{ color: \"#2233aa\" }})
                 const wall = part(\"wall\", {wall}, {{ touches: [\"beam\", \"tie\"] }})
                 part(\"beam\", box(0.3, 0.3, 0.3).move([0, 1, 0]), {{ parent: wall, material: a, touches: [\"wall\", \"tie\"] }})
                 part(\"tie\", box(0.2, 0.2, 0.2).move([0, 1.05, 0]), {{ parent: wall, material: b, touches: [\"wall\", \"beam\"] }})"
            ),
            "flickering_faces",
        )
    };
    // Far deeper than any gap: the wall is solid around them.
    assert!(flush("box(2, 2, 0.5).on([0, 0, 0])").is_empty());
    // In the open, and in a room, someone sees them.
    assert_eq!(flush("box(2, 0.85, 0.5).on([0, 0, 0])").len(), 1);
    assert_eq!(flush("box(4, 3, 4).on([0, 0, 0]).cut(box(3.6, 2.6, 3.6).move([0, 1.5, 0]), \"room\")").len(), 1);
}

#[test]
fn a_loose_piece_is_told_one_way() {
    let post = |more: &str| told(&format!("part(\"post\", union(box(0.2, 1, 0.2).on([0, 0, 0]), box(0.1, 0.1, 0.1).move([0, 1.06, 0]){more}))"), "loose_pieces");
    assert_eq!(
        post(""),
        ["1 of the 2 separate pieces in `post` is not joined to anything. The gap to the rest of it is 10 mm. Loose: 0.1 x 0.1 x 0.1 m at [0, 1.06, 0]. Move it by [0, -0.01, 0] so that it reaches into the rest."]
    );
    assert!(post(", box(0.1, 0.1, 0.1).move([0.3, 0.5, 0])")[0].starts_with("2 of the 3 separate pieces in `post` are not joined to anything."));
}
