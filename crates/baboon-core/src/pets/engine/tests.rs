use super::*;

const TICK: f64 = 1.0 / 30.0;

fn settings(adopted: &[&str]) -> Settings {
    Settings { enabled: true, adopted: adopted.iter().map(|id| id.to_string()).collect(), ..Settings::default() }
}

fn backstage(adopted: &[&str], behind: &[&str]) -> Settings {
    Settings { backstage: behind.iter().map(|id| id.to_string()).collect(), ..settings(adopted) }
}

fn stage(seed: u64, adopted: &[&str]) -> Pets {
    let mut pets = Pets::new(seed);
    pets.set_stage_size(800.0, 500.0);
    pets.configure(&settings(adopted));
    pets
}

fn run(pets: &mut Pets, seconds: f64, mut each: impl FnMut(&Pets)) {
    for _ in 0..(seconds * 30.0) as usize {
        pets.step(TICK);
        each(pets);
    }
}

fn quietly(pets: &mut Pets, seconds: f64) {
    run(pets, seconds, |_| {});
}

fn has(actor: &Actor, kind: ParticleKind) -> bool {
    actor.particles.iter().any(|particle| particle.kind == kind)
}

#[test]
fn the_cast_follows_the_settings() {
    let mut pets = Pets::new(1);
    pets.set_stage_size(900.0, 600.0);
    pets.configure(&backstage(&["octo", "cat"], &["cat"]));
    assert_eq!(pets.actors.iter().map(Actor::id).collect::<Vec<_>>(), ["octo", "cat"]);
    assert_eq!((pets.actors[0].layer, pets.actors[1].layer), (Layer::Front, Layer::Backstage));
    assert!(!pets.should_run(), "no ticking without a visible window");
    pets.visible = true;
    assert!(pets.should_run());
    for actor in &pets.actors {
        assert!(actor.position.x > 0.0 && actor.position.x < 900.0 && actor.position.y > 0.0 && actor.position.y <= 600.0);
    }

    // Letting the cat out keeps the same actor, where it was, and bounces it.
    let was = pets.actors[1].loc;
    pets.configure(&settings(&["octo", "cat"]));
    let cat = &pets.actors[1];
    assert_eq!((cat.loc, cat.layer), (was, Layer::Front));
    assert!(cat.pop_scale > 1.0);
    assert!(["yay!", "free!", "hi!"].contains(&cat.bubble.as_deref().unwrap()));

    pets.configure(&settings(&["cat", "unicorn", "cat"]));
    assert_eq!(pets.actors.iter().map(Actor::id).collect::<Vec<_>>(), ["cat"]);
    assert_eq!(pets.size, Size::Medium);
    pets.configure(&Settings { size: Size::Large, ..settings(&["cat"]) });
    assert_eq!(pets.size, Size::Large);

    pets.configure(&Settings { enabled: false, ..settings(&["cat"]) });
    assert!(pets.actors.is_empty(), "switching pets off clears the stage");
    assert!(!pets.should_run());
}

#[test]
fn pets_stay_on_stage_and_get_around() {
    let mut pets = stage(7, &["duck", "octo", "bat", "frog", "snail"]);
    let starts: Vec<Point> = pets.actors.iter().map(|actor| actor.position).collect();
    let mut moods = std::collections::HashSet::new();
    let mut napped = std::collections::HashSet::new();
    run(&mut pets, 60.0, |pets| {
        for actor in &pets.actors {
            assert!(
                (0.0..=800.0).contains(&actor.position.x) && (0.0..=500.0).contains(&actor.position.y),
                "{} left the stage",
                actor.id()
            );
            moods.insert(actor.mood);
            if actor.mood == Mood::Napping {
                napped.insert(actor.id());
            }
        }
    });
    for (actor, start) in pets.actors.iter().zip(starts) {
        assert!(napped.contains(actor.id()) || actor.position != start, "{} went somewhere in a minute (or napped)", actor.id());
    }
    assert!(moods.contains(&Mood::Wandering));
    assert!(!moods.contains(&Mood::Lonely), "nobody is lonely out front");
}

