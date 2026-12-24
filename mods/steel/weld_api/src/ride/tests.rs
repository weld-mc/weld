use steel_registry::vanilla_blocks as v;
use steel_utils::types::{GameType, InteractionHand, UpdateFlags};

use super::*;
use crate::behavior::InteractionResult;
use crate::entity::{LivingEntity as _, Mob as _};
use crate::mods::weld_api::asking::tests::{Field, field, hook, pig};
use crate::mods::weld_api::events_ii::EntityView;
use crate::mods::weld_api::mobs::tests::mob;

/// Registered with the other test mobs (`mobs`): a steed to steer, a flier with two seats, a cart one only sits in.
fn at(t: &Field, name: &str) -> SharedEntity {
    mob(&t.world, name, 8.5)
}

fn click(on: &SharedEntity, player: &Arc<Player>) -> InteractionResult {
    on.downcast_ref::<ModMobEntity>().unwrap().mob_interact(player, InteractionHand::MainHand)
}

#[test]
fn a_click_gets_on_and_steers_and_sneaking_gets_off_beside_it() {
    let (t, player) = field("weld_ride_click");
    player.set_game_mode(GameType::Survival);
    let steed = at(&t, "test_steed");
    let mob = steed.downcast_ref::<ModMobEntity>().unwrap();
    assert!((mob.max_up_step() - 0.6).abs() < 1e-6);
    assert_eq!(click(&steed, &player), InteractionResult::Success);
    assert_eq!(player.vehicle().map(|v| v.id()), Some(steed.id()));
    assert_eq!(steed.controlling_passenger().map(|p| p.id()), Some(player.id()));
    assert_eq!((mob.max_up_step(), steed.is_flying_vehicle()), (1.0, false));
    // It turns with its rider.
    player.set_rotation((90.0, 20.0));
    mob.tick_ridden(&player, DVec3::ZERO);
    assert_eq!(steed.rotation(), (90.0, 10.0));
    // One place.
    let other = pig(&t, 3.5, 3.5) as SharedEntity;
    ride(&other, &steed);
    assert!(other.vehicle().is_none());

    let me = EntityView::of(player.as_ref());
    assert_eq!(me.riding().map(|e| e.uuid()), Some(steed.uuid().to_string()));
    assert_eq!(EntityView::shared(Arc::clone(&steed)).riders().len(), 1);
    player.set_crouching(true);
    player.stop_riding();
    player.set_crouching(false);
    assert!(player.vehicle().is_none() && (player.position() - steed.position()).abs().max_element() >= 0.9, "clear of it: {:?}", player.position());
    assert!((player.position().y - 65.0).abs() < 1e-6);
}

#[test]
fn who_sneaks_or_finds_it_full_or_young_stays_on_foot() {
    let (t, player) = field("weld_ride_not");
    let steed = at(&t, "test_steed");
    player.set_crouching(true);
    assert_eq!(click(&steed, &player), InteractionResult::Pass);
    player.set_crouching(false);
    let cart = at(&t, "test_cart");
    ride(&(pig(&t, 3.5, 3.5) as SharedEntity), &cart);
    assert_eq!((cart.passengers().len(), click(&cart, &player)), (1, InteractionResult::Pass));
    let young = at(&t, "test_flier");
    young.as_ageable_mob().unwrap().set_age(-100);
    assert_eq!(click(&young, &player), InteractionResult::Pass);
    // Another mod's mob isn't ridden by a click.
    assert_eq!(click(&at(&t, "test_golem"), &player), InteractionResult::Pass);
}

#[test]
fn seats_are_where_the_mod_said_and_a_flier_doesnt_fall() {
    let (t, player) = field("weld_ride_seats");
    crate::mods::weld_api::saved::test_world(&t.world);
    let flier = at(&t, "test_flier");
    let second = pig(&t, 3.5, 3.5) as SharedEntity;
    assert_eq!(click(&flier, &player), InteractionResult::Success);
    hook(&t, |_| EntityView::shared(Arc::clone(&second)).ride(&EntityView::shared(Arc::clone(&flier))));
    assert_eq!(flier.passengers().iter().map(|p| p.id()).collect::<Vec<_>>(), [player.id(), second.id()]);
    let size = flier.dimensions_for_pose(steel_registry::entity_data::EntityPose::Standing);
    let seat = |n: usize| size.attachments.get_clamped(steel_registry::entity_type::EntityAttachment::Passenger, n, 0.0, size);
    assert_eq!((seat(0), seat(1)), (DVec3::new(0.0, 1.5, 0.25), DVec3::new(0.0, 1.5, -0.5)));
    assert!(flier.is_flying_vehicle());
    flier.set_fall_distance(30.0);
    flier.base_tick();
    assert_eq!(flier.fall_distance(), 0.0);

    // Only the first steers, and a cart is steered by nobody.
    hook(&t, |_| EntityView::of(player.as_ref()).stand_up());
    assert!(player.vehicle().is_none() && flier.controlling_passenger().is_none_or(|p| p.as_player().is_none()));
    let cart = at(&t, "test_cart");
    assert_eq!(click(&cart, &player), InteractionResult::Success);
    assert!(cart.controlling_passenger().is_none());
    hook(&t, |_| EntityView::shared(Arc::clone(&second)).stand_up());
    assert!(second.vehicle().is_none());
}

/// With walls around it, who gets off stands where there's room.
#[test]
fn getting_off_finds_room() {
    let (t, player) = field("weld_ride_walls");
    let steed = at(&t, "test_steed");
    let here = steed.block_position();
    // The steed stands on the edge of its block: south, there's a place, and beyond the walls there are more.
    for (dx, dz) in (-1..=1).flat_map(|x| (-1..=1).map(move |z| (x, z))).filter(|p| *p != (0, 0) && *p != (0, 1)) {
        for y in 65..68 {
            t.world.set_block(BlockPos::new(here.x() + dx, y, here.z() + dz), v::STONE.default_state(), UpdateFlags::UPDATE_ALL);
        }
    }
    assert!(gets_on(steed.downcast_ref::<ModMobEntity>().unwrap(), &player));
    get_off(&player, steed.as_ref());
    assert_eq!(player.block_position(), BlockPos::new(here.x(), 65, here.z() + 1));
}

#[test]
fn mistakes_name_the_word() {
    let wrong = |f: fn(&mut RideSpec)| {
        let mut ride = RideSpec::default();
        f(&mut ride);
        check(&ride).unwrap_or_default()
    };
    assert_eq!(check(&RideSpec::default()), None);
    assert!(wrong(|r| r.speed = Some(0.0)).starts_with("rideable: 0"));
    assert!(wrong(|r| r.flies = true).starts_with("flies_ridden"));
    assert!(wrong(|r| r.seats = vec![(1.0, 1.0); 9]).contains("9 seats"));
    assert!(wrong(|r| r.seats = vec![(1.0, f32::NAN)]).starts_with("seat: "));
}
