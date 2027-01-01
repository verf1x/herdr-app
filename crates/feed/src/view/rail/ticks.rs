// Adapted from KirillSachkov/herdr-kit@fceaae27b3f0d7435d512a1f23f1cd91d58eeb40
// (prompts.js, rail.js and chat/outline.rs, MIT, see licenses/herdr-kit-MIT.txt).
//! The far ends and the reader have a mark even when the thread has thousands
//! of prompts. While scrolling the active mark stays under the mouse.

use talk::Phrase;

pub(super) fn ticks(n: usize, high: f32, active: usize, slot: Option<usize>) -> Vec<Option<usize>> {
    let count = n.min(((high * 0.7 / 11.) as usize).clamp(3, 20));
    if count == n {
        return (0..n).map(Some).collect();
    }
    if let Some(slot) = slot {
        return (0..count)
            .map(|i| (active + i).checked_sub(slot).filter(|x| *x < n))
            .collect();
    }
    let step = (n - 1) as f64 / (count - 1) as f64;
    let mut list: Vec<_> = (0..count)
        .map(|i| Some((step * i as f64).round() as usize))
        .collect();
    if active > 0 && active < n - 1 {
        let at = ((active as f64 / step).round() as usize).clamp(1, count - 2);
        list[at] = Some(active);
    }
    list
}

pub(super) fn arc(slot: usize, count: usize) -> (f32, f32) {
    let (i, n) = (slot as f32, count as f32);
    let angle = 1.06_f32;
    let scale = |j: f32| angle * (2. * j / n - 1.);
    let y = |j| n * 5.5 * (1. + scale(j).sin() / angle.sin());
    (y(i + 1.) - y(i), scale(i + 0.5).cos())
}

pub(super) fn snippet(text: &str, phrase: Option<&Phrase>, width: usize) -> String {
    if let Some(found) = phrase.and_then(|q| q.find(text, 0)) {
        let before = &text[..found.start];
        if before.chars().count() >= width / 2
            && let Some((at, _)) = before.char_indices().rev().nth(width.saturating_sub(3) / 3)
        {
            return format!("…{}", &text[at..]);
        }
    }
    text.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn both_ends_and_the_active_item_keep_a_mark() {
        for n in [0, 1, 2, 3, 7, 17, 20, 21, 30, 300, 5000] {
            for active in 0..n {
                let shown = ticks(n, 800., active, None);
                assert_eq!(shown.len(), n.min(20));
                assert_eq!(shown.first(), Some(&Some(0)));
                assert_eq!(shown.last(), Some(&Some(n - 1)));
                assert!(shown.contains(&Some(active)));
                assert!(shown.windows(2).all(|pair| pair[0] < pair[1]));
                let high: f32 = (0..shown.len()).map(|i| arc(i, shown.len()).0).sum();
                assert!((high - 11. * shown.len() as f32).abs() < 0.01);
            }
        }
        assert_eq!(ticks(300, 100., 8, None).len(), 6);
        assert_eq!(ticks(300, 800., 116, Some(5))[4], Some(115));
        assert_eq!(ticks(300, 800., 0, Some(5))[4], None);
        assert_eq!(ticks(300, 800., 299, Some(5))[6], None);
    }

    #[test]
    fn a_late_match_remains_visible_without_cutting_a_unicode_scalar() {
        let mut text = "🍎".repeat(90);
        text += " Cart";
        assert_eq!(
            snippet(&text, Phrase::new("CART").as_ref(), 40),
            format!("…{} Cart", "🍎".repeat(12))
        );
        assert_eq!(snippet(&text, None, 40), text);
        assert_eq!(
            snippet("🍎 Cart", Phrase::new(" Cart ").as_ref(), 40),
            "🍎 Cart"
        );
    }
}
