//! Session state machine (pure: no I/O, driven by `tick`).
//!
//! - A game's session is confirmed once its processes have been running for
//!   `confirm_ms` (filters launcher blips and quick crashes); `started_at` is
//!   still the first time it was seen.
//! - While running, the primary process is the game process using the most
//!   memory: a launcher stub (Game.exe -> Game-Win64-Shipping.exe) hands over
//!   to the real game as soon as that one grows bigger.
//! - Processes left behind when the session hands over to a bigger one (the
//!   launcher and its helpers) no longer keep the session going on their own:
//!   once the game process is gone, the session ends even if they linger
//!   (Red Dead Redemption's Rockstar launcher kept `SocialClubHelper.exe`
//!   running after the game quit). A game that restarts itself starts new
//!   processes, which count.
//! - When every process has gone, the session waits `grace_ms` before ending,
//!   so a game that restarts itself (shader compile, settings change) stays one
//!   session. It ends at the last time a process was seen.

use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone)]
pub struct Observation {
    pub game_id: i64,
    pub pid: u32,
    pub exe: String,
    pub working_set: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Started { game_id: i64, started_at: i64, pid: u32, exe: String },
    PrimaryChanged { game_id: i64, pid: u32, exe: String },
    Ended { game_id: i64, ended_at: i64 },
}

#[derive(Debug, Clone)]
struct Active {
    first_seen: i64,
    last_seen: i64,
    confirmed: bool,
    primary_pid: u32,
    primary_exe: String,
    /// Processes left behind at a hand-over to a bigger process.
    behind: HashSet<u32>,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveGame {
    pub game_id: i64,
    pub started_at: i64,
    pub pid: u32,
    pub exe: String,
    pub confirmed: bool,
    pub waiting_to_end: bool,
}

pub struct Tracker {
    confirm_ms: i64,
    grace_ms: i64,
    active: HashMap<i64, Active>,
}

impl Tracker {
    pub fn new(confirm_ms: i64, grace_ms: i64) -> Self {
        Tracker { confirm_ms, grace_ms, active: HashMap::new() }
    }

    pub fn tick(&mut self, now: i64, observations: &[Observation]) -> Vec<Event> {
        let mut events = Vec::new();
        let mut by_game: HashMap<i64, Vec<&Observation>> = HashMap::new();
        for obs in observations {
            by_game.entry(obs.game_id).or_default().push(obs);
        }

        let mut seen: HashSet<i64> = HashSet::new();
        for (game_id, procs) in &by_game {
            let entry = self.active.entry(*game_id).or_insert_with(|| {
                let biggest = procs.iter().max_by_key(|o| o.working_set).expect("non-empty");
                Active {
                    first_seen: now,
                    last_seen: now,
                    confirmed: false,
                    primary_pid: biggest.pid,
                    primary_exe: biggest.exe.clone(),
                    behind: HashSet::new(),
                }
            });
            let procs: Vec<&Observation> = procs.iter().copied().filter(|o| !entry.behind.contains(&o.pid)).collect();
            // Only processes left behind: the game counts as gone.
            let Some(biggest) = procs.iter().copied().max_by_key(|o| o.working_set) else { continue };
            seen.insert(*game_id);
            entry.last_seen = now;

            let current = procs.iter().find(|o| o.pid == entry.primary_pid);
            let switch = match current {
                None => true,
                // Hysteresis: only hand over to a clearly bigger process.
                Some(cur) => biggest.pid != cur.pid && biggest.working_set > cur.working_set.saturating_mul(3) / 2,
            };
            if switch {
                if current.is_some() {
                    // A hand-over: the rest stay behind (the old primary among them).
                    entry.behind.extend(procs.iter().map(|o| o.pid).filter(|pid| *pid != biggest.pid));
                }
                entry.primary_pid = biggest.pid;
                entry.primary_exe = biggest.exe.clone();
                if entry.confirmed {
                    events.push(Event::PrimaryChanged {
                        game_id: *game_id,
                        pid: biggest.pid,
                        exe: biggest.exe.clone(),
                    });
                }
            }

            if !entry.confirmed && now - entry.first_seen >= self.confirm_ms {
                entry.confirmed = true;
                events.push(Event::Started {
                    game_id: *game_id,
                    started_at: entry.first_seen,
                    pid: entry.primary_pid,
                    exe: entry.primary_exe.clone(),
                });
            }
        }

        let gone: Vec<i64> = self
            .active
            .iter()
            .filter(|(id, a)| !seen.contains(id) && now - a.last_seen >= self.grace_ms)
            .map(|(id, _)| *id)
            .collect();
        for game_id in gone {
            let a = self.active.remove(&game_id).expect("present");
            if a.confirmed {
                events.push(Event::Ended { game_id, ended_at: a.last_seen });
            }
        }
        events
    }

    /// Ends every confirmed session now (app shutting down).
    pub fn finish_all(&mut self) -> Vec<Event> {
        self.active
            .drain()
            .filter(|(_, a)| a.confirmed)
            .map(|(game_id, a)| Event::Ended { game_id, ended_at: a.last_seen })
            .collect()
    }

