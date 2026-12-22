// rustc --edition=2024 --test design-lab/tests/pacer_test.rs -o "$DEVTMP/.../pacer_test"
include!("../pacer.rs");

use std::time::{Duration, Instant};

#[test]
fn high_refresh_does_not_round_down_to_an_integer_divisor() {
    for hz in [60, 90, 120, 144, 165, 240, 360] {
        let start = Instant::now();
        let mut pacer = LabPacer::default();
        let mut at = start;
        let mut frames = 0;
        while at < start + Duration::from_secs(10) {
            if !pacer.grant(at) {
                at = pacer.deferred.unwrap();
                if at >= start + Duration::from_secs(10) {
                    break;
                }
                assert!(pacer.grant(at));
            }
            assert!(pacer.deferred.is_none());
            frames += 1;
            pacer.presented(at);
            let next = ((at - start).as_nanos() * hz / 1_000_000_000) + 1;
            at = start + Duration::from_nanos((next * 1_000_000_000).div_ceil(hz) as u64);
        }
        assert_eq!(frames, 10 * hz.min(120), "{hz} Hz");
    }
}

#[test]
fn repeated_input_cannot_advance_or_postpone_a_grant() {
    let mut pacer = LabPacer::default();
    let start = Instant::now();
    let due = start + LabPacer::PERIOD;
    pacer.presented(start);
    for n in 1..=83 {
        assert!(!pacer.grant(start + Duration::from_micros(n * 100)));
        assert_eq!(pacer.deferred, Some(due));
    }
    assert!(pacer.grant(due));
    assert_eq!(pacer.deferred, None);
}

#[test]
fn jitter_does_not_drift_and_stalls_do_not_build_up_credit() {
    let start = Instant::now();
    let mut pacer = LabPacer::default();
    pacer.presented(start);
    for n in 1..=1200 {
        let slot = start + n * LabPacer::PERIOD;
        let now = slot + Duration::from_micros((n * 71 % 700) as u64);
        assert!(pacer.grant(now));
        assert_eq!(pacer.sample(now), slot);
        pacer.presented(now);
    }
    let later = start + Duration::from_secs(20);
    assert!(pacer.grant(later));
    assert_eq!(pacer.sample(later), later);
    pacer.presented(later);
    assert!(!pacer.grant(later + Duration::from_millis(8)));
}

#[test]
fn variable_render_cost_does_not_shift_the_grid() {
    let start = Instant::now();
    let mut pacer = LabPacer::default();
    for i in 0..100 {
        let slot = start + LabPacer::PERIOD * i;
        let grant = if i % 2 == 0 {
            slot
        } else {
            slot + Duration::from_millis(5)
        };
        assert!(pacer.grant(grant));
        pacer.presented(grant + Duration::from_millis(4));
        assert_eq!(pacer.next, Some(slot + LabPacer::PERIOD));
    }
}

#[test]
fn missed_deadline_pays_no_extra_period() {
    let mut pacer = LabPacer::default();
    let start = Instant::now();
    assert!(pacer.grant(start));
    let finish = start + Duration::from_millis(12);
    pacer.presented(finish);
    assert!(pacer.grant(finish));
    pacer.presented(finish + Duration::from_millis(2));
    assert!(!pacer.grant(finish + Duration::from_millis(3)));
    assert_eq!(pacer.deferred, Some(finish + LabPacer::PERIOD));
}

#[test]
fn only_one_late_callback_is_bridged_until_the_display_wakes() {
    let mut pacer = LabPacer::default();
    let now = Instant::now();
    pacer.on_redraw();
    assert!(pacer.grant(now));
    pacer.presented(now);
    pacer.bridge(Duration::from_millis(16));
    assert!(pacer.deferred.is_none());
    pacer.bridge(LabPacer::PERIOD);
    let next = now + LabPacer::PERIOD;
    assert_eq!(pacer.deferred, Some(next));
    pacer.synthetic = true;
    pacer.on_redraw();
    assert!(pacer.grant(next));
    pacer.synthetic = false;
    pacer.presented(next);
    pacer.bridge(LabPacer::PERIOD);
    assert!(pacer.deferred.is_none());
    pacer.on_redraw();
    assert!(!pacer.grant(next + Duration::from_millis(2)));
    assert_eq!(pacer.deferred, Some(next + LabPacer::PERIOD));
}

#[test]
fn warning_checks_coalesce_without_starving_the_final_layout_or_inspector() {
    let mut p = LabPacer::default();
    let start = Instant::now();
    assert!(p.check_layout(start, false));
    for i in 1..=14 {
        assert!(!p.check_layout(start + i * LabPacer::PERIOD, false));
        assert_eq!(p.check_due, Some(start + Duration::from_millis(125)));
    }
    assert!(p.check_layout(p.check_due.unwrap(), false));
    assert!(p.check_due.is_none());
    assert!(p.check_layout(start + Duration::from_millis(127), true));
}
