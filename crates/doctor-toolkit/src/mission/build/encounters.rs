//! Side effects of an objective, in the same SimGroup as its logic.
use super::*;

impl Builder<'_> {
    /// The requester unsubscribes after its first call. Its actors are
    /// obstacles, never a condition for victory (the city may have no NPCs
    /// to spare). Bind attack to the character carried by the spawn message.
    pub(super) fn encounter(&mut self, n: usize, state: u32) -> Result<()> {
        let goal = &self.spec.goals[n];
        let number = n + 1;
        if let Some(message) = &goal.on_complete {
            self.relay(
                self.msg(&format!("done{number}")),
                -1,
                &[(message.clone(), 0.0)],
            );
        }
        for (index, wave) in goal.waves.iter().enumerate() {
            let tag = format!("wave{number}_{}", index + 1);
            let request = self.msg(&tag);
            let spawned = self.msg(&format!("{tag}_spawn"));
            if let Some(call) = &wave.call {
                self.switch(call.clone(), state, &[(number as i32, request.clone())]);
            } else {
                self.relay(goal_shown(self.spec, n), -1, &[(request.clone(), 0.0)]);
            }
            let count = wave.posts.len() as i32;
            let filter = parse_guid(&wave.filter)?;
            let requester = self.add(
                "FilteredNpcRequester",
                vec![
                    (0, s(request)),
                    (1, i(100)),
                    (2, i(count)),
                    (3, i(count)),
                    (4, i(count)),
                    (5, i(count)),
                    (6, g(filter)),
                    (7, g(filter)),
                ],
            );
            for &post in &wave.posts {
                self.placed(
                    "SpawnPoint",
                    post,
                    [1.0; 3],
                    vec![
                        ("SpawnPoint", 0, Set::Object(requester)),
                        ("SpawnPoint", 6, s(spawned.clone())),
                    ],
                );
            }
            self.out.push(Planned {
                class: "CombatRelay",
                make: Make::New,
                at: None,
                set: vec![
                    ("AttributeRelay", 0, i(8)),
                    ("CombatRelay", 0, s(spawned)),
                    ("CombatRelay", 1, g(parse_guid(PLAYER_GUID)?)),
                ],
            });
        }
        Ok(())
    }

    /// The ownership handler with flag 2 observes changes to this venue
    /// alone. A loss or a hidden objective invalidates the running timer.
    pub(super) fn hold(&mut self, n: usize, state: u32) {
        let GoalKind::Hold {
            venue,
            family,
            seconds,
            ..
        } = &self.spec.goals[n].kind
        else {
            unreachable!()
        };
        let number = n + 1;
        let msg = |tag: &str| self.spec.message(&format!("{tag}{number}"));
        let won = msg("owner");
        let lost = msg("lost");
        let start = msg("hold");
        let stop = msg("cancel");
        // The game can deliver show to this test before it updates the
        // variable. Resolve ownership on the following frame.
        let check = msg("check");
        self.relay(goal_shown(self.spec, n), -1, &[(check.clone(), 0.05)]);
        self.add(
            "TestBuildingOwnership",
            vec![
                (0, i(*venue)),
                (1, h(string_id(family.trim()))),
                (2, s(check)),
                (3, s(won.clone())),
                (4, s(lost.clone())),
                (5, i(2)),
            ],
        );
        self.switch(won, state, &[(number as i32, start.clone())]);
        self.switch(lost, state, &[(number as i32, stop.clone())]);
        self.relay(msg("hide"), -1, &[(stop.clone(), 0.0)]);
        self.add(
            "MissionTimer",
            vec![
                (0, s(start)),
                (1, s(stop)),
                (3, f(*seconds)),
                (5, i(1)),
                (6, i(1)),
                (7, s(msg("done"))),
            ],
        );
    }
}
