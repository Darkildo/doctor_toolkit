//! Follow named stops in an existing read-only route, in order. Never
//! interpolate across two samples: missing a turn must be visible.
use super::{Point, Route, Summary};
use crate::{Error, Result, level::quality::CITIES};
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Checkpoints {
    city: String,
    radius_m: f32,
    stops: Vec<Stop>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Stop {
    name: String,
    position: [f32; 3],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    district: Option<String>,
}

fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    a.into_iter()
        .zip(b)
        .map(|(x, y)| (x - y).powi(2))
        .sum::<f32>()
        .sqrt()
}

impl Checkpoints {
    pub fn validate(&self) -> Result<()> {
        if !CITIES.contains(&self.city.as_str())
            || !(1.0..=50.).contains(&self.radius_m)
            || !(2..=120).contains(&self.stops.len())
        {
            return Err(Error::InvalidArgument(
                "expected a city, radius_m in 1..50 and 2–120 route stops".into(),
            ));
        }
        for (i, s) in self.stops.iter().enumerate() {
            if s.name.trim().is_empty()
                || s.name.len() > 128
                || !s.position.iter().all(|v| v.is_finite())
                || s.district.as_ref().is_some_and(|id| {
                    id.is_empty()
                        || id.len() > 128
                        || !id
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
                })
            {
                return Err(Error::InvalidArgument(format!(
                    "invalid route stop {}",
                    i + 1
                )));
            }
            if i > 0 && distance(s.position, self.stops[i - 1].position) <= 2. * self.radius_m {
                return Err(Error::InvalidArgument(format!(
                    "route stops {i} and {} overlap",
                    i + 1
                )));
            }
        }
        Ok(())
    }

    fn hit(&self, p: &Point, i: usize) -> bool {
        p.city.as_ref() == Some(&self.city)
            && p.position
                .is_some_and(|pos| distance(pos, self.stops[i].position) <= self.radius_m)
    }

    pub fn evaluate(&self, route: &Route) -> Result<Report> {
        self.validate()?;
        let mut report = Report::default();
        let mut prev = None;
        for (i, p) in route.points.iter().enumerate() {
            let n = report.visits.len();
            if n == self.stops.len() {
                break;
            }
            if !self.hit(p, n) {
                continue;
            }
            let stop = &self.stops[n];
            let district_loaded = stop.district.as_ref().and_then(|id| {
                p.districts.as_ref().map(|names| {
                    names.contains(&format!("{}/new/{}", self.city, id.to_ascii_lowercase()))
                })
            });
            report.visits.push(Visit {
                name: stop.name.clone(),
                sample: i,
                district_loaded,
                leg: prev.map(|j| route.segment(&route.points[j..=i])),
            });
            prev = Some(i);
        }
        report.next_stop = self.stops.get(report.visits.len()).map(|s| s.name.clone());
        report.completed = report.next_stop.is_none();
        if report.completed && self.stops[0].position == self.stops.last().unwrap().position {
            report.recovery = self.recovery(route, report.visits[0].sample, prev.unwrap());
        }
        for (i, pair) in route.points.windows(2).enumerate() {
            let (a, b) = (&pair[0], &pair[1]);
            if a.city.as_ref() != Some(&self.city) || b.city != a.city {
                continue;
            }
            let (Some(before), Some(after)) = (&a.districts, &b.districts) else {
                continue;
            };
            if before != after {
                let frames = b.intervals_us.as_deref();
                report.boundaries.push(Boundary {
                    sample: i + 1,
                    entered: after.difference(before).cloned().collect(),
                    left: before.difference(after).cloned().collect(),
                    max_ms: frames
                        .and_then(|t| t.iter().max())
                        .map(|&t| f64::from(t) / 1000.),
                    frames_over_50_ms: frames
                        .filter(|v| !v.is_empty())
                        .map(|t| t.iter().filter(|&&v| v > 50_000).count()),
                });
            }
        }
        Ok(report)
    }

    // Six samples give about five seconds. Require enough uninterrupted
    // frames in both windows and keep the player near the start.
    fn recovery(&self, route: &Route, start: usize, end: usize) -> Option<Recovery> {
        const N: usize = 6;
        let window = |i: usize| {
            let slice = route.points.get(i..i + N)?;
            if slice.iter().any(|p| !self.hit(p, 0)) {
                return None;
            }
            let s = route.segment(slice);
            if s.inconsistent_memory || !(4.0..=6.).contains(&s.duration_s) {
                return None;
            }
            Some((s.p95_ms?, s.peak_committed_mib?))
        };
        let (p95, mem) = window(start)?;
        let mut recovery = Recovery {
            p95_limit_ms: p95 * 1.1,
            committed_limit_mib: mem + 16.,
            confirmed_after_s: None,
        };
        for i in end..route.points.len() {
            let Some((t, m)) = window(i) else {
                break;
            };
            if t <= recovery.p95_limit_ms && m <= recovery.committed_limit_mib {
                let elapsed = route.points[i + N - 1]
                    .uptime_us
                    .checked_sub(route.points[end].uptime_us)?;
                recovery.confirmed_after_s = Some(elapsed as f64 / 1e6);
                break;
            }
        }
        Some(recovery)
    }
}