#[test]
fn a_resize_keeps_everyone_on_stage() {
    let mut pets = Pets::new(3);
    pets.set_stage_size(1400.0, 900.0);
    pets.configure(&settings(&["duck", "ghost", "bat"]));
    quietly(&mut pets, 5.0);
    pets.set_stage_size(780.0, 500.0);
    for actor in &pets.actors {
        assert!(actor.position.x <= 780.0 && actor.position.y <= 500.0);
    }
    // A stage shorter than a pet is still a stage.
    pets.set_stage_size(60.0, 20.0);
    quietly(&mut pets, 2.0);
    assert!(pets.actors.iter().all(|actor| actor.loc.x.is_finite() && actor.loc.y.is_finite()));
}

#[test]
fn hovering_pets_and_a_click_startles() {
    let mut pets = stage(11, &["blob"]);
    let centre = |pets: &Pets| Point::new(pets.actors[0].position.x, pets.actors[0].position.y - 22.0);

    pets.pointer = Some(centre(&pets));
    quietly(&mut pets, 1.0);
    let blob = &pets.actors[0];
    assert_eq!((blob.mood, blob.pose.eyes), (Mood::Happy, Eyes::Happy), "the pointer resting on a pet pets it");
    assert!(blob.pose.opacity < 1.0, "a petted pet goes translucent so the content under it stays readable");
    assert!(has(blob, ParticleKind::Heart));

    pets.pointer = None;
    quietly(&mut pets, 1.0);
    assert_ne!(pets.actors[0].mood, Mood::Happy);
    assert_eq!(pets.actors[0].pose.opacity, 1.0);

    let on_it = centre(&pets);
    assert!(pets.click(on_it));
    quietly(&mut pets, 0.1);
    assert_eq!((pets.actors[0].mood, pets.actors[0].pose.eyes), (Mood::Startled, Eyes::Wide));
    quietly(&mut pets, 2.0);
    assert_ne!(pets.actors[0].mood, Mood::Startled, "a startle passes");
}

#[test]
fn the_pointer_is_ignored_when_switched_off() {
    let mut pets = Pets::new(11);
    pets.set_stage_size(800.0, 500.0);
    pets.configure(&Settings { react_to_pointer: false, ..settings(&["blob"]) });
    pets.pointer = Some(Point::new(pets.actors[0].position.x, pets.actors[0].position.y - 22.0));
    quietly(&mut pets, 1.0);
    assert_ne!(pets.actors[0].mood, Mood::Happy);
}

#[test]
fn a_treat_gets_eaten() {
    let mut pets = stage(5, &["duck", "rock"]);
    pets.give_treat();
    assert!(pets.treat.is_some());
    let mut ate = false;
    run(&mut pets, 45.0, |pets| ate |= pets.actors[0].mood == Mood::Eating);
    assert!(ate, "the duck came for the cookie");
    assert!(pets.treat.is_none(), "and ate it");
}

#[test]
fn a_treat_nobody_comes_for_goes_stale() {
    let mut pets = stage(5, &["rock"]);
    pets.give_treat();
    quietly(&mut pets, 59.0);
    assert!(pets.treat.is_some());
    quietly(&mut pets, 2.0);
    assert!(pets.treat.is_none());
}

#[test]
fn calling_over_gathers_the_front_pets() {
    let mut pets = Pets::new(9);
    pets.set_stage_size(800.0, 500.0);
    pets.configure(&backstage(&["duck", "cat"], &["cat"]));
    pets.actors[0].loc.x = 60.0;
    pets.call_over();
    assert_eq!(pets.actors[0].mood, Mood::ComingOver);
    let mut cheered_at = None;
    run(&mut pets, 30.0, |pets| {
        if pets.actors[0].mood == Mood::Cheering && cheered_at.is_none() {
            cheered_at = Some(pets.actors[0].position.x);
        }
    });
    let at = cheered_at.expect("the duck fell in and cheered");
    assert!((at - 400.0).abs() < 60.0, "alone, it stands in the middle of the floor: {at}");
    assert_ne!(pets.actors[1].mood, Mood::ComingOver, "a pet backstage cannot come");
}

