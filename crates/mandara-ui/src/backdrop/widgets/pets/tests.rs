use chrono::TimeZone as _;

use super::super::layout::tests::Fixed;
use super::*;

const PX: u32 = 64;

fn at(hour: u32, ms: i64) -> DateTime<Local> {
    Local.with_ymd_and_hms(2026, 3, 1, hour, 0, 0).unwrap() + chrono::Duration::milliseconds(ms)
}

fn drawn(animal: PetAnimal, pose: Pose) -> Drawn {
    Drawn::new(animal, 1, PX, pose).unwrap()
}

fn widget(animal: PetAnimal) -> PetWidget {
    PetWidget { animal, size: 100.0, name: "Pip".into(), ..Default::default() }
}

/// A box that moved with the pet would make it jump around the desktop.
#[test]
fn every_movement_stays_inside_the_same_box() {
    for animal in PetAnimal::ALL {
        for (pose, hour) in [(Pose::Awake, 14), (Pose::Asleep, 2)] {
            let d = drawn(animal, pose);
            for i in 0..240 {
                for mood in [Mood::default(), Mood { poked: Some(i * 12), music: false, ahead: 0.0 }, Mood { poked: None, music: true, ahead: ahead("pet-dog") }] {
                    let c = pet(&widget(animal), Some(&d), &at(hour, i * 83), mood, 1.0, &mut Fixed);
                    assert!((c.size.0 - 160.0).abs() < 0.01 && (c.size.1 - 150.0).abs() < 0.01, "{animal:?} {pose:?} frame {i}: {:?}", c.size);
                    assert!(c.marks.iter().all(|m| m.live && !m.casts) && c.hits.len() == 1);
                }
            }
        }
    }
}

#[test]
fn a_pet_still_being_drawn_keeps_its_place() {
    let c = pet(&widget(PetAnimal::Cat), None, &at(14, 0), Mood::default(), 1.0, &mut Fixed);
    assert!((c.size.0 - 160.0).abs() < 0.01 && c.marks.len() == 1 && c.hits.len() == 1);
}

#[test]
fn it_sleeps_at_night_and_wakes_in_the_morning() {
    assert!(asleep(&at(2, 0)) && !asleep(&at(6, 0)) && !asleep(&at(23, 0)));
}

/// Over a few minutes it looks around, blinks, and swings its tail.
#[test]
fn an_awake_pet_does_more_than_breathe() {
    let turns: std::collections::HashSet<usize> = (0..3000).map(|i| turn(i as f32 / 10.0).0).collect();
    assert!(turns.len() > 4 && turns.contains(&AHEAD), "{turns:?}");
    let d = drawn(PetAnimal::Fox, Pose::Awake);
    let f = &d.sprites.faces[AHEAD];
    let shown = |t: f32| eyes(f, t, (false, false, false)).map(|l| l as *const Layer);
    assert_eq!(shown(1.0), f.open.as_ref().map(|l| l as *const Layer));
    assert_eq!(shown(0.15), f.shut.as_ref().map(|l| l as *const Layer), "a blink");
    assert_eq!(d.sprites.tails.len(), SWINGS);
}

/// Every coat has colours, and every animal every coat its list names.
#[test]
fn each_coat_named_is_drawn_and_looks_its_own_way() {
    for animal in PetAnimal::ALL {
        assert_eq!(animals::coats(animal).len(), animal.coats().len());
        let bodies: Vec<_> = (1..=animal.coats().len() as u32).map(|c| sprites::make(animal, c, PX, Pose::Still).unwrap().body.pixmap).collect();
        for (i, a) in bodies.iter().enumerate() {
            for b in &bodies[i + 1..] {
                assert_ne!(a.data(), b.data(), "{animal:?}");
            }
        }
        // Past the last coat: the last one.
        let last = sprites::make(animal, 99, PX, Pose::Still).unwrap().body.pixmap;
        assert_eq!(last.data(), bodies.last().unwrap().data());
    }
}

/// The drawings are bounded however large a pet is asked for.
#[test]
fn a_huge_pet_is_stretched_not_drawn_larger() {
    let d = sprites::make(PetAnimal::Rabbit, 1, 100_000, Pose::Still).unwrap();
    assert!(d.body.pixmap.width() < sprites::MAX_PX * 2 && d.body.pixmap.height() < sprites::MAX_PX * 2);
}

/// Pets side by side each blink and look around in their own time.
#[test]
fn each_pet_lives_a_little_ahead_of_the_clock() {
    let all = ["pet-cat", "pet-dog", "pet-rabbit", "pet-fox"].map(ahead);
    assert!(all.iter().all(|a| (0.0..300.0).contains(a)));
    for (i, a) in all.iter().enumerate() {
        assert!(all[i + 1..].iter().all(|b| ((a - b) % BLINK_EVERY_S).abs() > BLINK[2]), "{all:?}");
    }
    assert_eq!(ahead("pet-cat"), ahead("pet-cat"));
}

/// A ray moves on by the distance it is told, so one too long would jump
/// past an ear's rim and leave a bite in it.
#[test]
fn no_ray_steps_over_an_ear() {
    use super::fur::{Ear, V};
    let ear = Ear { base: V(0.07, 0.15, -0.075), tip: V(0.15, 0.6, -0.15), width: 0.066, thick: 0.017, face: V(0.45, 0.0, 1.0), hollow: -0.04, round: 0.42 }.framed();
    let steps = [-1.0, -0.5, 0.0, 0.5, 1.0];
    for i in 0..24_000 {
        let from = V(-0.15 + 0.02 * (i % 24) as f32, 0.1 + 0.03 * (i / 24 % 20) as f32, -0.45 + 0.014 * (i / 480) as f32);
        let reach = ear.dist(from) * 0.9;
        if reach <= 0.0 {
            continue;
        }
        for n in 0..125 {
            let (x, y, z) = (steps[n % 5], steps[n / 5 % 5], steps[n / 25]);
            let dir = V(x, y, z);
            if dir.length() > 0.0 {
                assert!(ear.dist(from + dir.unit() * reach) > -0.001, "{x} {y} {z} from point {i}, {reach} away");
            }
        }
    }
}
