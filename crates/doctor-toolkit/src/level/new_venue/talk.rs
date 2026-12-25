//! The conversation of a host in the words of the mod, in the shape of the
//! game's (`f484a3aa`, which 29 hosts share): the venue is handed over when
//! he is afraid enough.

use serde::{Deserialize, Serialize};

use super::bad;
use crate::Result;
use crate::dialogue::Catalog;
use crate::dialogue::create::{
    Created, Script, ScriptNode, Start, VariableValue, Who, create as create_dialogue,
};
use crate::dialogue::edit::{Texts, ValueText};
use crate::game::{GameInstance, ResourceIndex};
use crate::npc::Text;
use crate::resource::simgroup::Guid;
use crate::workspace::Workspace;

/// The dialogue of the game a new one is shaped after and takes the
/// animations from.
const PATTERN: &str = "f484a3aa";
/// Whether the venue is the player's already.
const OWNED: u32 = 0x21;
/// Whether the host is afraid enough to agree.
const AFRAID: u32 = 0x00;
/// Whether the pressure is past the mark: `0x0078B010`.
const TOO_MUCH: u32 = 0x01;

/// What is said about handing a venue over; what is not given is said in
/// the words of the game.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, default)]
pub struct Conversation {
    /// The host's first words.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub greeting: Option<Text>,
    /// The player's demand.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub demand: Option<Text>,
    /// The host gives in: the venue changes hands.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agrees: Option<Text>,
    /// The host is not afraid enough.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refuses: Option<Text>,
}

impl Conversation {
    pub(super) fn validate(&self) -> Result<()> {
        let texts = [&self.greeting, &self.demand, &self.agrees, &self.refuses];
        if texts.iter().all(|t| t.is_none()) {
            return Err(bad(
                "the new conversation has no words of its own: leave it out to keep that of the game",
            ));
        }
        if texts
            .iter()
            .any(|t| t.as_ref().is_some_and(|t| t.text.trim().is_empty()))
        {
            return Err(bad("a line of the conversation is empty"));
        }
        Ok(())
    }

    /// The conversation as a script; `name` is that of the dialogue.
    fn script(&self, name: String, start: Start) -> Script {
        let node = ScriptNode::default;
        let line = |id: &str, who: Who, text: &Option<Text>, event: &str| {
            let say = text.as_ref().map(|t| {
                if t.translations.is_empty() {
                    return Texts::All(t.text.clone());
                }
                let mut each = t.translations.clone();
                each.entry("en".into()).or_insert_with(|| t.text.clone());
                Texts::Each(each)
            });
            ScriptNode {
                id: id.into(),
                who: Some(who),
                event: say.is_none().then(|| event.to_owned()),
                say,
                ..node()
            }
        };
        let when = |variable, value, then: &str| ScriptNode {
            when: Some(VariableValue {
                variable,
                value: ValueText::Bool(value),
            }),
            then: Some(then.into()),
            ..node()
        };
        let set = |id: &str, variable| ScriptNode {
            id: id.into(),
            set: Some(VariableValue {
                variable,
                value: ValueText::Bool(true),
            }),
            ..node()
        };
        let result = |id: &str, n| ScriptNode {
            id: id.into(),
            result: Some(n),
            ..node()
        };
        let last = |n: ScriptNode| ScriptNode {
            next: Some("end".into()),
            ..n
        };
        // The assignments are those of the pattern in its order; what 0x5E,
        // 0x2A and 0x2D do was not read to the end.
        let nodes = vec![
            when(OWNED, true, "owned"),
            set("", 0x5E),
            line("", Who::Npc, &self.greeting, "F2F_TAKEOVER_START"),
            line("", Who::Player, &self.demand, "F2F_TAKEOVER_FIRST"),
            when(AFRAID, false, "refused"),
            set("", 0x2A),
            set("", 0x2D),
            result("", 1),
            last(line(
                "",
                Who::Npc,
                &self.agrees,
                "F2F_TAKEOVER_SUCCESS_MEAN",
            )),
            result("refused", 3),
            result("", 2),
            when(TOO_MUCH, true, "over"),
            ScriptNode {
                next: Some("no".into()),
                ..set("", 0x29)
            },
            set("over", 0x28),
            last(line(
                "no",
                Who::Npc,
                &self.refuses,
                "F2F_TAKEOVER_REFUSE_FIRST",
            )),
            last(line(
                "owned",
                Who::Npc,
                &None,
                "F2F_TAKEOVER_SUCCESS_CONFIRM",
            )),
        ];
        Script {
            name,
            clips: Some(PATTERN.into()),
            nodes,
            again: None,
            voices: Default::default(),
            start: Some(start),
        }
    }
}

/// Makes the conversation and gives it to the host at `host` (SimGroup and
/// object).
#[allow(clippy::too_many_arguments)]
pub(super) fn make(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &mut Workspace,
    catalog: &Catalog,
    talk: &Conversation,
    id: i32,
    host: &(String, usize),
    taken: &dyn Fn(&Guid) -> bool,
) -> Result<Created> {
    let start = Start {
        group: host.0.clone(),
        object: Some(host.1),
        ..Default::default()
    };
    let script = talk.script(format!("venue_{id:03}_host"), start);
    create_dialogue(game, index, ws, catalog, &script, taken)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dialogue::edit::Editor;
    use crate::dialogue::run::{Run, State, Step};
    use crate::dialogue::variables::RESULTS;
    use crate::resource::dlg::Dialogue;

    /// Without words of its own it says what the game's hosts say, and the
    /// venue is handed over only when he is afraid.
    #[test]
    fn a_conversation_hands_over_only_the_afraid() {
        let mut fresh = |kind: &str| format!("NEW_{kind}");
        let clips = Dialogue {
            nodes: Vec::new(),
            labels: Vec::new(),
            groups: Vec::new(),
            animations: Vec::new(),
        };
        let mut editor = Editor::new(clips, &mut fresh);
        let talk = Conversation {
            agrees: Some(Text {
                text: "Take it.".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        talk.validate().unwrap();
        assert!(Conversation::default().validate().is_err());
        let script = talk.script("venue_260_host".into(), Start::default());
        let (tree, _) = crate::dialogue::create::build(&script, &mut editor).unwrap();
        assert_eq!(editor.lines.len(), 1);
        let written = |afraid: u32, owned: u32| {
            let variables = [(AFRAID, afraid), (OWNED, owned)].into();
            let mut run = Run::start(&tree, variables);
            for _ in 0..40 {
                run.next(&tree);
            }
            assert_eq!(run.state, State::Ended);
            run.log
                .iter()
                .filter_map(|s| match s {
                    Step::Set { variable, .. } => Some(*variable),
                    _ => None,
                })
                .filter(|v| RESULTS.contains(v))
                .collect::<Vec<_>>()
        };
        assert_eq!(written(1, 0), [0x23]);
        assert_eq!(written(0, 0), [0x24, 0x27]);
        assert!(written(0, 1).is_empty());
    }
}
