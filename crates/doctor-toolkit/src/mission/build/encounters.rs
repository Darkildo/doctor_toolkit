//! Side effects of an objective, in the same SimGroup as its logic.
use super::*;

impl Builder<'_> {
    /// The Cuban mission's temporary crew command. The sender of 'freed'
    /// is the player, so both relays name the new CommonNPC explicitly.
    pub(super) fn escort(
        &mut self,
        player: crate::mission::Place,
        host: crate::mission::Place,
        show: String,
        hide: String,
    ) {
        let c = "HireCrewRelay";
        for (command, flags) in [(self.msg("freed"), 0x10000), (hide.clone(), 0x20000)] {
            let mut set = vec![
                ("AttributeRelay", 2, Set::Hostage),
                (c, 1, s(command)),
                (c, 2, i(flags)),
            ];
            if flags == 0x10000 {
                set.push((c, 0, g(parse_guid(PLAYER_GUID).expect("player GUID"))));
            }
            self.out.push(Planned {
                class: c,
                make: Make::New,
                at: None,
                set,
            });
        }

        let first = self.msg("player_out");
        let second = self.msg("host_out");
        self.trigger_box(
            player.position,
            player.size,
            show.clone(),
            hide.clone(),
            first.clone(),
        );
        self.placed(
            "TriggerBox",
            host.position,
            host.size,
            vec![
                ("TriggerBase", 1, s(show)),
                ("TriggerBase", 2, s(hide)),
                ("TriggerBase", 4, s(second.clone())),
                ("TriggerBase", 6, i(-1)),
                ("TriggerBase", 10, f(0.2)),
                ("TriggerFilter", 0, i(0x88)),
                ("TriggerFilter", 1, Set::Hostage),
            ],
        );
        self.add(
            "AndEventGate",
            vec![(0, s(first)), (1, s(second)), (4, s(self.msg("exit")))],
        );
    }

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
            } else if matches!(goal.kind, GoalKind::Own { .. }) {
                // Not for a venue the player has already: the goal is over
                // as soon as its owner is checked.
                let begin = self.msg(&format!("{tag}_begin"));
                self.relay(
                    goal_shown(self.spec, n),
                    -1,
                    &[(begin.clone(), 2.0 * OWNER_CHECK)],
                );
                self.switch(begin, state, &[(number as i32, request.clone())]);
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
        self.relay(
            goal_shown(self.spec, n),
            -1,
            &[(check.clone(), OWNER_CHECK)],
        );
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
