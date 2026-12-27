//! Six independent completion flags, one active offer. Locations are
//! derived from doors and pins, so rotation or moving a block is safe.
use super::{Campaign, Pin, Project, Purpose, Site, bad, point};
use crate::{
    Result,
    level::block::{self, Lot},
    mission::{
        self, Fail, Goal, GoalKind, MissionSpec, Place, Repeat, Reward, Start, Text, Wave,
        templates,
    },
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Story {
    pub bank: Pin,
    /// Optional. A custom name also registers the template portrait in the UI.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recruit: Option<mission::RescueProfile>,
    pub residence: Pin,
    pub market: [i32; 2],
    pub warehouse: [i32; 2],
    pub square: [i32; 2],
    pub port: [i32; 2],
    pub foundry: [i32; 2],
    pub rewards: [i32; 6],
}

fn line(en: &str, ru: &str) -> Text {
    Text {
        text: en.to_owned(),
        translations: BTreeMap::from([("ru".into(), ru.to_owned())]),
    }
}

fn goal(text: Text, kind: GoalKind) -> Goal {
    Goal {
        text,
        kind,
        waves: vec![],
        on_complete: None,
    }
}

fn reach(at: [f32; 3], text: Text) -> Goal {
    goal(
        text,
        GoalKind::Reach(Place {
            position: at,
            size: [4., 3., 4.],
        }),
    )
}

fn intercept(mut goal: Goal, at: &Lot) -> Goal {
    goal.waves.push(Wave {
        filter: templates::CARMINE.to_owned(),
        call: None,
        posts: [-4.5, 4.5].map(|side| point(at, side, 2.)).to_vec(),
    });
    goal
}

fn job(id: &str, title: &str, at: &Lot, goals: Vec<Goal>, complete: Text) -> MissionSpec {
    MissionSpec {
        id: id.into(),
        title: title.into(),
        level: "gf2/queens".into(),
        checkpoint: None,
        stream: None,
        start: Start::Place(Place::at(point(at, 0., 6.))),
        goals,
        routes: vec![],
        rescue: None,
        complete: Some(complete),
        reward: Reward::default(),
        fail: None,
        repeat: Repeat::Once,
        next: None,
        variable: None,
    }
}

impl Story {
    pub(super) fn missions(
        &self,
        project: &Project,
        recipe: &Campaign,
        sites: &[Site],
    ) -> Result<Vec<MissionSpec>> {
        let pairs = [
            self.market,
            self.warehouse,
            self.square,
            self.port,
            self.foundry,
        ];
        if pairs.into_iter().flatten().collect::<HashSet<_>>().len() != 10
            || recipe.shelters.len() != 2
            || recipe.shelters.contains(&self.residence)
            || self.rewards.iter().any(|r| !(1..=50000).contains(r))
        {
            return Err(bad(
                "the Brooklyn story needs ten different businesses, two shelters, a separate residence and rewards of 1–50000",
            ));
        }
        let site = |id| {
            sites
                .iter()
                .find(|s| s.id == id)
                .ok_or_else(|| bad(format!("missing business {id}")))
        };
        let at = |id| {
            recipe
                .businesses
                .iter()
                .find(|s| s.id == id)
                .ok_or_else(|| bad(format!("missing business {id}")))?
                .at
                .resolve(project, Purpose::Business)
        };
        let own = |id| -> Result<Goal> {
            let b = site(id)?;
            let ru = recipe
                .businesses
                .iter()
                .find(|s| s.id == id)
                .and_then(|b| b.name.translations.get("ru"))
                .unwrap_or(&b.name);
            Ok(goal(
                line(
                    &format!("Take over {}", b.name),
                    &format!("Цель захвата — {ru}"),
                ),
                GoalKind::Own {
                    venue: id,
                    family: mission::PLAYER_FAMILY.into(),
                    marker: Some(b.entrance),
                },
            ))
        };
        let room = |n: usize| recipe.shelters[n].resolve(project, Purpose::Story);
        let hall = room(0)?;
        let flat = room(1)?;
        let estate = self.residence.resolve(project, Purpose::Story)?;
        if estate.building.vault || estate.building.width < 10. || estate.building.depth < 8. {
            return Err(bad("the residence needs an open room of at least 10 × 8 m"));
        }
        let [fish, cafe] = self.market;
        let market = job(
            "bkmarket",
            "The price of fresh fish",
            at(fish)?,
            vec![own(fish)?, own(cafe)?],
            line("The books point to the bank", "Следы ведут в банк"),
        );

        self.bank.resolve(project, Purpose::Bank)?;
        let block = project
            .blocks
            .iter()
            .find(|b| b.id == self.bank.block)
            .ok_or_else(|| bad("missing bank block"))?;
        let mut vault = templates::bank_rescue(&block::generate(block)?, self.bank.lot)?;
        if let Some(rescue) = &mut vault.rescue {
            rescue.profile = self.recruit.clone();
        }
        vault.id = "bkvault".into();
        vault.title = "The missing soldier".into();
        vault.complete = Some(line(
            "The soldier named the warehouses",
            "Боец указал на склады",
        ));
        if let Some(fail) = &mut vault.fail {
            fail.text = line(
                "Rescue failed. Reload to retry",
                "Спасение сорвалось. Загрузите игру ещё раз",
            );
        }

        let [imports, liquor] = self.warehouse;
        let yard = job(
            "bkyard",
            "Proof of purchase",
            at(imports)?,
            vec![
                own(imports)?,
                own(liquor)?,
                reach(
                    point(hall, 0., -3.),
                    line(
                        "Bring the invoices to Union Hall",
                        "Отнесите накладные в Дом профсоюза",
                    ),
                ),
            ],
            line(
                "The jewelers launder the money",
                "Деньги отмывают через ювелирный",
            ),
        );

        let [gems, pool] = self.square;
        let defense = goal(
            line(
                "Hold the pool hall for 45 seconds",
                "Удерживайте бильярдную 45 секунд",
            ),
            GoalKind::Hold {
                venue: pool,
                family: mission::PLAYER_FAMILY.into(),
                seconds: 45.,
                marker: Some(site(pool)?.entrance),
            },
        );
        let square = job(
            "bksquare",
            "Insurance policy",
            at(gems)?,
            vec![own(gems)?, own(pool)?, intercept(defense, at(pool)?)],
            line(
                "The last shipment is at the docks",
                "Последняя партия в порту",
            ),
        );

        let [shipping, customs] = self.port;
        let mut port = job(
            "bkport",
            "Before the tide turns",
            at(shipping)?,
            vec![
                own(shipping)?,
                own(customs)?,
                reach(
                    point(flat, 0., -3.),
                    line(
                        "Get the manifest to Garden Flat",
                        "Доставьте документы в квартиру у парка",
                    ),
                ),
            ],
            line("The cargo went to the foundry", "Груз ушёл на литейную"),
        );
        port.fail = Some(Fail {
            text: line(
                "Missed the tide. Return to the pier",
                "Судно ушло. Вернитесь на причал",
            ),
            time_limit: Some(300.),
            signals: vec![],
        });

        let [salvage, iron] = self.foundry;
        let finale = job(
            "bkestate",
            "The silent partner",
            at(salvage)?,
            vec![
                own(salvage)?,
                own(iron)?,
                reach(
                    point(estate, 0., 6.),
                    line(
                        "Find the mansion overlooking the park",
                        "Найдите особняк над парком",
                    ),
                ),
                intercept(
                    reach(
                        point(estate, 0., -4.),
                        line(
                            "Get past the guards and seize the ledgers",
                            "Прорвитесь мимо охраны и заберите книги",
                        ),
                    ),
                    estate,
                ),
            ],
            line("The Brooklyn books are yours", "Все счета Бруклина у вас"),
        );

        let mut jobs = vec![market, vault, yard, square, port, finale];
        for i in 0..jobs.len() {
            jobs[i].reward.money = Some(self.rewards[i]);
            jobs[i].next = jobs.get(i + 1).map(|job| job.message("unlock"));
            mission::plan(&jobs[i])?;
        }
        Ok(jobs)
    }
}