#[test]
fn calling_over_is_an_army_that_cheers() {
    let mut pets = stage(9, &["duck", "frog", "octo", "bat", "snail"]);
    pets.call_over();
    let mut line_up = std::collections::HashMap::new();
    let (mut hopped, mut shouted, mut confetti) = (std::collections::HashSet::new(), std::collections::HashSet::new(), false);
    run(&mut pets, 40.0, |pets| {
        for actor in pets.actors.iter().filter(|actor| actor.mood == Mood::Cheering) {
            line_up.insert(actor.id(), actor.loc);
            if actor.pose.lift > 1.0 {
                hopped.insert(actor.id());
            }
            if actor.bubble.as_deref().is_some_and(|said| CHEERS.contains(&said)) {
                shouted.insert(actor.id());
            }
            confetti |= has(actor, ParticleKind::Confetti);
        }
    });
    assert_eq!(line_up.len(), 5, "everyone got there and cheered: {:?}", line_up.keys());
    // Two ranks: the walkers in a row along the floor, in the order they were called and
    // evenly spaced; the floaters and the bat hovering behind them, centred on the same spot.
    let floor: Vec<f64> = ["duck", "frog", "snail"].iter().map(|id| line_up[id].x).collect();
    assert!(floor[0] < floor[1] && floor[1] < floor[2], "in the order they were called");
    assert!(((floor[1] - floor[0]) - (floor[2] - floor[1])).abs() < 2.0, "evenly spaced");
    assert!((floor[1] - 400.0).abs() < 60.0, "centred on the free floor");
    let air = [line_up["octo"], line_up["bat"]];
    assert!(((air[0].x + air[1].x) / 2.0 - floor[1]).abs() < 3.0, "the back rank is centred on the front one");
    assert!(air.iter().all(|spot| spot.y < line_up["duck"].y - 20.0), "and hovers behind it");
    assert_eq!(hopped.len(), 5, "a wave of hops");
    assert!(!shouted.is_empty(), "and something shouted");
    assert!(confetti);
    quietly(&mut pets, 20.0);
    assert!(!pets.actors.iter().any(|actor| actor.mood == Mood::Cheering), "then the day goes on");
}

#[test]
fn the_docks_corner_is_not_the_pets() {
    let mut pets = Pets::new(3);
    pets.set_stage_size(800.0, 500.0);
    assert!(pets.keep_out().is_none());
    pets.set_dock_footprint(220.0, 56.0);
    pets.configure(&settings(&["duck", "frog", "snail", "blob", "octo", "bat"]));
    let zone = pets.keep_out().unwrap();
    assert!((zone.max_x() - 800.0).abs() < 0.01 && (zone.max_y() - 500.0).abs() < 0.01);
    for actor in &pets.actors {
        assert!(!zone.contains(actor.loc), "{} was not placed in the corner", actor.id());
    }

    let mut loitered = std::collections::HashSet::new();
    run(&mut pets, 180.0, |pets| {
        for actor in &pets.actors {
            if matches!(actor.activity, Activity::Idle { .. } | Activity::Sleeping { .. }) && zone.contains(actor.loc) {
                loitered.insert(actor.id());
            }
        }
    });
    assert!(loitered.is_empty(), "nobody idles or naps under the buttons: {loitered:?}");

    for _ in 0..25 {
        pets.give_treat();
        let x = pets.treat.unwrap().position.x;
        assert!(x > 0.0 && x < zone.min_x(), "a treat never lands under the buttons");
    }

    pets.call_over();
    quietly(&mut pets, 30.0);
    for actor in &pets.actors {
        assert!(!zone.contains(actor.loc), "{} does not line up in the corner", actor.id());
    }

    // A pointer over the buttons is you reaching for a control: nobody comes to look.
    pets.actors[0].loc.x = zone.min_x() - 40.0;
    pets.pointer = Some(zone.mid());
    let mut curious = false;
    run(&mut pets, 12.0, |pets| curious |= matches!(pets.actors[0].mood, Mood::Curious | Mood::Happy));
    assert!(!curious);
}

#[test]
fn a_rock_is_a_rock() {
    let mut pets = stage(2, &["rock"]);
    let start = pets.actors[0].position;
    quietly(&mut pets, 120.0);
    assert_eq!((pets.actors[0].position, pets.actors[0].mood), (start, Mood::BeingARock));
    pets.nap("rock");
    assert!(!pets.actors[0].is_sleeping(), "rocks do not nap; they are already doing nothing");
    assert_eq!(Mood::BeingARock.label(true), "being a rock backstage");
}

