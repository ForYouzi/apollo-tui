use super::*;
use crate::shared::lease::{self, Holder, LEASE_MS};

#[test]
fn one_of_two_holds_a_lease_and_the_other_takes_over_in_time() {
    let fake = Fake::new();
    let (mut first, mut second) = (Holder::new("detect", "a"), Holder::new("detect", "b"));
    for _ in 0..40 {
        assert!(first.keep(&*fake, &*fake) && first.may_act(&*fake));
        assert!(!second.keep(&*fake, &*fake) && !second.may_act(&*fake));
        fake.sleep_ms(1_000);
    }
    // The first one is gone without a word.
    let gone = fake.now_ms();
    while !second.keep(&*fake, &*fake) {
        fake.sleep_ms(500);
        assert!(fake.now_ms() <= gone + LEASE_MS);
    }
    let document = lease::document("detect");
    assert_eq!(fake.doc(&document).0["epoch"], 2);
    // It was only asleep: it notices before it does something.
    assert!(!first.may_act(&*fake));
    assert!(!first.keep(&*fake, &*fake));
}

#[test]
fn a_lease_that_is_given_back_is_free_at_once() {
    let fake = Fake::new();
    let (mut first, mut second) = (Holder::new("detect", "a"), Holder::new("detect", "b"));
    assert!(first.keep(&*fake, &*fake) && !second.keep(&*fake, &*fake));
    assert!(lease::is_held(&*fake, &*fake, "detect"));
    lease::give_back(&*fake, first.document(), "b");
    assert!(lease::is_held(&*fake, &*fake, "detect"));
    lease::give_back(&*fake, first.document(), "a");
    assert!(!lease::is_held(&*fake, &*fake, "detect"));
    second.look_again();
    assert!(second.keep(&*fake, &*fake));
    first.look_again();
    assert!(!first.keep(&*fake, &*fake), "it has to notice that somebody else has it");
}

#[test]
fn a_holder_with_another_clock_loses_the_lease_when_it_stops_to_renew() {
    let fake = Fake::new();
    let far = fake.now_ms() + 60 * 60 * 1_000;
    fake.put(
        &lease::document("detect"),
        json!({"holder": "a", "epoch": 1, "expires_ms": far}),
    );
    let mut second = Holder::new("detect", "b");
    assert!(!second.keep(&*fake, &*fake));
    fake.sleep_ms(LEASE_MS);
    assert!(second.keep(&*fake, &*fake));
}

/// Core keeps no lease when it begins anew, and counts from the start again.
#[test]
fn a_lease_with_the_same_number_can_be_of_somebody_else() {
    let fake = Fake::new();
    let mut first = Holder::new("windows", "a");
    assert!(first.keep(&*fake, &*fake));
    let version = fake.doc(first.document()).1;
    let (now, other) = (fake.now_ms(), Fake::new());
    other.sleep_ms(now.saturating_sub(other.now_ms()));
    let mut second = Holder::new("windows", "b");
    assert!(second.keep(&*other, &*other));
    assert_eq!(other.doc(second.document()).1, version);
    first.look_again();
    assert!(!first.keep(&*other, &*other));
    assert!(second.keep(&*other, &*other));
}