#[derive(Debug, Default, Serialize)]
pub struct Report {
    pub completed: bool,
    pub next_stop: Option<String>,
    pub visits: Vec<Visit>,
    pub boundaries: Vec<Boundary>,
    pub recovery: Option<Recovery>,
}

#[derive(Debug, Serialize)]
pub struct Visit {
    pub name: String,
    pub sample: usize,
    pub district_loaded: Option<bool>,
    pub leg: Option<Summary>,
}

#[derive(Debug, Serialize)]
pub struct Boundary {
    pub sample: usize,
    pub entered: Vec<String>,
    pub left: Vec<String>,
    pub max_ms: Option<f64>,
    pub frames_over_50_ms: Option<usize>,
}

#[derive(Debug, Serialize)]
pub struct Recovery {
    pub p95_limit_ms: f64,
    pub committed_limit_mib: f64,
    pub confirmed_after_s: Option<f64>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live::route::Display;

    #[test]
    fn five_minute_route_accepts_120_stops_and_reads_legacy_samples() {
        let mut plan = Checkpoints {
            city: "gf2/queens".into(),
            radius_m: 2.,
            stops: (0..120)
                .map(|i| Stop {
                    name: format!("Stop {i}"),
                    position: [10. * i as f32, 0., 0.],
                    district: Some("port".into()),
                })
                .collect(),
        };
        let mut route = Route::new(Display::Windowed, false);
        for i in 0..super::super::MAX_SAMPLES {
            route.points.push(Point {
                position: Some([10. * (i as f32 - 180.), 0., 0.]),
                uptime_us: i as u64 * 1_000_000,
                city: Some(plan.city.clone()),
                intervals_us: Some(vec![16_666; 60]),
                ..Default::default()
            });
        }
        let bytes = serde_json::to_string(&route).unwrap();
        assert!(!bytes.contains("districts"));
        let saved: Route = serde_json::from_str(&bytes).unwrap();
        let summary = saved.summary();
        assert_eq!(summary.duration_s, 299.);
        assert_eq!(summary.frames, 299 * 60);
        let report = plan.evaluate(&saved).unwrap();
        assert!(report.completed);
        assert_eq!(report.visits[119].sample, 299);
        assert_eq!(report.visits[119].district_loaded, None);
        plan.stops.push(Stop {
            name: "One too many".into(),
            position: [1200., 0., 0.],
            district: None,
        });
        assert!(plan.validate().is_err());
    }

    #[test]
    fn genna_round_trip_gaps_and_recovery() {
        let mut plan: Checkpoints = serde_json::from_str(include_str!(
            "../../../tests/corpus/plans/queens-route.json"
        ))
        .unwrap();
        let mut route = Route::new(Display::Windowed, false);
        for (i, s) in plan.stops.iter().enumerate() {
            let count = if i == 0 {
                6
            } else if i + 1 == plan.stops.len() {
                9
            } else {
                2
            };
            for _ in 0..count {
                route.points.push(Point {
                    position: Some(s.position),
                    uptime_us: route.points.len() as u64 * 1_000_000,
                    city: Some(plan.city.clone()),
                    intervals_us: Some(vec![10_000; 100]),
                    committed_mib: Some(500.),
                    districts: Some(
                        s.district
                            .iter()
                            .map(|d| format!("{}/new/{d}", plan.city))
                            .collect(),
                    ),
                    ..Default::default()
                });
            }
        }
        route.points[6].intervals_us.as_mut().unwrap()[0] = 123_000;
        route.points[18].committed_mib = Some(520.);
        let r = plan.evaluate(&route).unwrap();
        assert!(r.completed);
        assert_eq!(r.visits[1].district_loaded, Some(true));
        assert_eq!(r.visits[1].leg.as_ref().unwrap().frames, 600);
        assert_eq!(r.visits[1].leg.as_ref().unwrap().max_ms, Some(123.));
        assert_eq!(r.visits[2].leg.as_ref().unwrap().max_ms, Some(10.));
        assert_eq!(r.boundaries.len(), 2);
        assert_eq!(r.boundaries[0].frames_over_50_ms, Some(1));
        assert_eq!(r.boundaries[1].left, ["gf2/queens/new/genna_causeway"]);
        assert_eq!(r.recovery.unwrap().confirmed_after_s, Some(6.));
        route.points[6].intervals_us = None;
        route.points[6].districts = Some(Default::default());
        route.points[19].position = None;
        let r = plan.evaluate(&route).unwrap();
        assert_eq!(r.visits[1].district_loaded, Some(false));
        assert!(r.visits[1].leg.as_ref().unwrap().max_ms.is_none());
        assert_eq!(r.recovery.unwrap().confirmed_after_s, None);
        route.points[8].city = None;
        route.points[9].position = None;
        let r = plan.evaluate(&route).unwrap();
        assert_eq!(r.next_stop.as_deref(), Some("SE"));
        assert!(!r.completed);
        assert!(r.recovery.is_none());
        plan.stops[1].position = plan.stops[0].position;
        assert!(plan.validate().is_err());
    }
}