#[test]
fn a_nap_and_a_wake() {
    let mut pets = stage(4, &["cat"]);
    pets.nap("cat");
    assert!(pets.actors[0].is_sleeping());
    quietly(&mut pets, 3.0);
    let cat = &pets.actors[0];
    assert_eq!((cat.mood, cat.pose.eyes), (Mood::Napping, Eyes::Closed));
    assert!(has(cat, ParticleKind::Z));
    pets.wake("cat");
    assert!(!pets.actors[0].is_sleeping());
    quietly(&mut pets, 0.2);
    let cat = &pets.actors[0];
    assert_eq!((cat.mood, cat.pose.mouth), (Mood::Waking(WakeStyle::Grumpy), Mouth::Frown), "Miso does not care to be woken");
    assert!(cat.bubble.is_some(), "and says so");
    quietly(&mut pets, 8.0);
    assert_ne!(pets.actors[0].mood, Mood::Waking(WakeStyle::Grumpy), "but gets over it");

    if pets.actors[0].is_sleeping() {
        pets.wake("cat");
        quietly(&mut pets, 8.0);
    }
    pets.nap("cat");
    let near = Point::new(pets.actors[0].position.x, pets.actors[0].position.y - 20.0);
    assert!(pets.click(near));
    assert!(
        matches!(pets.actors[0].activity, Activity::Waking { style: WakeStyle::Grumpy, .. }),
        "a click wakes a sleeper, the grumpy way: {:?}",
        pets.actors[0].activity
    );
}

#[test]
fn everyone_wakes_their_own_way() {
    let mut pets = stage(4, &["duck", "snail", "shroom"]);

    // Quackers bolts upright, then shakes it off.
    pets.nap("duck");
    pets.wake("duck");
    quietly(&mut pets, 0.2);
    let duck = &pets.actors[0];
    assert_eq!((duck.mood, duck.pose.eyes), (Mood::Waking(WakeStyle::Startled), Eyes::Wide));
    assert!(duck.pose.lift > 0.0, "up off the floor");
    quietly(&mut pets, 3.0);
    assert_ne!(pets.actors[0].mood, Mood::Waking(WakeStyle::Startled));

    // Turbo surfaces slowly, with a yawn in the middle, and takes longer than anyone.
    pets.nap("snail");
    pets.wake("snail");
    let (mut yawned, mut ticks) = (false, 0);
    run(&mut pets, 12.0, |pets| {
        let snail = &pets.actors[1];
        if snail.mood == Mood::Waking(WakeStyle::Groggy) {
            ticks += 1;
            yawned |= snail.pose.mouth == Mouth::Open;
        }
    });
    assert!(yawned, "a yawn");
    assert!(ticks as f64 / 30.0 > 5.0, "and it takes its time");

    // Spore sheds spores when it jumps.
    pets.nap("shroom");
    pets.wake("shroom");
    quietly(&mut pets, 0.2);
    assert!(has(&pets.actors[2], ParticleKind::Spore));
}

#[test]
fn sleepers_wake_on_their_own_with_a_yawn() {
    let mut pets = stage(9, &["cat"]);
    pets.nap("cat");
    let (mut yawned, mut grumbled) = (false, false);
    run(&mut pets, 260.0, |pets| {
        yawned |= pets.actors[0].mood == Mood::Waking(WakeStyle::Gentle);
        grumbled |= pets.actors[0].mood == Mood::Waking(WakeStyle::Grumpy);
    });
    assert!(yawned, "a nap ends on its own with a yawn and a stretch");
    assert!(!grumbled, "and nobody is grumpy about waking up by themselves");
}

#[test]
fn grumpy_sleepers_sometimes_go_straight_back_to_sleep() {
    let mut pets = stage(5, &["cat"]);
    let mut back_to_sleep = 0;
    for _ in 0..16 {
        if !pets.actors[0].is_sleeping() {
            pets.nap("cat");
        }
        pets.wake("cat");
        quietly(&mut pets, 5.0);
        if pets.actors[0].is_sleeping() {
            back_to_sleep += 1;
        }
    }
    assert!(back_to_sleep > 0, "five more minutes, sometimes");
    assert!(back_to_sleep < 16, "but not every time");
}

#[test]
fn backstage_is_lonely() {
    let mut pets = Pets::new(6);
    pets.set_stage_size(800.0, 500.0);
    pets.configure(&backstage(&["duck"], &["duck"]));
    quietly(&mut pets, 20.0);
    let duck = &pets.actors[0];
    assert!(duck.pose.lonely);
    assert!(matches!(duck.mood, Mood::Lonely | Mood::Napping | Mood::Knocking), "{:?}", duck.mood);
    assert!(duck.mood.label(true).contains("backstage") || duck.mood == Mood::Knocking);
    // Sooner or later it knocks on the glass.
    let mut knocked = false;
    run(&mut pets, 7200.0, |pets| {
        knocked |= pets.actors[0].mood == Mood::Knocking && pets.actors[0].bubble.as_deref() == Some("let me out?")
    });
    assert!(knocked);
}

