//! Здоровье релеев: кто отвечает, кто отказывает, кто тормозит.
//!
//! Оценки общие для всех контактов и хранятся в базе (настройка `relay_health`),
//! чтобы после перезапуска не учиться заново. По ним движок:
//! * отправляет части файлов сначала на лучшие релеи;
//! * чинит пару, если живых релеев меньше двух: добавляет запасной и сообщает
//!   собеседнику, где теперь читает (payload 0x07);
//! * выбирает релеи для новых приглашений.
//!
//! Неудачи считаются, только когда какой-то другой релей в это время отвечает:
//! если пропала сама сеть (или Tor), виноваты не релеи.

use std::collections::HashMap;
use std::time::Duration;

/// Столько неудач подряд — релей «болеет» (не считаем его живым для пары).
const SICK_AFTER: u32 = 3;
/// Столько неудач подряд (и достаточно долго) — релей мёртв для пары.
const DEAD_AFTER: u32 = 5;

#[derive(Clone, Debug, Default, PartialEq)]
struct Stat {
    /// Когда релей последний раз ответил успехом (0 — ни разу).
    ok_at: u64,
    /// С какого момента идут неудачи подряд (0 — последней была удача).
    fail_since: u64,
    /// Неудач подряд: не подключился, не ответил вовремя, отказал.
    fails: u32,
    /// Всего принято и отвергнуто событий (для доли отказов).
    accepted: u32,
    rejected: u32,
    /// Сглаженное время ответа на событие, мс.
    latency_ms: u32,
}

#[derive(Default)]
pub(crate) struct Health {
    relays: HashMap<String, Stat>,
    dirty: bool,
}

impl Health {
    /// Подключение к релею удалось или нет.
    pub fn connected(&mut self, relay: &str, ok: bool, t: u64) {
        if ok {
            self.success(relay, t);
        } else {
            self.failure(relay, t);
        }
    }

    /// Релей принял событие и ответил за `waited`.
    pub fn accepted(&mut self, relay: &str, waited: Duration, t: u64) {
        let s = self.success(relay, t);
        s.accepted = s.accepted.saturating_add(1);
        let ms = waited.as_millis().min(u128::from(u32::MAX)) as u32;
        s.latency_ms = if s.latency_ms == 0 { ms } else { (s.latency_ms / 4) * 3 + ms / 4 };
    }

    /// Релей отказал или не ответил вовремя.
    pub fn rejected(&mut self, relay: &str, t: u64) {
        let s = self.failure(relay, t);
        s.rejected = s.rejected.saturating_add(1);
    }

    fn success(&mut self, relay: &str, t: u64) -> &mut Stat {
        self.dirty = true;
        let s = self.relays.entry(relay.to_string()).or_default();
        s.ok_at = t;
        s.fails = 0;
        s.fail_since = 0;
        s
    }

    fn failure(&mut self, relay: &str, t: u64) -> &mut Stat {
        self.dirty = true;
        let s = self.relays.entry(relay.to_string()).or_default();
        if s.fails == 0 {
            s.fail_since = t;
        }
        s.fails = s.fails.saturating_add(1);
        s
    }

    /// Релей отвечает (или о нём ещё ничего не известно).
    pub fn healthy(&self, relay: &str) -> bool {
        self.relays.get(relay).is_none_or(|s| s.fails < SICK_AFTER)
    }

    /// Релей мёртв: давно и подряд не отвечает. Тот, что ни разу не ответил,
    /// мёртв сразу после [`DEAD_AFTER`] неудач — ждать его дни незачем.
    pub fn dead(&self, relay: &str, t: u64, after: Duration) -> bool {
        self.relays.get(relay).is_some_and(|s| {
            s.fails >= DEAD_AFTER && (s.ok_at == 0 || t.saturating_sub(s.fail_since) >= after.as_secs())
        })
    }

    /// Оценка: чем больше, тем лучше. Неизвестный релей — посередине.
    pub fn score(&self, relay: &str) -> f64 {
        let Some(s) = self.relays.get(relay) else { return 0.5 };
        let mut score = if s.ok_at > 0 { 1.0 } else { 0.4 };
        score -= 0.15 * f64::from(s.fails.min(6));
        // Доля принятых событий (со сглаживанием, чтобы один отказ не обнулял).
        score *= (f64::from(s.accepted) + 1.0) / (f64::from(s.accepted) + f64::from(s.rejected) + 2.0) * 2.0;
        score -= (f64::from(s.latency_ms) / 20_000.0).min(0.5);
        score
    }

