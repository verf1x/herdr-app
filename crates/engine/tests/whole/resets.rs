//! Codex credits, confirmed in the desktop and redeemed by the engine.

use super::*;
use serde_json::Value;
use std::fs;

const REFRESH: &str = "300,600000,600000,0";

fn plan(name: &str, count: u32, used: u32) -> Value {
    json!({
        "accountId": name,
        "rateLimits": {"primary": {"usedPercent": used, "windowDurationMins": 10080}},
        "rateLimitResetCredits": {"availableCount": count, "credits": null},
    })
}

fn legacy(ids: &[&str], used: u32) -> Value {
    let mut data = plan("shop", ids.len() as u32, used);
    data["accountId"] = Value::Null;
    let rows: Vec<_> = ids
        .iter()
        .map(|id| json!({"id":id,"status":"available"}))
        .collect();
    data["rateLimitResetCredits"]["credits"] = Value::Array(rows);
    data
}

fn account(rig: &Rig, plan: Value) {
    fs::write(rig.root.join("agent/reset-plan"), plan.to_string()).unwrap();
}

fn codex(view: &View) -> Plan {
    let seen = view.till("Codex limits", |s| {
        !s.asks_plans && s.plans.iter().any(|(agent, _)| agent == "codex")
    });
    seen.plans
        .into_iter()
        .find(|(agent, _)| agent == "codex")
        .unwrap()
        .1
}

fn read(view: &mut View) -> Plan {
    assert_eq!(view.ask(Request::Plans), None);
    codex(view)
}

fn offer(plan: &Plan) -> [u8; 16] {
    plan.resets.unwrap().offer.expect("one confirmation")
}