#[test]
fn reduce_motion_keeps_pets_still() {
    let mut pets = Pets::new(8);
    pets.set_stage_size(800.0, 500.0);
    pets.reduce_motion = true;
    pets.configure(&settings(&["duck", "frog"]));
    let starts: Vec<Point> = pets.actors.iter().map(|actor| actor.position).collect();
    quietly(&mut pets, 30.0);
    for (actor, start) in pets.actors.iter().zip(starts) {
        assert_eq!(actor.position, start, "{} stays put with Reduce Motion", actor.id());
    }
}

#[test]
fn the_generator_is_seeded_and_repeatable() {
    // SplitMix64's published first outputs for a seed of zero.
    let mut rng = SplitMix64::new(0);
    assert_eq!([rng.next_u64(), rng.next_u64(), rng.next_u64()], [0xE220_A839_7B1D_CDAF, 0x6E78_9E6A_A1B9_65F4, 0x06C4_5D18_8009_454F]);
    let mut rng = SplitMix64::new(42);
    for _ in 0..1000 {
        let value = rng.range(-3.0, 5.0);
        assert!((-3.0..=5.0).contains(&value));
        assert!(rng.below(7) < 7);
    }
    assert_eq!(rng.below(0), 0);
}

// MARK: What is heard

fn sounds(pets: &mut Pets) -> Vec<Sound> {
    pets.take_cues().into_iter().map(|cue| cue.sound).collect()
}

#[test]
fn a_startle_and_petting_are_heard() {
    let mut pets = stage(11, &["blob"]);
    let centre = Point::new(pets.actors[0].position.x, pets.actors[0].position.y - 22.0);
    pets.pointer = Some(centre);
    quietly(&mut pets, 8.0);
    let heard = sounds(&mut pets);
    assert!(
        heard.len() >= 2 && heard.len() <= 3 && heard.iter().all(|sound| *sound == Sound::Happy),
        "pleased now and then, not every tick: {heard:?}"
    );
    pets.pointer = None;
    quietly(&mut pets, 1.0);
    assert!(pets.click(centre));
    assert_eq!(sounds(&mut pets), [Sound::Startle]);
    assert!(!pets.click(Point::new(centre.x + 30.0, centre.y)), "30 points to its side is past a medium pet's edge");
    assert!(sounds(&mut pets).is_empty());
}

#[test]
fn pets_make_no_sound_on_their_own() {
    let mut pets = Pets::new(7);
    pets.set_stage_size(800.0, 500.0);
    pets.configure(&backstage(&["duck", "octo", "bat", "frog", "snail", "cat"], &["cat"]));
    quietly(&mut pets, 600.0);
    assert!(pets.take_cues().is_empty(), "they chatter, knock and snore in bubbles, silently");
}

#[test]
fn sending_backstage_is_heard_through_the_glass() {
    let mut pets = stage(1, &["duck"]);
    pets.configure(&backstage(&["duck"], &["duck"]));
    let cues = pets.take_cues();
    assert_eq!(cues.len(), 1);
    assert_eq!((cues[0].sound, cues[0].muffled, cues[0].species), (Sound::Pop { up: false }, true, Some("duck")));
    pets.configure(&settings(&["duck"]));
    let cues = pets.take_cues();
    assert_eq!((cues[0].sound, cues[0].muffled), (Sound::Pop { up: true }, false));
}

#[test]
fn calling_everyone_over_is_a_chorus_not_a_noise() {
    let mut pets = stage(9, &["duck", "frog", "octo", "rock"]);
    pets.call_over();
    let cues = pets.take_cues();
    assert_eq!(cues.iter().map(|cue| cue.sound).collect::<Vec<_>>(), [Sound::Chirp; 3], "the rock does not answer");
    let delays: Vec<f64> = cues.iter().map(|cue| cue.delay).collect();
    assert!(delays[0] == 0.0 && delays[0] < delays[1] && delays[1] < delays[2], "one at a time: {delays:?}");
    quietly(&mut pets, 30.0);
    assert!(sounds(&mut pets).contains(&Sound::Cheer), "the crowd is heard cheering");
}