    /// Релеи по убыванию оценки (при равенстве — в исходном порядке).
    pub fn rank(&self, relays: &[String]) -> Vec<String> {
        let mut out = relays.to_vec();
        out.sort_by(|a, b| self.score(b).total_cmp(&self.score(a)));
        out
    }

    /// Были изменения после последнего сохранения — и сбрасывает отметку.
    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }

    /// Строки «адрес ok_at fail_since fails accepted rejected latency».
    pub fn encode(&self) -> String {
        let mut lines: Vec<String> = self
            .relays
            .iter()
            .map(|(u, s)| format!("{u} {} {} {} {} {} {}", s.ok_at, s.fail_since, s.fails, s.accepted, s.rejected, s.latency_ms))
            .collect();
        lines.sort();
        lines.join("\n")
    }

    /// Обратное к [`encode`](Self::encode); испорченные строки пропускаются.
    pub fn decode(text: &str) -> Self {
        let mut relays = HashMap::new();
        for line in text.lines() {
            let f: Vec<&str> = line.split(' ').collect();
            let [url, ok_at, fail_since, fails, accepted, rejected, latency] = f[..] else { continue };
            let (Ok(ok_at), Ok(fail_since), Ok(fails), Ok(accepted), Ok(rejected), Ok(latency_ms)) = (
                ok_at.parse(),
                fail_since.parse(),
                fails.parse(),
                accepted.parse(),
                rejected.parse(),
                latency.parse(),
            ) else {
                continue;
            };
            relays.insert(url.to_string(), Stat { ok_at, fail_since, fails, accepted, rejected, latency_ms });
        }
        Self { relays, dirty: false }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: u64 = 24 * 60 * 60;
    const AFTER: Duration = Duration::from_secs(3 * DAY);

    #[test]
    fn unknown_is_healthy_and_in_the_middle() {
        let h = Health::default();
        assert!(h.healthy("wss://x"));
        assert!(!h.dead("wss://x", 0, AFTER));
        assert_eq!(h.score("wss://x"), 0.5);
    }

    #[test]
    fn good_relay_beats_slow_and_rejecting_ones() {
        let mut h = Health::default();
        for _ in 0..10 {
            h.accepted("wss://fast", Duration::from_millis(400), 100);
            h.accepted("wss://slow", Duration::from_secs(9), 100);
        }
        h.accepted("wss://picky", Duration::from_millis(400), 100);
        for _ in 0..3 {
            h.rejected("wss://picky", 100);
        }
        let ranked = h.rank(&["wss://picky".into(), "wss://slow".into(), "wss://fast".into(), "wss://new".into()]);
        assert_eq!(ranked[0], "wss://fast");
        assert_eq!(ranked.last().unwrap(), "wss://picky");
    }

    #[test]
    fn known_relay_dies_only_after_days_of_failures() {
        let mut h = Health::default();
        // Время 0 значит «ни разу», поэтому первая удача — в момент 1.
        h.connected("wss://r", true, 1);
        for i in 0..DEAD_AFTER {
            h.connected("wss://r", false, DAY + u64::from(i));
        }
        assert!(!h.healthy("wss://r"));
        assert!(!h.dead("wss://r", 2 * DAY, AFTER), "известный релей ждём три дня");
        assert!(h.dead("wss://r", 4 * DAY + 1, AFTER));
        h.connected("wss://r", true, 4 * DAY + 2);
        assert!(h.healthy("wss://r") && !h.dead("wss://r", 4 * DAY + 2, AFTER), "ответил — снова жив");
    }

    #[test]
    fn never_answered_relay_dies_quickly() {
        let mut h = Health::default();
        for _ in 0..DEAD_AFTER {
            h.rejected("wss://never", 10);
        }
        assert!(h.dead("wss://never", 10, AFTER));
    }

    #[test]
    fn survives_save_and_load() {
        let mut h = Health::default();
        h.accepted("wss://a", Duration::from_millis(700), 5);
        h.connected("wss://b", false, 7);
        assert!(h.take_dirty());
        assert!(!h.take_dirty());
        let back = Health::decode(&(h.encode() + "\nмусор\n"));
        assert_eq!(back.relays, h.relays);
    }
}