    pub fn live(&self, now: i64) -> Vec<LiveGame> {
        let mut list: Vec<LiveGame> = self
            .active
            .iter()
            .map(|(id, a)| LiveGame {
                game_id: *id,
                started_at: a.first_seen,
                pid: a.primary_pid,
                exe: a.primary_exe.clone(),
                confirmed: a.confirmed,
                waiting_to_end: a.last_seen < now,
            })
            .collect();
        list.sort_by_key(|g| g.started_at);
        list
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obs(game_id: i64, pid: u32, exe: &str, mb: u64) -> Observation {
        Observation { game_id, pid, exe: exe.into(), working_set: mb << 20 }
    }

    #[test]
    fn launcher_left_behind_does_not_keep_the_session() {
        // Red Dead Redemption (session 33): Launcher.exe and SocialClubHelper.exe start the
        // session, RDR.exe takes over, and the helpers outlive it.
        let mut t = Tracker::new(10_000, 10_000);
        let launcher = || vec![obs(1, 10, "Launcher.exe", 150), obs(1, 11, "SocialClubHelper.exe", 200)];
        t.tick(0, &launcher());
        t.tick(10_000, &launcher());
        let mut playing = launcher();
        playing.push(obs(1, 20, "RDR.exe", 3700));
        assert_eq!(
            t.tick(14_000, &playing),
            vec![Event::PrimaryChanged { game_id: 1, pid: 20, exe: "RDR.exe".into() }]
        );
        assert!(t.tick(600_000, &playing).is_empty());
        // RDR.exe quits; the launcher's processes linger, then one more helper process restarts.
        assert!(t.tick(602_000, &launcher()).is_empty());
        assert!(t.tick(608_000, &launcher()).is_empty());
        assert_eq!(t.tick(612_000, &launcher()), vec![Event::Ended { game_id: 1, ended_at: 600_000 }]);
    }

    #[test]
    fn game_restarting_itself_stays_one_session_after_a_hand_over() {
        let mut t = Tracker::new(10_000, 10_000);
        t.tick(0, &[obs(1, 10, "Game.exe", 40)]);
        t.tick(10_000, &[obs(1, 10, "Game.exe", 40)]);
        t.tick(12_000, &[obs(1, 10, "Game.exe", 40), obs(1, 11, "Game-Win64-Shipping.exe", 4000)]);
        // The game restarts (new pid) while the stub waits: still one session.
        assert!(t.tick(20_000, &[obs(1, 10, "Game.exe", 40)]).is_empty());
        assert_eq!(
            t.tick(25_000, &[obs(1, 10, "Game.exe", 40), obs(1, 12, "Game-Win64-Shipping.exe", 300)]),
            vec![Event::PrimaryChanged { game_id: 1, pid: 12, exe: "Game-Win64-Shipping.exe".into() }]
        );
        assert!(t.tick(60_000, &[obs(1, 10, "Game.exe", 40), obs(1, 12, "Game-Win64-Shipping.exe", 4000)]).is_empty());
        assert_eq!(t.live(60_000).len(), 1);
    }

    #[test]
    fn launcher_blip_never_becomes_a_session() {
        let mut t = Tracker::new(10_000, 10_000);
        assert!(t.tick(0, &[obs(1, 10, "Launcher.exe", 30)]).is_empty());
        assert!(t.tick(4_000, &[obs(1, 10, "Launcher.exe", 30)]).is_empty());
        assert!(t.tick(20_000, &[]).is_empty());
        assert!(t.live(20_000).is_empty());
    }

    #[test]
    fn confirmed_session_hands_over_to_real_game_and_ends_after_grace() {
        let mut t = Tracker::new(10_000, 10_000);
        t.tick(0, &[obs(1, 10, "Game.exe", 40)]);
        let ev = t.tick(10_000, &[obs(1, 10, "Game.exe", 40)]);
        assert_eq!(
            ev,
            vec![Event::Started { game_id: 1, started_at: 0, pid: 10, exe: "Game.exe".into() }]
        );

        let ev = t.tick(12_000, &[obs(1, 10, "Game.exe", 40), obs(1, 11, "Game-Win64-Shipping.exe", 3000)]);
        assert_eq!(
            ev,
            vec![Event::PrimaryChanged { game_id: 1, pid: 11, exe: "Game-Win64-Shipping.exe".into() }]
        );
        // Small fluctuations do not flip it back.
        assert!(t.tick(14_000, &[obs(1, 10, "Game.exe", 2500), obs(1, 11, "Game-Win64-Shipping.exe", 2000)]).is_empty());

        // Process exits at 60 s; inside the grace period nothing happens.
        t.tick(60_000, &[obs(1, 11, "Game-Win64-Shipping.exe", 3000)]);
        assert!(t.tick(65_000, &[]).is_empty());
        assert_eq!(t.tick(70_000, &[]), vec![Event::Ended { game_id: 1, ended_at: 60_000 }]);
    }

    #[test]
    fn restart_within_grace_stays_one_session() {
        let mut t = Tracker::new(10_000, 10_000);
        t.tick(0, &[obs(1, 10, "Game.exe", 500)]);
        t.tick(10_000, &[obs(1, 10, "Game.exe", 500)]);
        assert!(t.tick(15_000, &[]).is_empty());
        let ev = t.tick(18_000, &[obs(1, 20, "Game.exe", 500)]);
        assert_eq!(ev, vec![Event::PrimaryChanged { game_id: 1, pid: 20, exe: "Game.exe".into() }]);
        assert_eq!(t.live(18_000).len(), 1);
    }

    #[test]
    fn two_games_tracked_independently_and_finish_all() {
        let mut t = Tracker::new(0, 10_000);
        let ev = t.tick(0, &[obs(1, 10, "a.exe", 1), obs(2, 20, "b.exe", 1)]);
        assert_eq!(ev.len(), 2);
        let mut ended = t.finish_all();
        ended.sort_by_key(|e| match e { Event::Ended { game_id, .. } => *game_id, _ => 0 });
        assert_eq!(ended, vec![Event::Ended { game_id: 1, ended_at: 0 }, Event::Ended { game_id: 2, ended_at: 0 }]);
    }
}