#[test]
fn waking_a_sleeper_is_heard_in_its_own_way_and_a_treat_is_the_rooms() {
    let mut pets = stage(4, &["cat", "duck"]);
    pets.nap("cat");
    pets.nap("duck");
    assert!(pets.take_cues().is_empty(), "going to sleep is silent");
    pets.wake("cat");
    pets.wake("duck");
    assert_eq!(sounds(&mut pets), [Sound::Wake(WakeStyle::Grumpy), Sound::Wake(WakeStyle::Startled)]);

    pets.give_treat();
    let cues = pets.take_cues();
    assert_eq!((cues.len(), cues[0].species, cues[0].sound), (1, None, Sound::TreatDrop));
    let x = pets.treat.unwrap().position.x;
    assert!((cues[0].pan as f64 - (x / 800.0 * 2.0 - 1.0)).abs() < 0.001, "panned to where it landed");
    quietly(&mut pets, 45.0);
    assert!(sounds(&mut pets).contains(&Sound::Nom));
}

#[test]
fn pets_are_panned_to_where_they_stand() {
    let mut pets = stage(2, &["duck"]);
    for (x, pan) in [(40.0, -0.9), (400.0, 0.0), (760.0, 0.9)] {
        pets.actors[0].loc.x = x;
        pets.actors[0].activity = Activity::Idle { until: f64::MAX };
        let on_it = Point::new(x, pets.actors[0].loc.y - 22.0);
        assert!(pets.click(on_it));
        let cue = pets.take_cues()[0];
        assert!((cue.pan - pan).abs() < 0.01, "{x}: {}", cue.pan);
    }
}

#[test]
fn being_heard_changes_nothing() {
    // Two stages with one seed, one of them listened to all along: the same lives.
    let script = |listen: bool| {
        let mut pets = stage(21, &["duck", "frog", "octo", "cat", "shroom"]);
        let mut heard = 0;
        for second in 0..240 {
            match second {
                10 => pets.give_treat(),
                40 => pets.call_over(),
                90 => pets.nap("cat"),
                95 => pets.wake("cat"),
                120 => {
                    let at = Point::new(pets.actors[4].loc.x, pets.actors[4].loc.y - 22.0);
                    pets.click(at);
                }
                _ => {}
            }
            quietly(&mut pets, 1.0);
            if listen {
                heard += pets.take_cues().len();
            }
        }
        (pets.actors.iter().map(|actor| (actor.loc, actor.activity, actor.bubble.clone())).collect::<Vec<_>>(), heard)
    };
    let (listened, heard) = script(true);
    let (silent, _) = script(false);
    assert!(heard > 5);
    assert_eq!(listened, silent);
}

#[test]
fn only_the_pets_body_takes_a_click() {
    let mut pets = stage(3, &["duck", "blob"]);
    pets.actors[0].loc = Point::new(300.0, 494.0);
    pets.actors[1].loc = Point::new(600.0, 494.0);
    let s = 44.0;
    assert_eq!(pets.front_actor_at(Point::new(300.0, 494.0 - s * 0.5)), Some(0), "the middle of the body");
    assert_eq!(pets.front_actor_at(Point::new(300.0 + s * 0.55, 494.0 - s * 0.5)), Some(0), "a little slack for ears and wings");
    assert_eq!(pets.front_actor_at(Point::new(300.0 + s * 0.5, 494.0 - s)), None, "not the empty corner of its canvas");
    assert_eq!(pets.front_actor_at(Point::new(300.0, 494.0 + s * 0.2)), None, "nor what it stands on");
    assert_eq!(pets.front_actor_at(Point::new(450.0, 470.0)), None);
    // Where they overlap, the topmost one; a pet in the air is where it is drawn.
    pets.actors[1].loc = Point::new(310.0, 494.0);
    assert_eq!(pets.front_actor_at(Point::new(305.0, 472.0)), Some(1));
    pets.actors[1].live_pose.lift = 200.0;
    assert_eq!(pets.front_actor_at(Point::new(305.0, 472.0)), Some(0));
    assert_eq!(pets.front_actor_at(Point::new(310.0, 272.0)), Some(1));
    // Backstage is behind the content: a click is never a backstage pet's.
    pets.configure(&backstage(&["duck", "blob"], &["duck", "blob"]));
    assert_eq!(pets.front_actor_at(Point::new(300.0, 472.0)), None);
    assert!(!pets.click(Point::new(300.0, 472.0)));
}
