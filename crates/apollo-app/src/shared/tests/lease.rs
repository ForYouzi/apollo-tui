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

/// The holder renews it all the time, and over a slow line each look would hold up a key.
#[test]
fn what_is_told_of_a_lease_needs_no_look() {
    let fake = Fake::new();
    let (mut first, mut second) = (Holder::new("detect", "a"), Holder::new("detect", "b"));
    assert!(first.keep(&*fake, &*fake) && !second.keep(&*fake, &*fake));
    let looks = Arc::new(AtomicU64::new(0));
    let count = looks.clone();
    fake.on_call(move |_, _| {
        count.fetch_add(1, Ordering::Relaxed);
    });
    let hear = |holder: &mut Holder| {
        let (value, version) = fake.doc(holder.document());
        holder.hear(value, version, &*fake);
    };
    for _ in 0..4 {
        fake.sleep_ms(6_000);
        assert!(first.keep(&*fake, &*fake));
        looks.store(0, Ordering::Relaxed);
        for holder in [&mut first, &mut second] {
            hear(holder);
        }
        assert!(first.keep(&*fake, &*fake) && !second.keep(&*fake, &*fake));
        assert_eq!(looks.load(Ordering::Relaxed), 0);
    }
    lease::give_back(&*fake, first.document(), "a");
    hear(&mut second);
    assert!(second.keep(&*fake, &*fake), "it is free at once");
    hear(&mut first);
    assert!(!first.keep(&*fake, &*fake), "somebody else has it");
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