fn attempts(rig: &Rig) -> Vec<String> {
    fs::read_to_string(rig.root.join("agent/attempts"))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

#[test]
fn a_confirmation_cannot_follow_a_changed_account_credit_window_or_launch_profile() {
    use ::client::agent_profile::Profile;
    let rig = Rig::new("reset-stale", REFRESH);
    let mut view = rig.view();
    let mut guest = View::connection(&rig.socket());
    let with_id = |id: &str| {
        let mut plan = plan("shop", 1, 72);
        plan["rateLimitResetCredits"]["credits"] = json!([{"id":id,"status":"available"}]);
        plan
    };
    let initial = plan("shop", 1, 72);
    for (before, changed) in [
        (initial.clone(), plan("site", 1, 72)),
        (initial.clone(), plan("shop", 1, 65)),
        (initial, plan("shop", 2, 72)),
        (with_id("first"), with_id("different")),
    ] {
        account(&rig, before);
        let offer = offer(&read(&mut view));
        assert_eq!(
            guest.ask(Request::UseReset { offer }),
            Some(Refusal::Unknown)
        );
        account(&rig, changed);
        assert_eq!(view.ask(Request::UseReset { offer }), None);
        let stale = codex(&view).resets.unwrap();
        assert_eq!((stale.state, stale.offer), (ResetState::Changed, None));
        assert!(attempts(&rig).is_empty());
    }
    // Saving is separate from announcing the change to this engine.
    account(&rig, plan("shop", 1, 72));
    let old = offer(&read(&mut view));
    let profile = Profile::from_fields("", "", "", "mini").unwrap();
    profile
        .save(rig.home().path(), "codex", &Profile::default())
        .unwrap();
    assert_eq!(view.ask(Request::UseReset { offer: old }), None);
    assert_eq!(codex(&view).resets.unwrap().state, ResetState::Changed);
    assert!(attempts(&rig).is_empty());
    assert_eq!(view.ask(Request::Agents), None);
    let next = offer(&read(&mut view));
    assert_ne!(next, old);
    Profile::default()
        .save(rig.home().path(), "codex", &profile)
        .unwrap();
    assert_eq!(view.ask(Request::Agents), None);
    assert_eq!(
        view.ask(Request::UseReset { offer: next }),
        Some(Refusal::Over)
    );
    assert!(codex(&view).resets.unwrap().offer.is_none());
    assert!(attempts(&rig).is_empty());
}

#[test]
fn a_count_without_account_or_available_credit_identity_is_read_only() {
    let rig = Rig::new("reset-identity", REFRESH);
    let mut view = rig.view();
    account(&rig, plan("shop", 2, 72));
    let previous = offer(&read(&mut view));
    for credits in [
        Value::Null,
        json!([{"status":"available"}]),
        json!([{"status":"redeemed","id":"used"}]),
    ] {
        let mut anonymous = plan("site", 2, 72);
        anonymous["accountId"] = Value::Null;
        anonymous["rateLimitResetCredits"]["credits"] = credits;
        account(&rig, anonymous);
        let told = read(&mut view);
        assert_eq!(told.left(), Some(28));
        let summary = told.resets.unwrap();
        assert_eq!(summary.count, 2);
        assert!(summary.offer.is_none());
        assert_eq!(summary.state, ResetState::Unverified);
        assert_eq!(
            view.ask(Request::UseReset { offer: previous }),
            Some(Refusal::Over)
        );
        assert!(attempts(&rig).is_empty());
    }
}

#[test]
fn codex_reports_available_resets_and_the_earliest_expiry_without_exposing_ids() {
    let rig = Rig::new("reset-summary", REFRESH);
    let mut shop = plan("shop-account", 3, 72);
    shop["rateLimitResetCredits"]["credits"] = json!([
        {"id":"shop-credit-1", "status":"available", "expiresAt":4_800_000_000_u64},
        {"id":"shop-credit-2", "status":"redeemed", "expiresAt":3},
        {"id":"shop-credit-3", "status":"available", "expiresAt":4_700_000_000_u64},
        {"id":"shop-credit-4", "status":"available", "expiresAt":null}
    ]);
    account(&rig, shop);
    let mut view = rig.view();
    let told = read(&mut view);
    assert_eq!(told.left(), Some(28));
    let resets = told.resets.expect("Codex reported reset credits");
    assert_eq!((resets.count, resets.until), (3, Some(4_700_000_000_000)));
    assert_eq!(resets.state, ResetState::Ready);
    assert!(resets.offer.is_some());
    assert!(!serde_json::to_string(&told).unwrap().contains("shop-"));
    account(&rig, plan("shop-account", 0, 72));
    assert_eq!(read(&mut view).resets, Some(Resets::default()));
}

#[test]
fn cached_expired_or_invalid_limits_are_never_confirmation_authority() {
    let rig = Rig::new("reset-expired", REFRESH);
    let mut view = rig.view();
    let shop = plan("shop", 1, 72);
    account(&rig, shop.clone());
    let old = offer(&read(&mut view));
    fs::write(rig.root.join("agent/logged-out"), "").unwrap();
    let stale = read(&mut view);
    assert!(stale.error.is_some());
    assert_eq!(
        (stale.left(), stale.resets.unwrap().offer),
        (Some(28), None)
    );
    assert_eq!(
        view.ask(Request::UseReset { offer: old }),
        Some(Refusal::Over)
    );
    fs::remove_file(rig.root.join("agent/logged-out")).unwrap();
    for when in [1, i64::MAX] {
        let mut expired = shop.clone();
        expired["rateLimitResetCredits"]["credits"] =
            json!([{"id":"shop-credit","status":"available","expiresAt":when}]);
        account(&rig, expired);
        assert!(read(&mut view).resets.unwrap().offer.is_none());
    }
    let mut expired = shop.clone();
    expired["rateLimits"]["primary"]["resetsAt"] = 1.into();
    account(&rig, expired);
    assert!(read(&mut view).resets.unwrap().offer.is_none());
    let mut invalid = shop;
    invalid["rateLimitResetCredits"]["availableCount"] = i64::MAX.into();
    account(&rig, invalid);
    assert!(read(&mut view).resets.is_none());
    assert!(attempts(&rig).is_empty());
}

#[test]
fn only_one_of_two_windows_can_confirm_a_reset_and_both_see_the_new_limits() {
    let rig = Rig::new("reset-once", REFRESH);
    account(&rig, plan("shop", 2, 72));
    let gate = rig.root.join("agent/hold-reset");
    fs::write(&gate, "").unwrap();
    let (mut first, mut other) = (rig.view(), rig.view());
    let one = offer(&read(&mut first));
    let two = offer(&codex(&other));
    assert_ne!(one, two);
    assert_eq!(
        other.ask(Request::UseReset { offer: one }),
        Some(Refusal::Over)
    );
    assert!(attempts(&rig).is_empty());
    assert_eq!(first.ask(Request::UseReset { offer: one }), None);
    for window in [&first, &other] {
        let busy = window.till("reset running", |s| s.asks_plans);
        let reset = busy.plans[1].1.resets.unwrap();
        assert_eq!((reset.state, reset.offer), (ResetState::Running, None));
    }
    assert_eq!(
        other.ask(Request::UseReset { offer: two }),
        Some(Refusal::Over)
    );
    assert_eq!(first.ask(Request::Plans), None);
    assert!(first.now().asks_plans);
    let mut updater = View::connection(&rig.socket());
    let update = Transition {
        next: Some(VERSION),
        idle: false,
    };
    assert_eq!(
        updater.ask(Request::Maintenance {
            transition: Some(update)
        }),
        None
    );
    let status = &updater.now().maintenance[0];
    assert!(status.preparing && !status.leaving);
    fs::remove_file(gate).unwrap();
    let fresh = codex(&first);
    assert_eq!(fresh.left(), Some(100));
    let resets = fresh.resets.unwrap();
    assert_eq!((resets.count, resets.state), (1, ResetState::Reset));
    assert_eq!(codex(&other).left(), Some(100));
    assert_eq!(
        first.ask(Request::UseReset { offer: one }),
        Some(Refusal::Over)
    );
    assert_eq!(attempts(&rig).len(), 1);
}

#[test]
fn a_redemption_waits_for_current_limits_and_an_old_count_cannot_offer_another_credit() {
    let rig = Rig::new("reset-readback", REFRESH);
    let mut view = rig.view();
    fs::write(rig.root.join("agent/late-limits"), "").unwrap();
    account(&rig, plan("shop", 3, 72));
    let first = offer(&read(&mut view));
    assert_eq!(view.ask(Request::UseReset { offer: first }), None);
    let settled = codex(&view);
    assert_eq!(
        (settled.left(), settled.resets.unwrap().count),
        (Some(100), 2)
    );
    fs::write(rig.root.join("agent/never-current"), "").unwrap();
    account(&rig, plan("shop", 2, 60));
    let second = offer(&read(&mut view));
    assert_eq!(view.ask(Request::UseReset { offer: second }), None);
    let stale = codex(&view).resets.unwrap();
    assert_eq!((stale.state, stale.offer), (ResetState::Reset, None));
    assert_eq!(attempts(&rig).len(), 2);
    assert_eq!(read(&mut view).resets.unwrap().count, 1);
    fs::remove_file(rig.root.join("agent/never-current")).unwrap();
    fs::write(rig.root.join("agent/late-percent"), "").unwrap();
    account(&rig, plan("shop", 1, 60));
    let third = offer(&read(&mut view));
    assert_eq!(view.ask(Request::UseReset { offer: third }), None);
    let settled = codex(&view);
    assert_eq!(
        (settled.left(), settled.resets.unwrap().count),
        (Some(100), 0)
    );
    assert_eq!(attempts(&rig).len(), 3);
}

#[test]
fn a_full_limit_or_no_remaining_credit_never_redeems_one() {
    let rig = Rig::new("reset-full", REFRESH);
    let mut view = rig.view();
    account(&rig, plan("shop", 1, 0));
    let first = offer(&read(&mut view));
    assert_eq!(view.ask(Request::UseReset { offer: first }), None);
    let kept = codex(&view).resets.unwrap();
    assert_eq!((kept.state, kept.count), (ResetState::NothingToReset, 1));
    account(&rig, plan("shop", 1, 50));
    fs::write(rig.root.join("agent/spent-elsewhere"), "").unwrap();
    fs::write(rig.root.join("agent/late-limits"), "").unwrap();
    let second = offer(&read(&mut view));
    assert_eq!(view.ask(Request::UseReset { offer: second }), None);
    let empty = codex(&view).resets.unwrap();
    assert_eq!((empty.state, empty.offer), (ResetState::NoCredit, None));
    assert_eq!(read(&mut view).resets.unwrap().count, 0);
    assert!(!rig.root.join("agent/redeemed").exists());
}

#[test]
fn a_lost_reset_reply_can_only_be_retried_by_hand_on_the_same_account_after_restart() {
    let mut rig = Rig::new("reset-retry", REFRESH);
    account(&rig, plan("shop", 1, 72));
    fs::write(rig.root.join("agent/lose-reset-reply"), "").unwrap();
    let mut view = rig.view();
    let original = offer(&read(&mut view));
    assert_eq!(view.ask(Request::UseReset { offer: original }), None);
    let unknown = codex(&view);
    let reset = unknown.resets.unwrap();
    assert_eq!((reset.state, reset.count), (ResetState::Unknown, 0));
    let old_retry = offer(&unknown);
    assert_ne!(old_retry, original);
    assert_eq!(attempts(&rig).len(), 1);
    rig.crash();
    rig.again();
    let mut view = rig.view();
    let cached = codex(&view).resets.unwrap();
    assert_eq!((cached.state, cached.offer), (ResetState::Unknown, None));
    assert_eq!(
        view.ask(Request::UseReset { offer: old_retry }),
        Some(Refusal::Over)
    );
    account(&rig, plan("site", 2, 72));
    let changed = read(&mut view).resets.unwrap();
    assert_eq!((changed.state, changed.offer), (ResetState::Changed, None));
    account(&rig, plan("shop", 0, 0));
    let fresh = read(&mut view);
    assert_eq!(fresh.resets.unwrap().state, ResetState::Unknown);
    assert_eq!(attempts(&rig).len(), 1);
    assert_eq!(
        view.ask(Request::UseReset {
            offer: offer(&fresh)
        }),
        None
    );
    let done = codex(&view).resets.unwrap();
    assert_eq!(
        (done.state, done.count, done.offer),
        (ResetState::AlreadyRedeemed, 0, None)
    );
    let keys = attempts(&rig);
    assert_eq!(keys.len(), 2);
    assert_eq!(keys[0], keys[1]);
    assert_ne!(
        uuid::Uuid::parse_str(&keys[0]).unwrap().into_bytes(),
        original
    );
}

#[test]
fn a_retry_that_finds_another_account_at_confirmation_reports_changed_without_a_write() {
    let rig = Rig::new("reset-switched-retry", REFRESH);
    account(&rig, plan("shop", 1, 72));
    fs::write(rig.root.join("agent/lose-reset-reply"), "").unwrap();
    let mut view = rig.view();
    let first = offer(&read(&mut view));
    assert_eq!(view.ask(Request::UseReset { offer: first }), None);
    let retry = offer(&codex(&view));
    account(&rig, plan("site", 1, 72));
    assert_eq!(view.ask(Request::UseReset { offer: retry }), None);
    let changed = codex(&view).resets.unwrap();
    assert_eq!((changed.state, changed.offer), (ResetState::Changed, None));
    assert_eq!(attempts(&rig).len(), 1);
}

#[test]
fn losing_the_server_after_a_reset_only_repeats_a_read_until_another_confirmation() {
    let rig = Rig::new("reset-disconnect", REFRESH);
    account(&rig, plan("shop", 2, 72));
    fs::write(rig.root.join("agent/exit-after-reset"), "").unwrap();
    let mut view = rig.view();
    let original = offer(&read(&mut view));
    assert_eq!(view.ask(Request::UseReset { offer: original }), None);
    let unknown = codex(&view);
    let reset = unknown.resets.unwrap();
    assert_eq!((reset.state, reset.count), (ResetState::Unknown, 1));
    assert_eq!(unknown.left(), Some(100));
    assert_eq!(attempts(&rig).len(), 1);
    assert_eq!(
        view.ask(Request::UseReset {
            offer: offer(&unknown)
        }),
        None
    );
    let done = codex(&view).resets.unwrap();
    assert_eq!((done.state, done.count), (ResetState::AlreadyRedeemed, 1));
    let keys = attempts(&rig);
    assert_eq!(keys.len(), 2);
    assert_eq!(keys[0], keys[1]);
}

#[test]
fn losing_the_last_credit_reply_without_an_account_id_stays_unknown_and_cannot_retry() {
    let mut rig = Rig::new("reset-last", REFRESH);
    account(&rig, legacy(&["shop-last"], 72));
    fs::write(rig.root.join("agent/lose-reset-reply"), "").unwrap();
    let mut view = rig.view();
    let original = offer(&read(&mut view));
    assert_eq!(view.ask(Request::UseReset { offer: original }), None);
    let unknown = codex(&view).resets.unwrap();
    assert_eq!(
        (unknown.count, unknown.state, unknown.offer),
        (0, ResetState::Unknown, None)
    );
    assert_eq!(
        view.ask(Request::UseReset { offer: original }),
        Some(Refusal::Over)
    );
    rig.crash();
    rig.again();
    let mut view = rig.view();
    for plan in [codex(&view), read(&mut view)] {
        let reset = plan.resets.unwrap();
        assert_eq!((reset.state, reset.offer), (ResetState::Unknown, None));
    }
    assert_eq!(attempts(&rig).len(), 1);
}

#[test]
fn a_crash_before_the_reset_reply_reuses_the_key_only_with_the_remaining_credits() {
    let mut rig = Rig::new("reset-crash", REFRESH);
    account(&rig, legacy(&["shop-first", "shop-last"], 72));
    let gate = rig.root.join("agent/hold-reset");
    fs::write(&gate, "").unwrap();
    let mut view = rig.view();
    let original = offer(&read(&mut view));
    assert_eq!(view.ask(Request::UseReset { offer: original }), None);
    until("charged but no reply", || {
        fs::read_to_string(rig.root.join("agent/redeemed")).is_ok_and(|s| !s.is_empty())
    });
    rig.crash();
    fs::remove_file(gate).unwrap();
    rig.again();
    let mut view = rig.view();
    let cached = codex(&view).resets.unwrap();
    assert_eq!((cached.state, cached.offer), (ResetState::Unknown, None));
    account(&rig, legacy(&["site-credit"], 0));
    let foreign = read(&mut view).resets.unwrap();
    assert_eq!((foreign.state, foreign.offer), (ResetState::Changed, None));
    account(&rig, legacy(&[], 0));
    let unknown = read(&mut view).resets.unwrap();
    assert_eq!((unknown.state, unknown.offer), (ResetState::Unknown, None));
    account(&rig, legacy(&["shop-last"], 0));
    let fresh = read(&mut view);
    assert_eq!(fresh.resets.unwrap().state, ResetState::Unknown);
    assert_eq!(attempts(&rig).len(), 1);
    assert_eq!(
        view.ask(Request::UseReset {
            offer: offer(&fresh)
        }),
        None
    );
    let confirmed = codex(&view).resets.unwrap();
    assert_eq!(
        (confirmed.state, confirmed.count),
        (ResetState::AlreadyRedeemed, 1)
    );
    let keys = attempts(&rig);
    assert_eq!(keys.len(), 2);
    assert_eq!(keys[0], keys[1]);
}
