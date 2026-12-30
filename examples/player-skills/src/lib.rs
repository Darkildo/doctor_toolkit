//! `doctor_player_skills.asi`: the player does the work of his crew himself.
//!
//! In the single-player game only a man of the crew with the right specialty
//! cracks a safe, plants a bomb, starts a fire, cuts a fence or the power,
//! kicks a door in. The place of such work is an object with a
//! `CSACrewComponent`; the player has no state for it. The online game has
//! other objects for the same work, `GenericCSA`, and a state of the player
//! that does it (`PlayerGenericCSASM`) with the same animations, and that
//! state is in the single-player game too.
//!
//! So the module keeps one `PressAndHoldCSA` of its own. Every fourth frame it puts
//! it onto the place of the crew the player stands at and gives it the
//! animations, the time and the text of that place. The game does the rest:
//! the prompt, the button, the animation, the clock. When the work is done,
//! the module calls what the game calls after a man of the crew has done it.
//!
//! Nothing of the crew changes, and in an online game the module does
//! nothing. What was found and how: `docs/analysis/game-bench.md` §152.

#![cfg_attr(not(all(windows, target_arch = "x86")), allow(dead_code))]

pub mod config;
pub mod place;

#[cfg(all(windows, target_arch = "x86"))]
mod game;
#[cfg(all(windows, target_arch = "x86"))]
mod module;
